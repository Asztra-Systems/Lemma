//! Helpers that drive the compiled executable from outside.
#![allow(dead_code)]

pub mod dialect;
pub mod fibers;
pub mod fixture;
#[cfg(windows)]
pub mod index;
#[cfg(feature = "chatgpt")]
pub mod issuer;
pub mod project;
pub mod server;
#[cfg(windows)]
pub mod terminal;
pub mod timed;
pub mod tls;
pub mod vault;
#[cfg(windows)]
pub mod window;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::Value;

/// Fails a hung test. Tests depend on time only where the pace of a person or a terminal is what they are about.
/// Unpacking a compiler takes half a minute on a computer that has a lot to do.
pub const PATIENCE: Duration = Duration::from_secs(120);

/// An empty directory below `target`, removed again on drop.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("lemma-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        // A run that was cut off may have had the same number.
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The compiled executable in an empty directory, without the caller's environment.
pub fn lemma(scratch: &Scratch) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lemma"));
    isolate(&mut command, scratch);
    command
}

pub fn isolate(command: &mut Command, scratch: &Scratch) {
    command.current_dir(scratch.path()).env_clear().env("LEMMA_HOME", scratch.path().join("home"));
    for name in ["SystemRoot", "windir"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

pub struct Finished {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    pub fn code(&self) -> i32 {
        self.status.code().expect("exit code")
    }
}

/// Runs to completion with `input` on standard input.
pub fn finish(command: &mut Command, input: &[u8]) -> Finished {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_vec();
    // The child may exit without reading.
    let writer = std::thread::spawn(move || drop(stdin.write_all(&input)));
    let (stdout, stderr) = (collect(child.stdout.take().unwrap()), collect(child.stderr.take().unwrap()));
    let status = wait(&mut child);
    writer.join().unwrap();
    Finished { status, stdout: stdout.join().unwrap(), stderr: stderr.join().unwrap() }
}

fn collect(mut stream: impl Read + Send + 'static) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        String::from_utf8(bytes).expect("UTF-8 output")
    })
}

pub fn wait(child: &mut Child) -> ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > PATIENCE {
            child.kill().unwrap();
            panic!("the child did not exit");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A running `serve --stdio` child with its input held open.
pub struct Host {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
    lines: Option<Receiver<String>>,
    stderr: Option<JoinHandle<String>>,
}

impl Host {
    pub fn start(command: &mut Command) -> Self {
        let mut host = Self::start_unread(command);
        host.read();
        host
    }

    /// Leaves standard output unread until [`Host::read`].
    pub fn start_unread(command: &mut Command) -> Self {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let stderr = Some(collect(child.stderr.take().unwrap()));
        Self { stdin: child.stdin.take(), child, lines: None, stderr }
    }

    pub fn read(&mut self) {
        let stdout = BufReader::new(self.child.stdout.take().unwrap());
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in stdout.split(b'\n') {
                let line = String::from_utf8(line.unwrap()).expect("UTF-8 output");
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        self.lines = Some(lines);
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    pub fn send(&mut self, line: &str) {
        self.write(format!("{line}\n").as_bytes());
    }

    pub fn line(&self) -> String {
        self.lines.as_ref().unwrap().recv_timeout(PATIENCE).expect("another line")
    }

    pub fn event(&self) -> Value {
        let line = self.line();
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line:?}"))
    }

    /// Everything up to and including the next event of this kind.
    pub fn until(&self, kind: &str) -> Vec<Value> {
        let mut events = Vec::new();
        loop {
            events.push(self.event());
            if events.last().unwrap()["event"] == kind {
                return events;
            }
        }
    }

    pub fn hello(&mut self) -> Value {
        self.send(r#"{"v":1,"op":"hello","id":"h1","client":"test","capabilities":[]}"#);
        self.event()
    }

    /// Everything that is still to come, up to the end of the output.
    pub fn rest(&mut self) -> Vec<Value> {
        self.lines.as_ref().unwrap().iter().map(|line| serde_json::from_str(&line).unwrap()).collect()
    }

    /// Asserts that the output has ended, then returns the exit status and standard error.
    pub fn end(&mut self) -> (ExitStatus, String) {
        let rest: Vec<_> = self.lines.take().unwrap().into_iter().collect();
        assert!(rest.is_empty(), "unexpected output: {rest:?}");
        let status = wait(&mut self.child);
        (status, self.stderr.take().unwrap().join().unwrap())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The streamed text of a list of events.
pub fn text(events: &[Value]) -> String {
    events.iter().filter(|event| event["event"] == "text").map(|event| event["delta"].as_str().unwrap()).collect()
}
