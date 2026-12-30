//! Test programs that contain both the tests and the child process they drive. Everything a child does differently
//! from `lemma` is injected here, so no build of the executable has a hook for it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::panic::catch_unwind;
use std::process::Command;
use std::time::{Duration, Instant};

use super::{PATIENCE, Scratch, isolate};

/// Runs the named tests one after another, with the usual output and name filters.
pub fn run(tests: &[(&str, fn())]) -> i32 {
    let filters: Vec<String> = std::env::args().skip(1).filter(|argument| !argument.starts_with('-')).collect();
    // With --part=1/3 this runs every third test, so that several of these programs can share the work.
    let part = std::env::args().find_map(|argument| {
        let (part, parts) = argument.strip_prefix("--part=")?.split_once('/')?;
        Some((part.parse::<usize>().ok()?, parts.parse::<usize>().ok()?))
    });
    let (part, parts) = part.unwrap_or((1, 1));
    let chosen: Vec<_> = tests
        .iter()
        .enumerate()
        .filter(|(index, _)| index % parts + 1 == part)
        .map(|(_, test)| test)
        .filter(|(name, _)| filters.is_empty() || filters.iter().any(|filter| name.contains(filter.as_str())))
        .collect();
    println!("\nrunning {} tests", chosen.len());
    let mut failed = 0;
    for (name, test) in &chosen {
        let passed = catch_unwind(test).is_ok();
        failed += usize::from(!passed);
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
    }
    let result = if failed == 0 { "ok" } else { "FAILED" };
    let filtered = tests.len() - chosen.len();
    println!(
        "\ntest result: {result}. {} passed; {failed} failed; 0 ignored; 0 measured; {filtered} filtered out\n",
        chosen.len() - failed
    );
    i32::from(failed > 0) * 101
}

#[macro_export]
macro_rules! tests {
    ($($(#[$attribute:meta])* $name:ident),* $(,)?) => {
        &[$($(#[$attribute])* (stringify!($name), $name as fn())),*]
    };
}

/// This same program as a child, in the given role.
pub fn child(scratch: &Scratch, role: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    isolate(&mut command, scratch);
    command.arg("--child").arg(role);
    command
}

/// The role this process was started in, if it is a child.
pub fn role() -> Option<String> {
    let mut arguments = std::env::args().skip(1);
    (arguments.next().as_deref() == Some("--child")).then(|| arguments.next().expect("a role"))
}

/// Points at which a child waits until its parent lets it go on.
pub struct Gates(TcpListener);

pub struct Held(TcpStream);

impl Gates {
    pub fn new() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").unwrap())
    }

    pub fn address(&self) -> String {
        self.0.local_addr().unwrap().to_string()
    }

    /// Waits until the child has arrived at this gate.
    pub fn reached(&self, name: &str) -> Held {
        // A child that has died will never come.
        self.0.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let stream = loop {
            match self.0.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if start.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(1)),
                Err(error) => panic!("nobody has come to {name}: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), name);
        Held(stream)
    }
}

impl Held {
    pub fn release(mut self) {
        self.0.write_all(b"!").unwrap();
    }
}

/// Called by the child. Blocks until the parent releases the gate.
pub fn hold(name: &str) {
    let mut stream = TcpStream::connect(std::env::var("GATES").expect("an address")).unwrap();
    writeln!(stream, "{name}").unwrap();
    stream.read_exact(&mut [0]).unwrap();
}
