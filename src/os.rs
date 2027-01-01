//! The few operating system calls that the standard library does not cover.
#![allow(unsafe_code)]

use std::sync::Mutex;

pub use system::{
    Modes, Wake, cursor, end_line, events, forget_typed, interrupt, is_console, is_held, more_pasted, move_new,
    open_sealed, pressed, random, read_line, seal, show, styles, swap, take_line, wait, wide_blocks, window,
};

use zeroize::Zeroizing;

use crate::cancel::lock;

type Action = Box<dyn Fn() + Send>;

static ON_INTERRUPT: Mutex<Option<Action>> = Mutex::new(None);
#[cfg(any(windows, feature = "chatgpt"))]
static ON_CLOSE: Mutex<Option<Action>> = Mutex::new(None);

/// Runs `action` on Ctrl+C from now on. Without one, Ctrl+C ends the process with status 130.
pub fn on_interrupt(action: Option<Action>) {
    *lock(&ON_INTERRUPT) = action;
    system::watch_events();
}

/// Runs `action` when the window closes or its user signs off. The process ends when it returns, and after five seconds
/// at the latest.
#[cfg(feature = "chatgpt")]
pub fn on_close(action: Action) {
    *lock(&ON_CLOSE) = Some(action);
    system::watch_events();
}

/// What a person entered at the keyboard.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    /// Without the line ending. It can be a key.
    Line(Zeroizing<String>),
    /// Ctrl+C.
    Interrupted,
    /// Escape, where there is something to go back to.
    Back,
    /// A message from a place that knows more about it than a line does.
    Said {
        text: String,
        /// It is meant for the question that there is, and otherwise for the next one.
        now: bool,
        /// There was still an answer to wait for when somebody sent this.
        during: bool,
    },
    End,
}

/// What a terminal reports while no line is being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A character, or a key that has none.
    Key(Key, Held),
    Resized,
}

/// Zeros would not reach the character.
impl Default for Input {
    fn default() -> Self {
        Self::Key(Key::Char('\0'), Held::default())
    }
}

impl zeroize::DefaultIsZeroes for Input {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

/// What was held down together with a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Why [`wait`] has returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    Input,
    Woken,
    /// Nothing has happened for as long as somebody was willing to wait.
    Quiet,
    /// The terminal is gone.
    Gone,
}

/// The part of a terminal that can be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub columns: usize,
    pub rows: usize,
    /// Where the cursor is, counted from the first row that can be seen.
    pub row: usize,
    pub column: usize,
}

/// Where a terminal writes next.
#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    pub column: usize,
    /// How many columns there are.
    pub columns: usize,
}

impl Cursor {
    /// Moves past text of this width. Beyond the edge it goes on in the next line.
    pub fn advance(&mut self, width: usize) {
        self.column = (self.column + width).checked_sub(1).map_or(0, |last| last % self.columns + 1);
    }
}

/// How many columns to use where text has to fit.
pub fn columns() -> usize {
    cursor().map_or(80, |cursor| cursor.columns)
}

/// Opens a web page in the browser.
#[cfg(feature = "chatgpt")]
pub fn browse(address: &str) -> std::io::Result<()> {
    if is_web_page(address) { system::browse(address) } else { Err(std::io::ErrorKind::InvalidInput.into()) }
}

/// Whether this is the encoded address of a web page. Anything else could start a program.
#[cfg(feature = "chatgpt")]
fn is_web_page(address: &str) -> bool {
    address.starts_with("https://") && address.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(windows)]
mod system {
    use std::fs::File;
    use std::io::{self, Read};
    use std::iter::repeat_n;
    use std::mem::{ManuallyDrop, zeroed};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::{Mutex, Once};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        ERROR_OPERATION_ABORTED, GetLastError, HANDLE, LocalFree, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData, ProcessPrng,
    };
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, ReplaceFileW};
    use windows_sys::Win32::System::Console::{
        CONSOLE_READCONSOLE_CONTROL, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
        ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
        FlushConsoleInputBuffer, GetConsoleMode, GetConsoleOutputCP, GetConsoleScreenBufferInfo,
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
        LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, PeekConsoleInputW, RIGHT_ALT_PRESSED, RIGHT_CTRL_PRESSED,
        ReadConsoleInputW, ReadConsoleW, SHIFT_PRESSED, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        SetConsoleCtrlHandler, SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT, WriteConsoleInputW, WriteConsoleW,
    };
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};
    use windows_sys::core::BOOL;
    use zeroize::{Zeroize, Zeroizing};

    use super::{Cursor, Held, Input, Key, Ready, Typed, Window, lock};

    /// A key that is held down waits before it repeats itself, but not longer than this.
    const DELAY: Duration = Duration::from_millis(1500);
    /// Then it repeats itself faster than anybody could press it.
    const REPEAT: Duration = Duration::from_millis(75);
    /// More than the keys of an ordinary line, each with its way down and up.
    const LINE: usize = 512;
    /// Ends the line that is being read, without any trace on the screen. At a keyboard this is Ctrl and a backslash.
    const MARK: u16 = 0x1c;

    /// The last Ctrl+C.
    static PRESS: Mutex<Option<Press>> = Mutex::new(None);

    #[derive(Clone, Copy)]
    struct Press {
        time: Instant,
        /// How long this was after the one before.
        gap: Duration,
    }

    pub fn watch_events() {
        static INSTALL: Once = Once::new();
        // SAFETY: `on_event` has the required signature and stays valid for the life of the process.
        INSTALL.call_once(|| unsafe {
            // A parent can leave Ctrl+C disabled, and children inherit that.
            SetConsoleCtrlHandler(None, 0);
            SetConsoleCtrlHandler(Some(on_event), 1);
        });
    }

    /// Windows calls this on a thread of its own.
    unsafe extern "system" fn on_event(event: u32) -> BOOL {
        if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            if let Some(action) = &*lock(&super::ON_CLOSE) {
                action();
            }
            return 0;
        }
        let mut press = lock(&PRESS);
        let gap = press.map_or(Duration::MAX, |earlier| earlier.time.elapsed());
        *press = Some(Press { time: Instant::now(), gap });
        drop(press);
        match &*lock(&super::ON_INTERRUPT) {
            Some(action) => action(),
            None => std::process::exit(130),
        }
        1
    }

    /// Does what Ctrl+C does. It can also arrive as an ordinary key.
    pub fn interrupt() {
        // SAFETY: any thread may call this.
        unsafe { on_event(CTRL_C_EVENT) };
    }

    /// When Ctrl+C was last pressed. Whoever finds out about it may be late.
    pub fn pressed() -> Instant {
        lock(&PRESS).map_or_else(Instant::now, |press| press.time)
    }

    /// Whether the last Ctrl+C only came because somebody is holding the keys down.
    pub fn is_held() -> bool {
        let Some(last) = *lock(&PRESS) else { return false };
        if last.gap < REPEAT || last.gap > DELAY {
            return last.gap < REPEAT;
        }
        // The first repetition looks like a second press, but the next one is not far.
        sleep(REPEAT);
        lock(&PRESS).is_some_and(|press| press.time != last.time)
    }

    fn mode(handle: HANDLE) -> Option<u32> {
        let mut mode = 0;
        // SAFETY: `mode` outlives the call. Any handle value is allowed and fails if it is not a console.
        (unsafe { GetConsoleMode(handle, &mut mode) } != 0).then_some(mode)
    }

    fn standard(which: u32) -> HANDLE {
        // SAFETY: no memory is involved. The result is checked by whoever uses it.
        unsafe { GetStdHandle(which) }
    }

    /// Turns on terminal styling and reports whether it is available.
    pub fn styles() -> bool {
        let output = standard(STD_OUTPUT_HANDLE);
        match mode(output) {
            // SAFETY: `output` is a console.
            Some(mode) => unsafe {
                SetConsoleMode(output, mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
            },
            // Unix-style terminals on Windows are pipes, and all of them understand styling.
            None => true,
        }
    }

    fn info(which: u32) -> Option<CONSOLE_SCREEN_BUFFER_INFO> {
        // SAFETY: the structure is plain data and outlives the call.
        unsafe {
            let mut info = zeroed();
            (GetConsoleScreenBufferInfo(standard(which), &mut info) != 0).then_some(info)
        }
    }

    /// The cursor of the console that shows the output, or at least the errors.
    pub fn cursor() -> Option<Cursor> {
        [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].into_iter().find_map(|which| {
            let info = info(which)?;
            let from_the_left = |column: i16| (i32::from(column) - i32::from(info.srWindow.Left)).max(0) as usize;
            let [column, last] = [info.dwCursorPosition.X, info.srWindow.Right].map(from_the_left);
            Some(Cursor { column, columns: last + 1 })
        })
    }

    /// The modes that the console had before a conversation. Dropping this brings them back.
    pub struct Modes([(u32, Option<u32>); 2]);

    impl Modes {
        /// From now on, Ctrl+C is reported and nothing appears by itself, whether or not somebody is reading.
        pub fn keep() -> Self {
            let modes = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE].map(|which| (which, mode(standard(which))));
            if let Some(input) = modes[0].1 {
                set_input(standard(STD_INPUT_HANDLE), input, false);
            }
            Self(modes)
        }

        /// The console no longer collects lines or shows what is typed. It says when its window gets another size.
        pub fn go_live(&self) {
            if let Some(input) = self.0[0].1 {
                let others = ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_MOUSE_INPUT;
                let wanted = input & !others | ENABLE_PROCESSED_INPUT | ENABLE_WINDOW_INPUT;
                // SAFETY: no memory is involved, and the handle is a console.
                unsafe { SetConsoleMode(standard(STD_INPUT_HANDLE), wanted) };
            }
        }
    }

    /// Ends a [`wait`] from any thread, also one that has yet to begin.
    pub struct Wake(HANDLE);

    // SAFETY: Windows allows every thread to use the handle of an event.
    unsafe impl Send for Wake {}
    // SAFETY: as above.
    unsafe impl Sync for Wake {}

    impl Wake {
        pub fn new() -> io::Result<Self> {
            // SAFETY: neither attributes nor a name. The handle stays open for the life of the process.
            let event = unsafe { CreateEventW(null(), 0, 0, null()) };
            if event.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(event)) }
        }

        pub fn wake(&self) {
            // SAFETY: the handle is an event that nobody closes.
            unsafe { SetEvent(self.0) };
        }
    }

    /// Waits until somebody types or wakes this, or until the time is over. This costs nothing meanwhile.
    pub fn wait(wake: &Wake, time: Option<Duration>) -> Ready {
        let handles = [standard(STD_INPUT_HANDLE), wake.0];
        // Rounded up, because a little too early would mean once more.
        let time = time.map_or(INFINITE, |time| time.as_micros().div_ceil(1000).min(u128::from(INFINITE - 1)) as u32);
        // SAFETY: both handles stay open.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, time) } {
            WAIT_OBJECT_0 => Ready::Input,
            WAIT_TIMEOUT => Ready::Quiet,
            woken if woken == WAIT_OBJECT_0 + 1 => Ready::Woken,
            _ => Ready::Gone,
        }
    }

    /// Everything that was entered since the last time, without waiting for more. `half` keeps the first part of a
    /// character that comes in two. This can be a key, so nothing of it stays behind.
    pub fn events(half: &mut Option<u16>) -> Option<Zeroizing<Vec<Input>>> {
        let input = standard(STD_INPUT_HANDLE);
        let mut count = 0;
        // SAFETY: `count` outlives the call.
        if unsafe { GetNumberOfConsoleInputEvents(input, &mut count) } == 0 {
            return None;
        }
        // SAFETY: the records are plain data.
        let mut records: Vec<INPUT_RECORD> = vec![unsafe { zeroed() }; count.min(4096) as usize];
        // SAFETY: there is room for as many records as the call may write, and at least that many are waiting.
        if count > 0 && unsafe { ReadConsoleInputW(input, records.as_mut_ptr(), records.len() as u32, &mut count) } == 0
        {
            return None;
        }
        let read = &records[..(count as usize).min(records.len())];
        let times = |record: &INPUT_RECORD| {
            // SAFETY: the type says whether this is a key.
            let is_key = u32::from(record.EventType) == KEY_EVENT;
            if is_key { unsafe { record.Event.KeyEvent.wRepeatCount.max(1).into() } } else { 1 }
        };
        // It never moves, so that there is only one copy to wipe.
        let mut events = Zeroizing::new(Vec::with_capacity(read.iter().map(times).sum()));
        for record in read {
            match u32::from(record.EventType) {
                WINDOW_BUFFER_SIZE_EVENT => events.push(Input::Resized),
                KEY_EVENT => {
                    // SAFETY: the type says that this is a key.
                    let key = unsafe { record.Event.KeyEvent };
                    if let Some(event) = key_of(&key, typed(record), half) {
                        events.extend(repeat_n(event, key.wRepeatCount.max(1).into()));
                    }
                }
                _ => {}
            }
        }
        wipe(&mut records);
        Some(events)
    }

    /// Keys can be a part of a secret.
    fn wipe(records: &mut [INPUT_RECORD]) {
        // SAFETY: the records are plain data, and zeros are valid there.
        unsafe { std::slice::from_raw_parts_mut(records.as_mut_ptr().cast::<u8>(), size_of_val(records)) }.zeroize();
    }

    fn key_of(record: &KEY_EVENT_RECORD, typed: Option<u16>, half: &mut Option<u16>) -> Option<Input> {
        let is_held = |keys: u32| record.dwControlKeyState & keys != 0;
        let mut held = Held {
            ctrl: is_held(LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED),
            alt: is_held(LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED),
            shift: is_held(SHIFT_PRESSED),
        };
        let is_down = record.bKeyDown != 0;
        let special = match record.wVirtualKeyCode {
            8 => Some(Key::Backspace),
            9 => Some(Key::Tab),
            13 => Some(Key::Enter),
            27 => Some(Key::Escape),
            35 => Some(Key::End),
            36 => Some(Key::Home),
            37 => Some(Key::Left),
            38 => Some(Key::Up),
            39 => Some(Key::Right),
            40 => Some(Key::Down),
            46 => Some(Key::Delete),
            _ => None,
        };
        if let Some(key) = special {
            return is_down.then_some(Input::Key(key, held));
        }
        let Some(unit) = typed else {
            // Ctrl together with some keys types nothing, but it can still mean something.
            let is_letter = (0x41..=0x5a).contains(&record.wVirtualKeyCode);
            let letter = char::from(record.wVirtualKeyCode as u8).to_ascii_lowercase();
            // AltGr counts as both, and with a key that has nothing there it means nothing.
            return (is_down && is_letter && held.ctrl && !held.alt).then_some(Input::Key(Key::Char(letter), held));
        };
        let character = match (half.take(), unit) {
            (_, 0xd800..0xdc00) => {
                *half = Some(unit);
                return None;
            }
            (Some(first), 0xdc00..0xe000) => char::decode_utf16([first, unit]).next()?.unwrap_or('\u{fffd}'),
            _ => char::from_u32(unit.into()).unwrap_or('\u{fffd}'),
        };
        Some(Input::Key(
            match character {
                '\r' => {
                    // Ctrl+M has always been this key, and only the key itself can mean more together with Ctrl.
                    held.ctrl = false;
                    Key::Enter
                }
                '\t' => Key::Tab,
                '\u{8}' | '\u{7f}' => Key::Backspace,
                '\u{1b}' => Key::Escape,
                // Ctrl and a letter.
                '\u{1}'..='\u{1a}' => {
                    held.ctrl = true;
                    Key::Char(char::from(character as u8 + b'a' - 1))
                }
                _ if character.is_control() => return None,
                _ => {
                    // AltGr counts as both, and it types ordinary characters.
                    if held.ctrl && held.alt {
                        (held.ctrl, held.alt) = (false, false);
                    }
                    Key::Char(character)
                }
            },
            held,
        ))
    }

    /// How large the window is, and where the cursor is in it.
    pub fn window() -> Option<Window> {
        let info = info(STD_OUTPUT_HANDLE)?;
        let [left, top, right, bottom, column, row] = [
            info.srWindow.Left,
            info.srWindow.Top,
            info.srWindow.Right,
            info.srWindow.Bottom,
            info.dwCursorPosition.X,
            info.dwCursorPosition.Y,
        ]
        .map(i32::from);
        let from_zero = |number: i32| number.max(0) as usize;
        Some(Window {
            columns: from_zero(right - left + 1),
            rows: from_zero(bottom - top + 1),
            row: from_zero(row - top),
            column: from_zero(column - left),
        })
    }

    /// Hands text to the console as it is, whatever its code page. It arrives as a whole unless it is very long.
    pub fn show(text: &str) -> io::Result<()> {
        const MOST: usize = 16 * 1024;
        let output = standard(STD_OUTPUT_HANDLE);
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut rest = &text[..];
        while !rest.is_empty() {
            let mut end = rest.len().min(MOST);
            // The two halves of a character stay together.
            if end < rest.len() && (0xd800..0xdc00).contains(&rest[end - 1]) {
                end -= 1;
            }
            let mut written = 0;
            // SAFETY: the buffer has this many characters and outlives the call.
            if unsafe { WriteConsoleW(output, rest.as_ptr(), end as u32, &mut written, null()) } == 0 || written == 0 {
                return Err(io::Error::last_os_error());
            }
            rest = &rest[(written as usize).min(rest.len())..];
        }
        Ok(())
    }

    impl Drop for Modes {
        fn drop(&mut self) {
            for (which, mode) in self.0 {
                if let Some(mode) = mode {
                    // SAFETY: no memory is involved. This was the mode of the same console.
                    unsafe { SetConsoleMode(standard(which), mode) };
                }
            }
        }
    }

    /// Has the console collect whole lines. Returns whether that worked.
    fn set_input(input: HANDLE, mode: u32, echo: bool) -> bool {
        let lines = (mode | ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT) & !ENABLE_VIRTUAL_TERMINAL_INPUT;
        let wanted = if echo { lines | ENABLE_ECHO_INPUT } else { lines & !ENABLE_ECHO_INPUT };
        // SAFETY: no memory is involved. Without a console this fails.
        unsafe { SetConsoleMode(input, wanted) != 0 }
    }

    #[cfg(feature = "chatgpt")]
    pub fn browse(address: &str) -> io::Result<()> {
        use std::ffi::c_void;
        use std::mem::transmute;

        use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
        use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{SHOW_WINDOW_CMD, SW_SHOWNORMAL};
        use windows_sys::core::{HRESULT, PCWSTR, s, w};

        type Open = unsafe extern "system" fn(HWND, PCWSTR, PCWSTR, PCWSTR, PCWSTR, SHOW_WINDOW_CMD) -> HINSTANCE;
        type Begin = unsafe extern "system" fn(*const c_void, u32) -> HRESULT;
        type End = unsafe extern "system" fn();

        let address: Vec<u16> = address.encode_utf16().chain([0]).collect();
        // SAFETY: Windows documents these types for these functions. Every text ends with a zero and outlives the
        // call. Every successful start of COM gets its end. The libraries stay loaded.
        unsafe {
            // They bring seven others, so they are not loaded before somebody signs in.
            let function = |library, name| {
                let library = LoadLibraryExW(library, null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                GetProcAddress(library, name).ok_or_else(io::Error::last_os_error)
            };
            let open: Open = transmute(function(w!("shell32.dll"), s!("ShellExecuteW"))?);
            let begin: Begin = transmute(function(w!("ole32.dll"), s!("CoInitializeEx"))?);
            let end: End = transmute(function(w!("ole32.dll"), s!("CoUninitialize"))?);
            // Some browsers register themselves in a way that needs COM. Without it the others still open.
            let com = begin(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
            let result = open(null_mut(), w!("open"), address.as_ptr(), null(), null(), SW_SHOWNORMAL);
            if com >= 0 {
                end();
            }
            // Everything up to 32 is an error code.
            if result as usize > 32 { Ok(()) } else { Err(io::ErrorKind::NotFound.into()) }
        }
    }

    /// Whether block characters may take two columns, as they do with East Asian code pages.
    pub fn wide_blocks() -> bool {
        // SAFETY: no arguments and no memory.
        matches!(unsafe { GetConsoleOutputCP() }, 932 | 936 | 949 | 950)
    }

    /// Moves a file or a folder within a disk, but only to a name that nothing has.
    pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
        let [from, to] = [from, to].map(|path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>());
        // SAFETY: both end with a zero and stay where they are until this returns.
        match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// Puts a file in the place of another one, which then has the third name. The new one gets the rights, the attributes and
    /// the time of birth of the old one.
    pub fn swap(new: &Path, old: &Path, kept: &Path) -> io::Result<()> {
        let wide = |path: &Path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
        let [new, old, kept] = [new, old, kept].map(wide);
        let none = std::ptr::null();
        // SAFETY: all of these end with a zero and stay where they are until this returns.
        match unsafe { ReplaceFileW(old.as_ptr(), new.as_ptr(), kept.as_ptr(), 0, none, none) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// Whether somebody types at a console. Other terminals show everything that is typed.
    pub fn is_console() -> bool {
        mode(standard(STD_INPUT_HANDLE)).is_some()
    }

    /// Drops what was typed while nobody was reading. If the keyboard is a pipe, only the thread that reads it can ask
    /// for that. For any other the pipe is busy.
    pub fn forget_typed() {
        // SAFETY: no memory is involved. Without a console this fails and changes nothing.
        if unsafe { FlushConsoleInputBuffer(standard(STD_INPUT_HANDLE)) } == 0 {
            let _ = io::copy(&mut plain_input().by_ref().take(piped().into()), &mut io::sink());
        }
    }

    /// Has [`read_line`] on another thread give up its line and everything that waits behind it. Ctrl+C alone is not
    /// enough for that. It does nothing while the console shows its list of earlier lines, and nothing to a line that
    /// Windows begins to read a moment later.
    pub fn end_line() {
        let key = |code: u16, character: u16| {
            // SAFETY: the structure is plain data.
            let mut record: INPUT_RECORD = unsafe { zeroed() };
            record.EventType = KEY_EVENT as u16;
            record.Event.KeyEvent = KEY_EVENT_RECORD {
                bKeyDown: 1,
                wRepeatCount: 1,
                wVirtualKeyCode: code,
                uChar: KEY_EVENT_RECORD_0 { UnicodeChar: character },
                ..Default::default()
            };
            record
        };
        // Escape closes that list and clears the line.
        let keys = [key(27, 27), key(0, MARK)];
        let input = standard(STD_INPUT_HANDLE);
        forget_typed();
        // SAFETY: the records and the count outlive the call.
        unsafe { WriteConsoleInputW(input, keys.as_ptr(), keys.len() as u32, &mut 0) };
    }

    /// Reads one line. Without `echo` it stays invisible, and terminals that cannot hide it are refused.
    pub fn read_line(echo: bool) -> Typed {
        let input = standard(STD_INPUT_HANDLE);
        let Some(before) = mode(input) else {
            let line = echo.then(read_plain_line).flatten();
            return line.map_or(Typed::End, |line| Typed::Line(line.into()));
        };
        if !set_input(input, before, echo) && !echo {
            return Typed::End;
        }
        let typed = read_from(input);
        // SAFETY: no memory is involved, and `input` is a console.
        unsafe { SetConsoleMode(input, before) };
        typed
    }

    /// The keyboard of a terminal that is not a console.
    fn plain_input() -> ManuallyDrop<File> {
        // SAFETY: the handle stays open for the life of the process, because this never closes it.
        ManuallyDrop::new(unsafe { File::from_raw_handle(standard(STD_INPUT_HANDLE)) })
    }

    /// Reads one line and nothing beyond it, so that the rest can still be seen by [`piped`].
    fn read_plain_line() -> Option<String> {
        let (mut input, mut line, mut byte) = (plain_input(), Vec::new(), [0]);
        while byte != *b"\n" {
            input.read_exact(&mut byte).ok()?;
            line.push(byte[0]);
        }
        Some(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_owned())
    }

    /// How many bytes wait in such a terminal.
    fn piped() -> u32 {
        let mut count = 0;
        // SAFETY: nothing is copied, and `count` outlives the call. Anything but a pipe fails.
        unsafe { PeekNamedPipe(standard(STD_INPUT_HANDLE), null_mut(), 0, null_mut(), &mut count, null_mut()) };
        count
    }

    fn read_from(input: HANDLE) -> Typed {
        // This can be a key. The buffers are wiped, and none of them moves while it holds one.
        let mut text = Zeroizing::new(Vec::with_capacity(4096));
        let mut buffer = Zeroizing::new([0_u16; 4096]);
        while text.last() != Some(&u16::from(b'\n')) {
            let mut count = 0;
            let mut control = CONSOLE_READCONSOLE_CONTROL {
                nLength: size_of::<CONSOLE_READCONSOLE_CONTROL>() as u32,
                dwCtrlWakeupMask: 1 << MARK,
                ..Default::default()
            };
            // SAFETY: the buffer has room for as many characters as the call may write.
            let (read, aborted) = unsafe {
                SetLastError(0);
                let room = buffer.len() as u32;
                let read = ReadConsoleW(input, buffer.as_mut_ptr().cast(), room, &mut count, &raw mut control);
                (read != 0, GetLastError() == ERROR_OPERATION_ABORTED)
            };
            let read = &buffer[..if read { count as usize } else { 0 }];
            if read.contains(&MARK) {
                if control.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 {
                    // Somebody has typed it, which means the same as Ctrl+C.
                    interrupt();
                }
                return Typed::Interrupted;
            }
            if read.is_empty() {
                if !aborted {
                    return Typed::End;
                }
                // That was Ctrl+C. Only its handler knows what it means, and if the line has to end, there will be a
                // mark.
                text.clear();
            }
            text.extend(read);
        }
        let text = &text[..text.len() - if text.ends_with(&[13, 10]) { 2 } else { 1 }];
        let mut line = Zeroizing::new(String::with_capacity(text.len() * 3));
        line.extend(char::decode_utf16(text.iter().copied()).map(|read| read.unwrap_or('\u{fffd}')));
        Typed::Line(line)
    }

    /// Takes the next whole line from what was typed while nobody was reading. This never waits and shows nothing, so
    /// there is no cursor that the arrow keys, Home or Delete could mean.
    pub fn take_line() -> Option<String> {
        let input = standard(STD_INPUT_HANDLE);
        let mut most = LINE;
        let (mut records, end) = loop {
            let records = unread(input, most);
            match records.iter().position(|record| typed(record) == Some(u16::from(b'\r'))) {
                Some(end) => break (records, end),
                None if records.len() < most => return None,
                None => most *= 2,
            }
        };
        let mut count = 0;
        // SAFETY: this many records are waiting, and there is room for them.
        unsafe { ReadConsoleInputW(input, records.as_mut_ptr(), end as u32 + 1, &mut count) };
        let keys = records[..end].iter().filter_map(|record| {
            // SAFETY: only a key has typed something.
            typed(record).map(|key| repeat_n(key, unsafe { record.Event.KeyEvent.wRepeatCount }.into()))
        });
        let mut line = String::new();
        for key in char::decode_utf16(keys.flatten()).map(|key| key.unwrap_or('\u{fffd}')) {
            match key {
                '\u{8}' => drop(line.pop()),
                // Ctrl and Backspace take back a word.
                '\u{7f}' => line.truncate(line.trim_end().rfind(' ').map_or(0, |space| space + 1)),
                '\u{1b}' => line.clear(),
                key => line.push(key),
            }
        }
        Some(line)
    }

    /// Whether there is another key right after the line that was just read, or at least within this time.
    pub fn more_pasted(patience: Duration) -> bool {
        let input = standard(STD_INPUT_HANDLE);
        let deadline = Instant::now() + patience;
        loop {
            let mut waiting = unread(input, LINE);
            let is_text = waiting.iter().any(|record| typed(record).is_some());
            wipe(&mut waiting);
            if is_text || piped() > 0 {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(2));
        }
    }

    /// The next keys, at most this many. They stay where they are.
    fn unread(input: HANDLE, most: usize) -> Vec<INPUT_RECORD> {
        let mut count = 0;
        // SAFETY: the records are plain data, and there are as many as the call may fill.
        unsafe {
            GetNumberOfConsoleInputEvents(input, &mut count);
            count = count.min(most as u32);
            let mut records = vec![zeroed(); count as usize];
            PeekConsoleInputW(input, records.as_mut_ptr(), count, &mut count);
            records.truncate(count as usize);
            records
        }
    }

    /// The character that a key has typed. Codes entered with Alt count when that is let go.
    fn typed(record: &INPUT_RECORD) -> Option<u16> {
        const ALT: u16 = 18;
        if u32::from(record.EventType) != KEY_EVENT {
            return None;
        }
        // SAFETY: the type says that this is a key.
        let (key, character) = unsafe { (record.Event.KeyEvent, record.Event.KeyEvent.uChar.UnicodeChar) };
        (character != 0 && (key.bKeyDown != 0 || key.wVirtualKeyCode == ALT)).then_some(character)
    }

    /// Unpredictable bytes from the system. The first ones of the TLS library take 20 ms.
    pub fn random(bytes: &mut [u8]) -> io::Result<()> {
        // SAFETY: the buffer has this many bytes.
        let is_filled = unsafe { ProcessPrng(bytes.as_mut_ptr(), bytes.len()) } != 0;
        if is_filled { Ok(()) } else { Err(io::ErrorKind::Other.into()) }
    }

    /// Encrypts for the current user on this computer. Opening it again takes the same `purpose`.
    pub fn seal(secret: &[u8], purpose: &str) -> io::Result<Vec<u8>> {
        let (secret, purpose) = (blob(secret)?, blob(purpose.as_bytes())?);
        let mut sealed = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        // SAFETY: the inputs outlive the call and are only read. A successful call leaves one allocation to us.
        unsafe {
            if CryptProtectData(&secret, null(), &purpose, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut sealed) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(take(sealed).to_vec())
        }
    }

    pub fn open_sealed(sealed: &[u8], purpose: &str) -> io::Result<Zeroizing<Vec<u8>>> {
        let (sealed, purpose) = (blob(sealed)?, blob(purpose.as_bytes())?);
        let mut secret = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        // SAFETY: as above.
        unsafe {
            if CryptUnprotectData(&sealed, null_mut(), &purpose, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut secret)
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(take(secret))
        }
    }

    fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        let size = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(CRYPT_INTEGER_BLOB { cbData: size, pbData: bytes.as_ptr().cast_mut() })
    }

    /// Copies what Windows returned, then wipes and frees the original.
    ///
    /// # Safety
    /// `blob` has to be the unused result of a successful call.
    unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        if blob.pbData.is_null() {
            return Zeroizing::default();
        }
        // SAFETY: Windows allocated this many bytes, and nobody else refers to them.
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize);
            let copy = Zeroizing::new(bytes.to_vec());
            bytes.zeroize();
            LocalFree(blob.pbData.cast());
            copy
        }
    }
}

#[cfg(not(windows))]
mod system {
    use std::io;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use zeroize::Zeroizing;

    use super::{Cursor, Input, Ready, Typed, Window};

    /// Unpredictable bytes from the system.
    pub fn random(bytes: &mut [u8]) -> io::Result<()> {
        io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, bytes)
    }

    /// The caller shows the address instead.
    #[cfg(feature = "chatgpt")]
    pub fn browse(_address: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Only Windows has a protected store so far. Without one, Lemma keeps no secrets.
    pub fn seal(_secret: &[u8], _purpose: &str) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn open_sealed(_sealed: &[u8], _purpose: &str) -> io::Result<Zeroizing<Vec<u8>>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// The default signal action ends the process, which shells report as 130.
    pub fn watch_events() {}

    pub fn interrupt() {}

    pub fn pressed() -> Instant {
        Instant::now()
    }

    pub fn is_held() -> bool {
        false
    }

    pub fn styles() -> bool {
        matches!(std::env::var("COLORTERM").as_deref(), Ok("truecolor" | "24bit"))
    }

    pub fn cursor() -> Option<Cursor> {
        None
    }

    pub fn wide_blocks() -> bool {
        false
    }

    pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
        // A second name for the same file never takes the place of another one. Folders cannot have two.
        if from.is_dir() {
            return if to.exists() { Err(io::ErrorKind::AlreadyExists.into()) } else { std::fs::rename(from, to) };
        }
        std::fs::hard_link(from, to)?;
        std::fs::remove_file(from)
    }

    pub fn swap(new: &Path, old: &Path, kept: &Path) -> io::Result<()> {
        std::fs::set_permissions(new, std::fs::metadata(old)?.permissions())?;
        std::fs::hard_link(old, kept)?;
        std::fs::rename(new, old)
    }

    pub fn is_console() -> bool {
        false
    }

    pub fn window() -> Option<Window> {
        None
    }

    pub struct Wake;

    impl Wake {
        pub fn new() -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn wake(&self) {}
    }

    pub fn wait(_: &Wake, _: Option<Duration>) -> Ready {
        Ready::Gone
    }

    pub fn events(_: &mut Option<u16>) -> Option<Zeroizing<Vec<Input>>> {
        None
    }

    pub fn show(_: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn forget_typed() {}

    pub fn end_line() {}

    pub fn take_line() -> Option<String> {
        None
    }

    pub fn more_pasted(_patience: Duration) -> bool {
        false
    }

    pub struct Modes;

    impl Modes {
        pub fn keep() -> Self {
            Self
        }

        pub fn go_live(&self) {}
    }

    /// There is nothing to put back.
    impl Drop for Modes {
        fn drop(&mut self) {}
    }

    pub fn read_line(echo: bool) -> Typed {
        let mut line = String::new();
        match echo.then(|| io::stdin().read_line(&mut line)) {
            Some(Ok(1..)) => Typed::Line(line.trim_end_matches(['\r', '\n']).to_owned().into()),
            _ => Typed::End,
        }
    }
}

#[cfg(all(test, feature = "chatgpt"))]
mod tests {
    use super::*;

    /// This goes all the way to Windows and back, only without a page that could open.
    #[cfg(windows)]
    #[test]
    fn a_page_that_does_not_open_is_reported() {
        let nothing =
            std::env::temp_dir().join(format!("lemma-{}-has-no-such-folder", std::process::id())).join("page");
        let error = system::browse(nothing.to_str().unwrap()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn only_web_pages_are_opened() {
        assert!(is_web_page("https://example.com/a?b=c%20d&e=f"));
        for address in [
            "",
            "calc.exe",
            r"C:\Windows\System32\calc.exe",
            "file:///C:/Windows/System32/calc.exe",
            "http://127.0.0.1/",
            "HTTPS://example.com/",
            " https://example.com/",
            "https://example.com/ calc.exe",
            "https://example.com/\n",
            "https://example.com/é",
            "https://example.com/\0",
        ] {
            assert!(!is_web_page(address), "{address:?}");
        }
    }
}
