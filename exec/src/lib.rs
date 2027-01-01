//! Runs one program in a sandbox of Windows and says what has become of it.
//!
//! There are two processes. Lemma decides on a [`Plan`], holds a job around everything ([`supervise`]) and believes only what
//! it can see. The helper `lemma-exec` is the only one with Microsoft's MXC SDK, and it builds the sandbox (`contain`). Lemma
//! can end the work and count what is left without asking the helper. What a program can open at all is in [`mod@key`]. Nothing in
//! here can run a program without a sandbox,
//! except for [`consult`], which is only for a part of Lemma itself.
#![cfg(windows)]

#[cfg(feature = "mxc")]
mod contain;
#[cfg(feature = "mxc")]
pub mod help;
mod job;
mod key;
pub mod place;
pub mod supervise;
mod wire;

pub use job::{consult, is_elevated, memory, system};

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Raised whenever a request or an answer changes its meaning. Both sides have to have the same.
pub const PROTOCOL: u32 = 6;

/// Everything that one execution may do. There is no field for a network, a window, a variable or a capability.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Which operation of Lemma this is.
    pub id: String,
    /// The program and its arguments, one by one. No shell reads them.
    pub program: String,
    pub arguments: Vec<String>,
    /// Can be read: the runtime and the copies of what goes in.
    pub readable: Vec<String>,
    /// Can be written: what belongs to this work only.
    pub writable: Vec<String>,
    pub directory: String,
    pub limits: Limits,
}

/// The longest that anything can go on, and how much processor time it can use by then. Lemma decides about everything below
/// that, for each kind of work.
const LONGEST_MS: u64 = 86_400_000;
const MOST_CPU_MS: u64 = 2 * LONGEST_MS;

/// What an execution may use. Windows itself keeps to the number of processes and to the memory. Lemma watches the rest and
/// ends the program soon after it has gone too far.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub wall_ms: u64,
    /// Processor time of all processes together, their own and that of Windows for them. Windows watches their own as well.
    pub cpu_ms: u64,
    /// Private memory of all processes together. What they share without a file is not in it, and Windows has no limit for
    /// that. The helper has four megabytes more, and nobody can say that the program does not get them.
    pub memory: u64,
    pub processes: u32,
    /// Standard output and error together.
    pub output: u64,
    /// Everything in the writable directories together. This is watched, not enforced: a fast program gets further.
    pub disk: u64,
    pub files: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The program ended by itself. That says nothing about what it has worked out.
    Exited,
    Cancelled,
    WallLimit,
    CpuLimit,
    OutputLimit,
    DiskLimit,
    /// The sandbox could not be built as asked for. Nothing of the plan has run.
    Refused,
    /// It began, and nobody knows how it ended.
    Lost,
}

/// What the deciding side knows in the end.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub status: Status,
    pub code: Option<i32>,
    /// A word of ours, never one of the SDK.
    pub why: Option<&'static str>,
    /// Seen: no process is left, neither in the job nor any that was in it when it ended. A request to end them is not enough.
    pub is_clean: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub processes: u32,
    /// Some of them were still at work when the program ended by itself, and were ended then.
    pub has_left_others: bool,
    pub peak_memory: u64,
    pub cpu_ms: u64,
    pub disk: u64,
    pub time: Duration,
}

/// What the side with the SDK reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    Probed,
    Started {
        pid: u32,
    },
    /// The program has ended by itself.
    Exited {
        code: i32,
    },
    Refused {
        why: Why,
    },
    /// The SDK has let go of the program and everything it has started.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Unavailable,
    /// A program could open what belongs to the user.
    Exposed,
    Unsupported,
    Malformed,
    Failed,
}

impl Why {
    pub fn word(self) -> &'static str {
        match self {
            Self::Unavailable => "sandbox_unavailable",
            Self::Exposed => "isolation_unavailable",
            Self::Unsupported => "policy_unsupported",
            Self::Malformed => "request_malformed",
            Self::Failed => "sandbox_failed",
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Whether two names are the same for the files of Windows.
fn is_same(one: &[u16], other: &[u16]) -> bool {
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
    unsafe { CompareStringOrdinal(one.as_ptr(), one.len() as i32, other.as_ptr(), other.len() as i32, 1) == CSTR_EQUAL }
}

impl Plan {
    /// Whether it says what it has to say and nothing odd. The helper checks what it gets once more.
    pub fn is_valid(&self) -> bool {
        let is_place = |path: &String| {
            let bytes = path.as_bytes();
            path.len() < 1_000
                && bytes.len() > 3
                && bytes[0].is_ascii_alphabetic()
                && &bytes[1..3] == b":\\"
                && !path.contains('/')
                && !path.contains('\0')
                && !path[2..].contains(':')
                && path.split('\\').all(|part| !part.is_empty() && !part.ends_with(['.', ' ']))
        };
        let is_below = |path: &str, root: &str| {
            let (path, root) = (wide(path), wide(root));
            path.len() > root.len() && path[root.len()] == u16::from(b'\\') && is_same(&path[..root.len()], &root)
        };
        let limits = &self.limits;
        (1..=64).contains(&self.id.len())
            && self.id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && [&self.readable, &self.writable]
                .iter()
                .all(|list| list.len() <= 64 && list.iter().all(is_place))
            && is_place(&self.program)
            // Windows would give anything else to a shell of its choice.
            && self.program.to_ascii_lowercase().ends_with(".exe")
            && self.readable.iter().any(|root| is_below(&self.program, root))
            && self.writable.iter().all(|place| {
                self.readable.iter().chain(self.writable.iter().filter(|other| *other != place)).all(|other| {
                    !is_same(&wide(place), &wide(other)) && !is_below(place, other) && !is_below(other, place)
                })
            })
            && self.writable.contains(&self.directory)
            && self.arguments.len() <= 64
            && self.arguments.iter().all(|argument| !argument.contains('\0'))
            && self.arguments.iter().map(String::len).sum::<usize>() <= 16_000
            && (1..=LONGEST_MS).contains(&limits.wall_ms)
            && (1..=MOST_CPU_MS).contains(&limits.cpu_ms)
            && ((16 << 20)..=(8 << 30)).contains(&limits.memory)
            && (1..=64).contains(&limits.processes)
            && (1..=(16 << 20)).contains(&limits.output)
            && (1..=(4 << 30)).contains(&limits.disk)
            && (1..=50_000).contains(&limits.files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Plan {
        Plan {
            id: "a-1".into(),
            program: r"C:\r\python.exe".into(),
            arguments: vec!["-I".into()],
            readable: vec![r"C:\r".into(), r"C:\x\in".into()],
            writable: vec![r"C:\x\tmp".into(), r"C:\x\out".into()],
            directory: r"C:\x\tmp".into(),
            limits: Limits {
                wall_ms: 1_000,
                cpu_ms: 1_000,
                memory: 64 << 20,
                processes: 1,
                output: 1_000,
                disk: 1 << 20,
                files: 10,
            },
        }
    }

    #[test]
    fn a_plan_names_whole_places_and_a_program_that_it_can_read() {
        assert!(plan().is_valid());
        for (name, spoil) in [
            ("relative", (|plan: &mut Plan| plan.readable.push(r"in".into())) as fn(&mut Plan)),
            ("a drive", |plan| plan.writable.push(r"C:\".into())),
            ("upwards", |plan| plan.writable.push(r"C:\x\..\y".into())),
            ("a stream", |plan| plan.readable.push(r"C:\x\in:s".into())),
            ("a share", |plan| plan.readable.push(r"\\server\share".into())),
            ("a device", |plan| plan.readable.push(r"\\?\C:\x".into())),
            ("a dot at the end", |plan| plan.writable.push(r"C:\x\tmp.".into())),
            ("a program elsewhere", |plan| plan.program = r"C:\Windows\System32\cmd.exe".into()),
            ("a program beside", |plan| plan.program = r"C:\rr\python.exe".into()),
            ("a script", |plan| plan.program = r"C:\r\a.bat".into()),
            ("writing to the runtime", |plan| plan.writable.push(r"C:\R".into())),
            ("writing above the input", |plan| plan.writable.push(r"C:\x".into())),
            ("writing below the input", |plan| plan.writable.push(r"C:\x\in\a".into())),
            ("writing above the input with a stroke at the end", |plan| plan.writable.push(r"C:\x\".into())),
            ("writing to the input with two strokes", |plan| plan.writable.push(r"C:\x\\in".into())),
            ("writing below an input with a stroke at the end", |plan| {
                plan.readable.push(r"C:\y\".into());
                plan.writable.push(r"C:\y\a".into());
            }),
            ("writing to an input in other letters", |plan| {
                plan.readable.push(r"C:\é".into());
                plan.writable.push(r"C:\É".into());
            }),
            ("writing below an input in other letters", |plan| {
                plan.readable.push(r"C:\ασ".into());
                plan.writable.push(r"C:\ΑΣ\a".into());
            }),
            ("much to say", |plan| plan.arguments = vec!["a".repeat(8_000), "a".repeat(8_001)]),
            ("many words", |plan| plan.arguments = vec!["a".into(); 65]),
            ("a directory elsewhere", |plan| plan.directory = r"C:\x\in".into()),
            ("a zero", |plan| plan.arguments.push("a\0b".into())),
            ("no time", |plan| plan.limits.wall_ms = 0),
            ("more than a day", |plan| plan.limits.wall_ms = 86_400_001),
            ("more than two processors for a day", |plan| plan.limits.cpu_ms = 172_800_001),
            ("much memory", |plan| plan.limits.memory = 9 << 30),
            ("an odd name", |plan| plan.id = r"..\a".into()),
        ] {
            let mut plan = plan();
            spoil(&mut plan);
            assert!(!plan.is_valid(), "{name}");
        }
        let mut long = plan();
        (long.limits.wall_ms, long.limits.cpu_ms, long.limits.memory) = (86_400_000, 172_800_000, 8 << 30);
        assert!(long.is_valid());
        let odd = r#"{"id":"a","program":"C:\\r\\p.exe","arguments":[],"readable":[],"writable":[],"directory":"","limits":{},"network":true}"#;
        assert!(serde_json::from_str::<Plan>(odd).is_err());
    }
}
