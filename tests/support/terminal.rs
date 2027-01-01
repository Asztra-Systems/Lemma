//! Runs a program in a Windows pseudo-console and reads back the screen a person would see.
#![allow(unsafe_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::mem::{size_of, zeroed};
use std::num::NonZero;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, S_OK, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_OUTBOUND;
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, ENABLE_ECHO_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, GetStdHandle, HPCON, ResizePseudoConsole, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleMode,
};
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, CreatePipe};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetCurrentThread, GetExitCodeProcess, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetThreadPriority, SuspendThread,
    THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

use super::PATIENCE;

/// More than any test of a conversation in lines fills, so that nothing scrolls away.
const ROWS: u16 = 300;

pub struct Terminal {
    console: HPCON,
    process: OwnedHandle,
    main_thread: OwnedHandle,
    keyboard: File,
    output: Receiver<Vec<u8>>,
    screen: vt100::Parser,
    /// Everything that the terminal was ever sent.
    received: Vec<u8>,
    is_gone: bool,
}

impl Terminal {
    /// A terminal where the conversation goes on line by line.
    pub fn start(
        program: &Path,
        arguments: &[&str],
        directory: &Path,
        environment: &[(&str, &str)],
        columns: u16,
    ) -> Self {
        let theme = environment.iter().find(|(name, _)| *name == "LEMMA_THEME").map_or("", |(_, theme)| theme);
        let theme = if theme == "plain" { theme.to_owned() } else { format!("lines {theme}").trim().to_owned() };
        let others = environment.iter().filter(|(name, _)| *name != "LEMMA_THEME").copied();
        let environment: Vec<_> = others.chain([("LEMMA_THEME", &*theme)]).collect();
        Self::sized(program, arguments, directory, &environment, (columns, ROWS))
    }

    /// A terminal as it is, with this many columns and rows. What leaves the screen can be scrolled to.
    pub fn sized(
        program: &Path,
        arguments: &[&str],
        directory: &Path,
        environment: &[(&str, &str)],
        (columns, rows): (u16, u16),
    ) -> Self {
        let ((child_input, keyboard), (mut display, child_output)) = (pipe(), pipe());
        let size = COORD { X: columns as i16, Y: rows as i16 };
        let mut console: HPCON = 0;
        // SAFETY: both pipe ends are open, and `console` outlives the call that fills it.
        let created = unsafe {
            CreatePseudoConsole(size, child_input.as_raw_handle(), child_output.as_raw_handle(), 0, &mut console)
        };
        assert_eq!(created, S_OK);

        let system_root = std::env::var("SystemRoot").unwrap();
        let mut environment = environment.to_vec();
        environment.push(("SystemRoot", &system_root));
        environment.sort_by_key(|(name, _)| name.to_uppercase());
        let environment: String = environment.iter().map(|(name, value)| format!("{name}={value}\0")).collect();
        let command: Vec<_> =
            [&*program.to_string_lossy()].iter().chain(arguments).map(|text| format!("\"{text}\"")).collect();
        let [process, main_thread] = spawn(console, &command.join(" "), &directory.to_string_lossy(), &environment);

        let (send, output) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(count @ 1..) = display.read(&mut buffer) {
                if send.send(buffer[..count].to_vec()).is_err() {
                    return;
                }
            }
        });
        let [rows, columns] = [rows, columns].map(|size| NonZero::new(size).unwrap());
        let screen = vt100::Parser::new(rows, columns, 20_000);
        Self { console, process, main_thread, keyboard, output, screen, received: Vec::new(), is_gone: false }
    }

    /// Ctrl+C from somebody who presses it once. In quick succession it would seem to be held down.
    pub fn interrupt(&mut self) {
        sleep(Duration::from_millis(100));
        self.press("\x03");
    }

    /// Ctrl+C from somebody who does not let go. Windows repeats it, first after a pause and then quickly.
    pub fn hold(&mut self) {
        self.interrupt();
        sleep(Duration::from_millis(400));
        self.press_at_a_pace(&["\x03"; 30], Duration::from_millis(15));
        // Windows reports every press on a thread of its own. On a busy computer that takes a while, and whatever is typed
        // before it is void.
        sleep(Duration::from_secs(1));
    }

    /// Presses one after the other with a short pause in between. That must not get longer because this computer is busy.
    pub fn press_at_a_pace(&mut self, keys: &[&str], pause: Duration) {
        // SAFETY: the handle always means the current thread, and no memory is involved.
        let set_priority = |priority| unsafe { SetThreadPriority(GetCurrentThread(), priority) };
        set_priority(THREAD_PRIORITY_TIME_CRITICAL);
        for keys in keys {
            self.press(keys);
            sleep(pause);
        }
        set_priority(THREAD_PRIORITY_NORMAL);
    }

    /// Keeps the main thread of the program from running, as a busy computer does.
    pub fn stall(&mut self, meanwhile: impl FnOnce(&mut Self)) {
        let thread = self.main_thread.as_raw_handle();
        // SAFETY: the handle stays open for as long as `self` lives, and no memory is involved.
        assert_ne!(unsafe { SuspendThread(thread) }, u32::MAX);
        meanwhile(self);
        // SAFETY: as above.
        assert_ne!(unsafe { ResumeThread(thread) }, u32::MAX);
    }

    /// Types text. `\r` is the Enter key and `\x03` is Ctrl+C.
    pub fn press(&mut self, keys: &str) {
        self.keyboard.write_all(keys.as_bytes()).unwrap();
    }

    fn take(&mut self, bytes: &[u8]) {
        self.screen.process(bytes);
        self.received.extend(bytes);
    }

    pub fn received(&self) -> String {
        String::from_utf8_lossy(&self.received).into_owned()
    }

    /// Reads for a while, and returns how many bytes have arrived.
    pub fn listen(&mut self, time: Duration) -> usize {
        let (end, before) = (Instant::now() + time, self.received.len());
        loop {
            match self.output.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(bytes) => self.take(&bytes),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    self.is_gone = true;
                    break;
                }
            }
        }
        self.received.len() - before
    }

    /// Nothing comes from the console any more, see [`Self::until`]. Says how the program has ended, if it has.
    pub fn gone(&self) -> Option<String> {
        self.is_gone.then(|| format!("the console is gone, exit code {:x?}", self.ended_within(Duration::from_secs(1))))
    }

    /// Drags the edge of the window.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        // SAFETY: the handle is valid as long as the console is open, and no memory is involved.
        let resized = unsafe { ResizePseudoConsole(self.console, COORD { X: columns as i16, Y: rows as i16 }) };
        assert_eq!(resized, S_OK);
        let [rows, columns] = [rows, columns].map(|size| NonZero::new(size).unwrap());
        self.screen.screen_mut().set_size(rows, columns);
    }

    /// Where the cursor is, by row and column, if there is one to see.
    pub fn cursor(&self) -> Option<(u16, u16)> {
        let screen = self.screen.screen();
        (!screen.hide_cursor()).then(|| screen.cursor_position())
    }

    /// Everything that somebody finds who scrolls up, and then what is on the screen.
    pub fn history(&mut self) -> Vec<String> {
        let (rows, columns) = self.screen.screen().size();
        let screen = self.screen.screen_mut();
        screen.set_scrollback(usize::MAX);
        let mut left = screen.scrollback();
        let mut lines = Vec::new();
        while left > 0 {
            screen.set_scrollback(left);
            let shown = left.min(rows.get().into());
            lines.extend(screen.rows(0, columns.get()).take(shown));
            left -= shown;
        }
        screen.set_scrollback(0);
        lines.extend(screen.rows(0, columns.get()));
        lines
    }

    pub fn text(&self) -> String {
        self.screen.screen().contents()
    }

    /// The rows as displayed, without joining lines the terminal had to wrap.
    pub fn rows(&self) -> Vec<String> {
        let (_, columns) = self.screen.screen().size();
        self.screen.screen().rows(0, columns.get()).collect()
    }

    pub fn cell(&self, row: u16, column: u16) -> &vt100::Cell {
        self.screen.screen().cell(row, column).unwrap()
    }

    /// Waits until the screen satisfies the condition, then returns its text.
    pub fn until(&mut self, what: &str, condition: impl Fn(&str) -> bool) -> String {
        while !condition(&self.text()) {
            match self.output.recv_timeout(PATIENCE) {
                Ok(bytes) => self.take(&bytes),
                Err(error) => {
                    // Exit code 0 and nothing on the screen: the console itself has crashed. That happens now and then
                    // if a computer has far more to do than it can.
                    let code = self.ended_within(Duration::from_secs(1));
                    panic!("waiting for {what}: {error}, exit code {code:x?}\n{}", self.text())
                }
            }
        }
        self.text()
    }

    pub fn shows(&mut self, text: &str) -> String {
        self.until(text, |screen| screen.contains(text))
    }

    /// Waits for the empty prompt that follows `earlier` others.
    pub fn prompt(&mut self, earlier: usize) -> String {
        let is_prompt = |line: &&str| line.starts_with('›') || line.starts_with('>');
        self.until(&format!("a prompt after {earlier}"), |text| {
            let prompts: Vec<_> = text.lines().filter(is_prompt).collect();
            prompts.len() == earlier + 1 && prompts[earlier].trim_end().chars().count() == 1
        })
    }

    /// Waits for the program to exit. The screen then holds everything it printed.
    pub fn exit(&mut self) -> u32 {
        let code = self.ended_within(PATIENCE).unwrap_or_else(|| panic!("still running:\n{}", self.text()));
        self.close();
        while let Ok(bytes) = self.output.recv() {
            self.take(&bytes);
        }
        code
    }

    /// The exit code, if the program ends in time.
    fn ended_within(&self, time: Duration) -> Option<u32> {
        let (process, mut code) = (self.process.as_raw_handle(), 0);
        // SAFETY: the process handle stays open for as long as `self` lives, and `code` outlives the call.
        let has_ended = unsafe {
            WaitForSingleObject(process, time.as_millis() as u32) == WAIT_OBJECT_0
                && GetExitCodeProcess(process, &mut code) != 0
        };
        has_ended.then_some(code)
    }

    /// Closes the window, as somebody does who has had enough. Windows tells the program and gives it a few seconds.
    pub fn close(&mut self) {
        let console = std::mem::take(&mut self.console);
        if console != 0 {
            // SAFETY: the handle is valid and is not used again.
            unsafe { ClosePseudoConsole(console) };
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let process = self.process.as_raw_handle();
        // SAFETY: the handle is still open. Ending an exited process has no effect. Until it is gone, its directory
        // cannot be removed.
        unsafe {
            TerminateProcess(process, 1);
            WaitForSingleObject(process, PATIENCE.as_millis() as u32);
        }
        self.close();
    }
}

/// A key that has no character of its own, or one that depends on Ctrl. This is how terminals pass such keys on.
pub fn key(code: u16, character: char, is_ctrl: bool) -> String {
    key_with(code, character, if is_ctrl { 8 } else { 0 })
}

/// A key together with those that are held down, as Windows counts them.
pub fn key_with(code: u16, character: char, control: u32) -> String {
    let character = u32::from(character);
    [1, 0].map(|is_down| format!("\x1b[{code};0;{character};{is_down};{control};1_")).concat()
}

/// Runs a program as some terminals on Windows do. Its keyboard is a pipe whose name says that somebody types there. A
/// paste gets into that in one piece, so a line can have `¶` where the paste has a line break.
pub fn without_a_console(program: &mut Command) -> i32 {
    let name = format!(r"\\.\pipe\msys-{:x}-pty0-from-master", std::process::id());
    // SAFETY: the name outlives the call, and the handle gets one owner. The second call involves no memory.
    let mut keyboard = unsafe {
        let pipe = CreateNamedPipeW(wide(&name).as_ptr(), PIPE_ACCESS_OUTBOUND, 0, 1, 4096, 4096, 0, null());
        assert_ne!(pipe, INVALID_HANDLE_VALUE, "{}", std::io::Error::last_os_error());
        // Ctrl+C is meant for the program.
        SetConsoleCtrlHandler(None, 1);
        File::from_raw_handle(pipe)
    };
    let mut child = program.stdin(File::open(name).unwrap()).spawn().unwrap();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            keyboard.write_all((line.unwrap().replace('¶', "\n") + "\n").as_bytes()).unwrap();
        }
    });
    child.wait().unwrap().code().unwrap()
}

/// Changes the modes of the console, and returns 0 if a program leaves them like that.
pub fn with_other_modes(program: impl FnOnce()) -> i32 {
    // SAFETY: the handles are those of the console that this process runs in, and each mode outlives its call.
    unsafe {
        let consoles = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE].map(|which| GetStdHandle(which));
        let modes = || {
            consoles.map(|console| {
                let mut mode = 0;
                assert_ne!(GetConsoleMode(console, &mut mode), 0);
                mode
            })
        };
        let [input, output] = modes();
        assert_ne!(SetConsoleMode(consoles[0], input ^ ENABLE_ECHO_INPUT), 0);
        assert_ne!(SetConsoleMode(consoles[1], output & !ENABLE_VIRTUAL_TERMINAL_PROCESSING), 0);
        let before = modes();
        assert_ne!(before, [input, output]);
        program();
        i32::from(modes() != before)
    }
}

/// The reading and the writing end of a new pipe.
fn pipe() -> (File, File) {
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both handles are valid once the call succeeds, and each gets one owner.
    unsafe {
        assert_ne!(CreatePipe(&mut read, &mut write, null(), 0), 0);
        (File::from_raw_handle(read), File::from_raw_handle(write))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The process and its main thread.
fn spawn(console: HPCON, command: &str, directory: &str, environment: &str) -> [OwnedHandle; 2] {
    let (mut command, directory, environment) = (wide(command), wide(directory), wide(environment));
    // SAFETY: every pointer refers to a local that lives until the end of the block, the attribute list has the size
    // Windows asked for, and each returned handle gets one owner.
    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut list = vec![0_usize; size.div_ceil(size_of::<usize>())];
        let attributes = list.as_mut_ptr().cast();
        assert_ne!(InitializeProcThreadAttributeList(attributes, 1, 0, &mut size), 0);
        let kind = PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize;
        let value = console as *const std::ffi::c_void;
        assert_ne!(UpdateProcThreadAttribute(attributes, 0, kind, value, size_of::<HPCON>(), null_mut(), null()), 0);
        let mut startup: STARTUPINFOEXW = zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Without this the child would inherit the redirected streams of the test runner.
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes;
        let mut process: PROCESS_INFORMATION = zeroed();
        let started = CreateProcessW(
            null(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        );
        DeleteProcThreadAttributeList(attributes);
        assert_ne!(started, 0, "{}", std::io::Error::last_os_error());
        [process.hProcess, process.hThread].map(|handle| OwnedHandle::from_raw_handle(handle))
    }
}
