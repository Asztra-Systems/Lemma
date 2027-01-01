//! A job around everything that one execution starts. Its limits are kept by Windows.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::SystemInformation::{GetSystemWindowsDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::*;

use crate::Limits;
use crate::key::{Guise, token_of};

pub struct Job {
    handle: OwnedHandle,
    left: Mutex<Left>,
}

/// Who was still there when somebody ended everything.
#[derive(Default)]
struct Left {
    processes: Vec<(u32, Process)>,
    /// Those that nobody may open. A program can arrange that for itself, so they are asked for by number.
    closed: Vec<u32>,
    /// The last list was not complete.
    is_unknown: bool,
}

#[derive(Clone, Copy, Default)]
pub struct Account {
    pub active: u32,
    pub ever: u32,
    pub cpu_ms: u64,
    pub peak_memory: u64,
}

/// PROCESS_CREATION_MITIGATION_POLICY_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON
const PREFER_SYSTEM32: u64 = 1 << 60;
/// PROCESS_CREATION_MITIGATION_POLICY2_FSCTL_SYSTEM_CALL_DISABLE_ALWAYS_ON
const NO_FILE_SYSTEM_CONTROL: u64 = 1 << 56;

/// Whether there is no process of that number any more.
fn is_nobody(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32)
}

pub(crate) fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

impl Job {
    /// Ends whatever is in it once its last handle is closed, also when this process dies.
    pub fn new(limits: &Limits, more_processes: u32, more_memory: u64) -> io::Result<Self> {
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self { handle: unsafe { OwnedHandle::from_raw_handle(job) }, left: Mutex::default() };
        let mut set: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        set.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_JOB_MEMORY
            | JOB_OBJECT_LIMIT_JOB_TIME
            | JOB_OBJECT_LIMIT_PRIORITY_CLASS;
        set.BasicLimitInformation.ActiveProcessLimit = limits.processes + more_processes;
        set.BasicLimitInformation.PerJobUserTimeLimit = limits.cpu_ms as i64 * 10_000;
        set.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS;
        set.JobMemoryLimit = (limits.memory + more_memory) as usize;
        check(unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const set).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        })?;
        Ok(job)
    }

    fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    /// Takes in a process that runs already, as the SDK does it.
    #[cfg(test)]
    fn take(&self, pid: u32) -> io::Result<()> {
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        check(unsafe { AssignProcessToJobObject(self.raw(), process.as_raw_handle()) })
    }

    /// The process that somebody else has named, if it is in this job, in a sandbox of Windows with nothing but its keys and
    /// the right program.
    pub fn confirm(&self, pid: u32, program: &str, guise: &Guise) -> io::Result<Process> {
        let process = Process::watch(pid)?;
        let handle = process.0.as_raw_handle();
        let mut is_inside = 0;
        check(unsafe { IsProcessInJob(handle, self.raw(), &mut is_inside) })?;
        let is_contained = guise.is_on(token_of(handle, TOKEN_QUERY)?.as_raw_handle())?;
        let is_it = match process.name() {
            Ok(name) => name.eq_ignore_ascii_case(program),
            // Who has ended already has no name any more. What it was in can still be asked.
            Err(_) => process.has_ended_within(Duration::from_secs(1)),
        };
        if is_inside != 0 && is_contained && is_it {
            // It can lock everybody out from now on, and whoever holds it then is the only one who sees it go.
            let same = Process(process.0.try_clone()?);
            if let Ok(mut left) = self.left.lock() {
                left.processes.push((pid, same));
            }
            Ok(process)
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        }
    }

    /// Remembers who is in there now, to see each of them go.
    pub fn remember(&self) {
        // Two numbers of 32 bits and then the processes. No plan allows more than 64 of them.
        let mut list = [0_usize; 130];
        let is_told = self.ask(JobObjectBasicProcessIdList, &mut list).is_ok();
        let (all, listed) = (list[0] as u32 as usize, list[0] >> 32);
        let Ok(mut left) = self.left.lock() else { return };
        // Windows counts somebody who is just ending without listing them. Then this has to be asked again.
        left.is_unknown = !is_told || listed < all;
        for pid in list[1..=listed.min(list.len() - 1)].iter().map(|pid| *pid as u32) {
            // Nobody else gets a number while somebody holds its process.
            if left.processes.iter().any(|(held, _)| *held == pid) || left.closed.contains(&pid) {
                continue;
            }
            match Process::watch(pid) {
                Ok(process) => left.processes.push((pid, process)),
                Err(error) if is_nobody(&error) => {}
                Err(_) => left.closed.push(pid),
            }
        }
    }

    /// The same, until the list is complete. It is, but for a moment in which somebody ends.
    pub fn remember_all(&self) {
        for _ in 0..50 {
            self.remember();
            if self.left.lock().is_ok_and(|left| !left.is_unknown) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether anybody but the helper still works in there, as far as it was remembered. The console that Windows gives to a
    /// program outlives it by a moment and does nothing.
    pub fn has_others(&self, helper: u32) -> bool {
        let console = format!("{}\\System32\\conhost.exe", system());
        // One that is just ending has no name any more, and is not over either.
        let works = |process: &Process| match process.name() {
            _ if process.has_ended_within(Duration::ZERO) => false,
            Ok(name) => !name.eq_ignore_ascii_case(&console),
            Err(_) => !process.has_ended_within(Duration::from_secs(1)),
        };
        let Ok(left) = self.left.lock() else { return true };
        left.is_unknown
            || left.processes.iter().any(|(pid, process)| *pid != helper && works(process))
            || left.closed.iter().any(|pid| !Process::watch(*pid).is_err_and(|error| is_nobody(&error)))
    }

    pub fn end(&self) -> io::Result<()> {
        // First nobody new, so that the list is complete.
        let mut set: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        if self.ask(JobObjectExtendedLimitInformation, &mut set).is_ok() {
            let flags = &mut set.BasicLimitInformation.LimitFlags;
            *flags = *flags & !JOB_OBJECT_LIMIT_JOB_TIME | JOB_OBJECT_LIMIT_PRESERVE_JOB_TIME;
            set.BasicLimitInformation.ActiveProcessLimit = 1;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let from = (&raw const set).cast();
            unsafe { SetInformationJobObject(self.raw(), JobObjectExtendedLimitInformation, from, size) };
        }
        // Afterwards the job lists nobody, so this is the time to get a complete list.
        self.remember_all();
        check(unsafe { TerminateJobObject(self.raw(), 0xE000_0001) })
    }

    pub fn account(&self) -> io::Result<Account> {
        let mut basic: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        let mut more: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        self.ask(JobObjectBasicAccountingInformation, &mut basic)?;
        self.ask(JobObjectExtendedLimitInformation, &mut more)?;
        Ok(Account {
            active: basic.ActiveProcesses,
            ever: basic.TotalProcesses,
            cpu_ms: (basic.TotalUserTime + basic.TotalKernelTime) as u64 / 10_000,
            peak_memory: more.PeakJobMemoryUsed as u64,
        })
    }

    /// Everything that was ever written, to whatever it was.
    pub fn written(&self) -> io::Result<u64> {
        let mut both: JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        self.ask(JobObjectBasicAndIoAccountingInformation, &mut both)?;
        Ok(both.IoInfo.WriteTransferCount)
    }

    fn ask<T>(&self, class: JOBOBJECTINFOCLASS, into: &mut T) -> io::Result<()> {
        let into: *mut c_void = (into as *mut T).cast();
        check(unsafe { QueryInformationJobObject(self.raw(), class, into, size_of::<T>() as u32, null_mut()) })
    }

    /// Whether nothing is left in it. A job counts nobody any more as soon as it has been told to end them, while they are
    /// still there for some milliseconds. So those who were in it then are asked as well.
    pub fn is_empty(&self) -> bool {
        if self.left.lock().is_ok_and(|left| left.is_unknown) {
            self.remember();
        }
        self.account().is_ok_and(|account| account.active == 0)
            && self.left.lock().is_ok_and(|left| {
                !left.is_unknown
                    && left.processes.iter().all(|(_, process)| process.has_ended_within(Duration::ZERO))
                    && left.closed.iter().all(|pid| match Process::watch(*pid) {
                        // Somebody still holds it, such as Lemma the program itself. That it can be found says nothing.
                        Ok(process) => process.has_ended_within(Duration::ZERO),
                        Err(error) => is_nobody(&error),
                    })
            })
    }

    /// The same, seen before the time is up.
    pub fn is_empty_within(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while !self.is_empty() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    /// Starts a program inside the job. It is never outside, and it gets these two streams and no other handle. Without a guise
    /// it is the user.
    pub fn start(
        &self,
        program: &Path,
        line: &str,
        variables: &[(&str, String)],
        guise: Option<&Guise>,
    ) -> io::Result<Child> {
        let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (their_in, our_in) = pipe(true)?;
        let (our_out, their_out) = pipe(false)?;
        let mut block: Vec<u16> = Vec::new();
        for (name, value) in variables {
            block.extend(format!("{name}={value}").encode_utf16().chain([0]));
        }
        block.push(0);

        let mut size = 0;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut size) };
        let mut memory = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = memory.as_mut_ptr().cast();
        check(unsafe { InitializeProcThreadAttributeList(list, 3, 0, &mut size) })?;
        let jobs = [self.raw()];
        let streams = [their_in.as_raw_handle(), their_out.as_raw_handle()];
        // It can do more than a program before there is a sandbox. A library beside it must not come before that of Windows.
        // What it starts inherits this: the runtime gets the libraries of Windows as well, where Windows has them. Nor can a
        // program give a file of its own a mark with which nobody can open or delete it any more.
        let policies = [PREFER_SYSTEM32, NO_FILE_SYSTEM_CONTROL];
        let attribute = |kind: u32, values: *const c_void, size: usize| {
            check(unsafe { UpdateProcThreadAttribute(list, 0, kind as usize, values, size, null_mut(), null()) })
        };
        let set = attribute(PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_ptr().cast(), size_of_val(&jobs))
            .and_then(|()| attribute(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, streams.as_ptr().cast(), size_of_val(&streams)))
            .and_then(|()| {
                attribute(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, policies.as_ptr().cast(), size_of_val(&policies))
            });

        let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = streams[0];
        startup.StartupInfo.hStdOutput = streams[1];
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = list;
        let mut made: PROCESS_INFORMATION = unsafe { zeroed() };
        let (name, mut line) = (wide(program.as_os_str()), wide(line.as_ref()));
        let home = program.parent().map(|home| wide(home.as_os_str()));
        let (name, line) = (name.as_ptr(), line.as_mut_ptr());
        let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS | CREATE_SUSPENDED;
        let (block, home) = (block.as_ptr().cast(), home.as_ref().map_or(null(), |home| home.as_ptr()));
        let (about, into) = (&raw const startup.StartupInfo, &raw mut made);
        let started = set.and_then(|()| {
            check(match guise {
                None => unsafe { CreateProcessW(name, line, null(), null(), 1, flags, block, home, about, into) },
                Some(guise) => unsafe {
                    let token = guise.token.as_raw_handle();
                    CreateProcessAsUserW(token, name, line, null(), null(), 1, flags, block, home, about, into)
                },
            })
        });
        unsafe { DeleteProcThreadAttributeList(list) };
        started?;
        let process = Process(unsafe { OwnedHandle::from_raw_handle(made.hProcess) });
        let thread = unsafe { OwnedHandle::from_raw_handle(made.hThread) };
        // It has not done anything yet. If it cannot go on, the job ends it.
        if let Some(guise) = guise {
            check(unsafe { SetThreadToken(&thread.as_raw_handle(), guise.first.as_raw_handle()) })?;
        }
        if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(Child { process, pid: made.dwProcessId, input: our_in.into(), output: our_out.into() })
    }
}

pub struct Child {
    process: Process,
    pub pid: u32,
    pub input: File,
    pub output: File,
}

/// Asks a program that belongs to Lemma, with all rights of the user and with the network, and returns its exit code and what
/// it has said. Nothing if `is_over` came first. It cannot start another program, whatever it reads: Windows keeps to that.
pub fn consult(
    program: &Path,
    words: &[String],
    variables: &[(&str, String)],
    is_over: &dyn Fn() -> bool,
) -> io::Result<Option<(i32, Vec<u8>)>> {
    const SAID: u64 = 1 << 20;
    let limits = Limits { wall_ms: 0, cpu_ms: 600_000, memory: 1 << 30, processes: 1, output: SAID, disk: 0, files: 0 };
    let job = Job::new(&limits, 0, 0)?;
    let words: Vec<String> = std::iter::once(program.to_string_lossy().into_owned()).chain(words.to_vec()).collect();
    let Child { process, input, mut output, .. } = job.start(program, &line(&words), variables, None)?;
    drop(input);
    let (code, said) = std::thread::scope(|scope| {
        let said = scope.spawn(move || {
            let mut said = Vec::new();
            let _ = (&mut output).take(SAID).read_to_end(&mut said);
            // It must not wait for a reader.
            let _ = io::copy(&mut output, &mut io::sink());
            said
        });
        let code = loop {
            if process.has_ended_within(Duration::from_millis(20)) {
                break process.code().ok();
            }
            if is_over() {
                break None;
            }
        };
        // Its side of the pipe closes with it.
        let _ = job.end();
        (code, said.join().unwrap_or_default())
    });
    job.is_empty_within(Duration::from_secs(5));
    Ok(code.map(|code| (code, said)))
}

pub struct Process(OwnedHandle);

impl Process {
    pub fn watch(pid: u32) -> io::Result<Self> {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(process) }))
    }

    /// Where its program is.
    fn name(&self) -> io::Result<String> {
        let mut name = [0_u16; 2_000];
        let mut length = name.len() as u32;
        let into = name.as_mut_ptr();
        check(unsafe { QueryFullProcessImageNameW(self.0.as_raw_handle(), PROCESS_NAME_WIN32, into, &mut length) })?;
        Ok(String::from_utf16_lossy(&name[..length as usize]))
    }

    /// Only once it has ended.
    pub fn code(&self) -> io::Result<i32> {
        let mut code = 0;
        check(unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) })?;
        Ok(code as i32)
    }

    pub fn has_ended_within(&self, time: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), time.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

/// Whether this process has the rights of an administrator. If nobody can tell, it has.
pub fn is_elevated() -> bool {
    let Ok(token) = token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY) else { return true };
    let (mut elevation, mut size) = (TOKEN_ELEVATION { TokenIsElevated: 1 }, 0);
    let into = (&raw mut elevation).cast();
    let length = size_of::<TOKEN_ELEVATION>() as u32;
    let is_told = unsafe { GetTokenInformation(token.as_raw_handle(), TokenElevation, into, length, &mut size) } != 0;
    !is_told || elevation.TokenIsElevated != 0
}

/// How much memory this computer has, in bytes.
pub fn memory() -> Option<u64> {
    let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

/// Where Windows is, without asking the environment.
pub fn system() -> String {
    let mut name = [0_u16; 300];
    let length = unsafe { GetSystemWindowsDirectoryW(name.as_mut_ptr(), name.len() as u32) } as usize;
    String::from_utf16_lossy(&name[..length.min(name.len())])
}

#[cfg(feature = "mxc")]
/// Whether this process is in a job that limits it. A helper on its own has none.
pub fn is_limited() -> bool {
    let mut set: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
    let into = (&raw mut set).cast();
    let is_there =
        unsafe { QueryInformationJobObject(null_mut(), JobObjectExtendedLimitInformation, into, size, null_mut()) }
            != 0;
    let needed = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_JOB_MEMORY;
    is_there && set.BasicLimitInformation.LimitFlags & needed == needed
}

/// The reading and the writing end. Only the end of the other side can be inherited.
fn pipe(is_input: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    check(unsafe { CreatePipe(&mut read, &mut write, null(), 0) })?;
    let (read, write) = unsafe { (OwnedHandle::from_raw_handle(read), OwnedHandle::from_raw_handle(write)) };
    let theirs = if is_input { &read } else { &write };
    check(unsafe { SetHandleInformation(theirs.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })?;
    Ok((read, write))
}

/// One command line that the usual rules of Windows take apart into the same words again.
pub fn line(words: &[String]) -> String {
    let mut line = String::new();
    for word in words {
        if !line.is_empty() {
            line.push(' ');
        }
        if !word.is_empty() && !word.contains([' ', '\t', '\n', '\x0b', '"']) {
            line.push_str(word);
            continue;
        }
        line.push('"');
        let mut slashes = 0;
        for letter in word.chars() {
            match letter {
                '\\' => slashes += 1,
                '"' => {
                    line.extend(std::iter::repeat_n('\\', slashes + 1));
                    slashes = 0;
                }
                _ => slashes = 0,
            }
            line.push(letter);
        }
        line.extend(std::iter::repeat_n('\\', slashes));
        line.push('"');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        let (output, disk) = (1 << 20, 1 << 20);
        Limits { wall_ms: 60_000, cpu_ms: 60_000, memory: 512 << 20, processes: 16, output, disk, files: 100 }
    }

    #[test]
    fn a_job_is_empty_only_when_its_processes_are_gone() {
        for _ in 0..20 {
            let job = Job::new(&limits(), 0, 0).unwrap();
            let ping = format!(r"{}\System32\ping.exe", system());
            let variables = [("SYSTEMROOT", system())];
            let children: Vec<Child> = (0..3)
                .map(|_| {
                    job.start(
                        Path::new(&ping),
                        &line(&[ping.clone(), "-n".into(), "30".into(), "127.0.0.1".into()]),
                        &variables,
                        None,
                    )
                    .unwrap()
                })
                .collect();
            job.end().unwrap();
            assert!(job.is_empty_within(Duration::from_secs(5)));
            assert!(children.iter().all(|child| child.process.has_ended_within(Duration::ZERO)));
        }
    }

    #[test]
    fn only_somebody_who_could_still_do_something_is_another_one() {
        let job = Job::new(&limits(), 0, 0).unwrap();
        let start = |name: &str, more: &[&str]| {
            let program = format!(r"{}\System32\{name}.exe", system());
            let words: Vec<_> = [&*program].iter().chain(more).map(|word| (*word).to_owned()).collect();
            job.start(Path::new(&program), &line(&words), &[("SYSTEMROOT", system())], None).unwrap()
        };
        let helper = start("ping", &["-n", "30", "127.0.0.1"]);
        job.remember_all();
        assert!(!job.has_others(helper.pid));
        let other = start("ping", &["-n", "30", "127.0.0.1"]);
        job.remember_all();
        assert!(job.has_others(helper.pid));
        job.end().unwrap();
        assert!(job.is_empty_within(Duration::from_secs(5)) && other.process.has_ended_within(Duration::ZERO));
        assert!(!job.has_others(helper.pid));
    }

    #[test]
    fn somebody_who_is_ended_from_within_is_still_waited_for() {
        for _ in 0..20 {
            // As the SDK does it, with a job of its own inside ours.
            let (outer, inner) = (Job::new(&limits(), 0, 0).unwrap(), Job::new(&limits(), 0, 0).unwrap());
            let ping = format!(r"{}\System32\ping.exe", system());
            let words = [ping.clone(), "-n".into(), "30".into(), "127.0.0.1".into()];
            let child = outer.start(Path::new(&ping), &line(&words), &[("SYSTEMROOT", system())], None).unwrap();
            inner.take(child.pid).unwrap();
            outer.remember();
            inner.end().unwrap();
            assert!(outer.is_empty_within(Duration::from_secs(5)));
            assert!(child.process.has_ended_within(Duration::ZERO));
        }
    }

    #[test]
    fn whoever_is_consulted_starts_nobody_and_does_not_outstay() {
        let program = |name: &str| format!(r"{}\System32\{name}", system());
        let ask = |name: &str, words: &[&str], is_over: &dyn Fn() -> bool| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            consult(Path::new(&program(name)), &words, &[("SYSTEMROOT", system())], is_over).unwrap()
        };
        assert_eq!(ask("cmd.exe", &["/d", "/c", "echo hi"], &|| false), Some((0, b"hi\r\n".to_vec())));
        let (code, said) = ask("cmd.exe", &["/d", "/c", &program("whoami.exe")], &|| false).unwrap();
        assert!(code != 0 && !String::from_utf8_lossy(&said).contains('\\'), "{}", String::from_utf8_lossy(&said));
        let begun = Instant::now();
        let is_over = || begun.elapsed() > Duration::from_millis(100);
        assert_eq!(ask("ping.exe", &["-n", "30", "127.0.0.1"], &is_over), None);
        assert!(begun.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn words_keep_their_boundaries() {
        for (words, expected) in [
            (vec!["a", "b c"], r#"a "b c""#),
            (vec!["", "x"], r#""" x"#),
            (vec![r"C:\a b\"], r#""C:\a b\\""#),
            (vec![r#"say "hi""#], r#""say \"hi\"""#),
            (vec![r#"a\"b"#], r#""a\\\"b""#),
            (vec!["a&b|c"], "a&b|c"),
        ] {
            assert_eq!(line(&words.into_iter().map(str::to_owned).collect::<Vec<_>>()), expected);
        }
    }
}
