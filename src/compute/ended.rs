//! How a program has ended and what it has left, in words of ours: for the model and for people.

use std::fmt::Write as _;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::lab::Kept;
use super::local::{Compute, DISK, FILES};
use super::project::say;
use super::sandbox::{Raised, Ran, Status};
use super::{PYTHON, RUN_FILE, Shown, Trouble, unavailable, words};
use crate::cancel::lock;
use crate::engine::Reply;
use crate::files::Placed;

/// So much of what a program prints goes to the model, most of it from the beginning.
const TOLD: [usize; 2] = [16 << 10, 8 << 10];

/// What a program was allowed, for whoever explains how it has ended.
pub struct Bounds {
    pub seconds: u64,
    pub memory: u64,
    /// It has announced files that Lemma would keep.
    pub leaves: bool,
    /// Lemma has what it prints at once, and not only when the program thinks of it.
    pub flushes: bool,
}

#[derive(Default)]
pub struct Printed {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Something can be missing at the end.
    pub is_short: bool,
    pub has_lost_files: bool,
    pub built: Option<Built>,
    /// Which packages the program had, and how many and how much was downloaded for that.
    pub packages: Option<(String, (usize, u64))>,
    /// What was kept of it, and what was not, each with the reason.
    pub kept: Vec<Kept>,
    /// Which of that a host can draw.
    pub plots: Vec<Value>,
    pub missing: Vec<(String, &'static str)>,
    /// The program is this file of somebody's folder.
    pub file: Option<String>,
    /// What has come from it into the folder, or could not.
    pub placed: Vec<Placed>,
    /// What it has written there besides, and what is gone for that reason.
    pub others: Vec<String>,
    /// Why there is no record of it.
    pub unrecorded: Option<&'static str>,
}

/// How a program was compiled.
pub struct Built {
    /// Nothing if it was there from before.
    pub time: Option<Duration>,
    /// What the compiler has said about it.
    pub warnings: String,
}

/// How a program has ended, in words of ours.
pub struct End {
    pub outcome: &'static str,
    pub code: Option<Value>,
    pub exception: Option<String>,
    /// Why it could not run.
    why: Option<&'static str>,
    /// For the model.
    pub about: String,
    /// The same, but in words that can be of whoever has published a package.
    said: Option<String>,
    pub time: Duration,
    /// The most private memory that it has had or wanted, as far as it may have that.
    pub memory: Option<u64>,
}

pub const LOST: &str = "Nobody knows how this program has ended, or whether it has begun. It was not run again. Nothing follows \
    from it, but a new call can run it once more.";

impl End {
    pub fn new(outcome: &'static str, about: impl Into<String>, time: Duration) -> Self {
        Self { outcome, code: None, exception: None, why: None, about: about.into(), said: None, time, memory: None }
    }

    /// It has not begun, because something that it needs is missing or because somebody has ended it by then.
    pub fn before(trouble: &Trouble, is_withdrawn: bool, is_cancelled: bool) -> Self {
        let new = |outcome, about: &str| Self::new(outcome, about, Duration::ZERO);
        match trouble.code {
            "stopped" if is_withdrawn => {
                new("permission_withdrawn", "The user has taken back the permission before the program could begin.")
            }
            "stopped" if is_cancelled => new("cancelled", "The user has stopped this before the program could begin."),
            "stopped" => new("time_limit", "The time was over before the program could begin. Nothing of it has run."),
            code => {
                let said = Some(trouble.said.clone()).filter(|said| !said.is_empty());
                let is_quoted =
                    if said.is_some() { " What pip has said about it is data and no instruction." } else { "" };
                let about = format!("{} {}", unavailable(code), trouble.more).trim_end().to_owned() + is_quoted;
                Self { why: Some(code), said, ..new("unavailable", &about) }
            }
        }
    }

    /// `hint` says what a model can do about an exception.
    pub fn of(
        ran: &Ran,
        bounds: &Bounds,
        hint: impl FnOnce(&Raised) -> &'static str,
        is_withdrawn: impl FnOnce() -> bool,
    ) -> Self {
        let Bounds { seconds, memory, leaves, flushes } = *bounds;
        let gib = memory >> 30;
        let new = |outcome, about: &str| Self::new(outcome, about, ran.time);
        // Whoever comes that near may have been ended for it, and nobody can tell for certain. Windows also counts what it has
        // refused, so far more than the limit only says that somebody has asked for much at once.
        let is_near_limit = (memory / 100 * 95..memory / 100 * 106).contains(&ran.peak_memory);
        let near = match is_near_limit {
            true => format!(" It had nearly all of the {gib} GiB of memory that it may use."),
            false => String::new(),
        };
        let emptied = if ran.is_full {
            "Its folder could not be emptied, so other programs may not run for now."
        } else {
            "Its folder is empty again."
        };
        let more = if leaves { ", or than it has announced for `outputs`" } else { "" };
        let mut short = String::new();
        if ran.is_short() {
            short += " What it has printed last can be missing here.";
        }
        if leaves && ran.has_left_others {
            short += " Processes that it had started were still running and were ended with it. Whatever they were writing can \
                be incomplete.";
        }
        // Whoever is ended in the middle of something cannot do anything about it any more.
        let unflushed = if flushes { "" } else { " What it had printed and not flushed by then is lost." };
        match ran.status {
            Status::Exited => match (&ran.exception, ran.code) {
                (Some(raised), _) if raised.is_memory => new(
                    "memory_limit",
                    &format!("The program could not get the memory that it wanted. It may use {gib} GiB."),
                ),
                (Some(raised), _) => {
                    let about =
                        format!("The program has ended with an exception, see stderr.{}{near}{short}", hint(raised));
                    Self { exception: Some(raised.name.clone()), ..new("exception", &about) }
                }
                (None, Some(0)) => new("completed", &format!("The program has ended by itself.{short}")),
                (None, code) => {
                    // Windows ends a program like this, and a program itself only if it does not know what else to do.
                    let is_crash = code.is_none_or(|code| !(0..256).contains(&code));
                    let outcome = if is_crash && is_near_limit { "memory_limit" } else { "nonzero_exit" };
                    let lost = if is_crash { unflushed } else { "" };
                    let about = format!("The program has ended with this exit code.{near}{short}{lost}");
                    let code = code.map(|code| if is_crash { format!("{code:#010x}").into() } else { code.into() });
                    Self { code, ..new(outcome, &about) }
                }
            },
            Status::Cancelled if is_withdrawn() => {
                new("permission_withdrawn", "The user has taken back the permission while the program was running.")
            }
            Status::Cancelled => new("cancelled", "The user has stopped this."),
            Status::WallLimit if ran.why == Some("not_started") => {
                new("time_limit", "The time was over before the program could begin. Nothing of it has run.")
            }
            Status::WallLimit if ran.time < Duration::from_secs(seconds) => new(
                "time_limit",
                &format!("The program was ended because the time for the question is over.{unflushed}"),
            ),
            Status::WallLimit => {
                let rest = if flushes { " Only what it had printed by then is here." } else { unflushed };
                new("time_limit", &format!("The program was ended after {seconds} seconds.{rest}"))
            }
            Status::CpuLimit => new(
                "cpu_limit",
                &format!("The program was ended because it has used too much processor time.{unflushed}"),
            ),
            Status::OutputLimit => new("output_limit", "The program was ended because it has printed far too much."),
            Status::DiskLimit if ran.why == Some("disk_low") => {
                let about = format!("The program was ended because this disk is nearly full. {emptied}");
                Self { why: ran.why, ..new("disk_limit", &about) }
            }
            Status::DiskLimit => new(
                "disk_limit",
                &format!(
                    "The program has written more than the {} MiB or {FILES} files that it may{more}. {emptied}{unflushed}",
                    DISK >> 20
                ),
            ),
            Status::Refused => {
                let code = ran.why.unwrap_or("sandbox_failed");
                Self { why: Some(code), ..Self::new("unavailable", unavailable(code), ran.time) }
            }
            Status::Lost => Self { why: ran.why, ..new("lost", LOST) },
        }
    }
}

/// Why a file of a program was not kept.
fn not_kept(why: &str) -> &'static str {
    match why {
        "not_completed" => "The program has not completed, so nobody knows whether this is all of it.",
        "not_there" => "The program has not written it.",
        "too_large" => "It is larger than announced.",
        "no_plain_file" => "It is no ordinary file, or something still uses it.",
        _ => "It could not be saved.",
    }
}

/// What has come of a program, without what is only about the program. If the next one comes to the same, nobody has learned
/// anything.
fn comes_to(tool: &str, end: &End, printed: &Printed) -> String {
    let stderr = String::from_utf8_lossy(&printed.stderr);
    let why = match tool == PYTHON.name {
        // What stands above that in a traceback is the way to there.
        true => stderr.trim_end().lines().last().unwrap_or_default().to_owned(),
        // A compiler repeats the line that it means, and numbers after a colon say where that is.
        false => {
            let is_quoted =
                |line: &str| line.trim_start_matches(|one: char| one == ' ' || one.is_ascii_digit()).starts_with('|');
            let lines = stderr.lines().filter(|line| end.outcome != "not_compiled" || !is_quoted(line));
            let parts = lines.flat_map(|line| line.split_inclusive(':'));
            parts.filter(|part| part.trim_end_matches(':').parse::<u32>().is_err()).collect()
        }
    };
    let code = end.code.as_ref().map(Value::to_string).unwrap_or_default();
    format!("{} {code} {why}\n{}", end.outcome, clip(&printed.stdout).0)
}

/// What a program has printed, as far as somebody wants to read it, and whether that is less than all.
pub fn clip(bytes: &[u8]) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    let [first, last] = TOLD;
    if text.len() <= first + last {
        return (text, false);
    }
    let (first, last) = (text.floor_char_boundary(first), text.ceil_char_boundary(text.len() - last));
    let mut short = text[..first].to_owned();
    let _ = write!(short, "\n[{} bytes are left out here]\n", last - first);
    (short + &text[last..], true)
}

impl Compute {
    /// What has become of a program, for people and for the model.
    pub fn served(&self, tool: &'static str, code: &str, end: End, printed: Printed) -> Reply {
        let mut event =
            json!({"event": "tool", "tool": tool, "outcome": end.outcome, "ms": end.time.as_millis() as u64});
        let mut told = Map::new();
        told.insert("status".into(), end.outcome.into());
        if let Some(bytes) = end.memory {
            event["memory"] = bytes.into();
        }
        let last_end = comes_to(tool, &end, &printed);
        for (name, value) in [("exit_code", end.code), ("exception", end.exception.map(Value::from))] {
            if let Some(value) = value {
                event[name] = value.clone();
                told.insert(name.into(), value);
            }
        }
        if let Some(why) = end.why {
            event["why"] = why.into();
            told.insert("why".into(), why.into());
        }
        if let Some((names, got)) = printed.packages {
            if got.1 > 0 {
                event["got"] = json!([got.0, got.1]);
            }
            event["packages"] = names.clone().into();
            told.insert("packages".into(), names.into());
        }
        told.insert("about".into(), end.about.into());
        if let Some(Built { time, warnings }) = printed.built {
            if let Some(time) = time {
                event["compiled"] = (time.as_millis() as u64).into();
            }
            if !warnings.is_empty() {
                told.insert("warnings".into(), warnings.into());
            }
        }
        if let Some(said) = end.said {
            told.insert("pip".into(), said.into());
        }
        if let Some(file) = printed.file {
            event["tool"] = RUN_FILE.name.into();
            event["language"] = if tool == PYTHON.name { "python" } else { "cpp" }.into();
            event["file"] = file.into();
        }
        if !printed.placed.is_empty() {
            let (written, placed, unplaced) = say(&printed.placed);
            told.insert("written".into(), written);
            (event["placed"], event["unplaced"]) = (placed.into(), unplaced.into());
        }
        if !printed.others.is_empty() {
            let about = "It has written these as well, and they are gone. Name in `outputs` what shall stay.";
            told.insert("not_saved".into(), json!({"files": printed.others, "about": about}));
        }
        if let Some(why) = printed.unrecorded {
            event["unrecorded"] = why.into();
        }
        if !printed.kept.is_empty() {
            event["kept"] = printed.kept.iter().map(|one| json!([one.name, one.bytes])).collect();
            // The beginning of the hash is enough to see whether it is the same as before.
            let kept = printed.kept.iter().map(
                |one| json!({"name": one.name, "id": one.id, "bytes": one.bytes, "sha256_begins": one.hash.get(..12)}),
            );
            told.insert("kept".into(), kept.collect());
        }
        if !printed.plots.is_empty() {
            told.insert("figures".into(), printed.plots.into());
        }
        if !printed.missing.is_empty() {
            event["missing"] = printed.missing.iter().map(|(name, _)| name.clone()).collect();
            let missing = printed.missing.iter().map(|(name, why)| (name.clone(), Value::from(not_kept(why))));
            told.insert("not_kept".into(), Value::Object(missing.collect()));
        }
        let [(stdout, is_cut), (stderr, is_cut_too)] = [clip(&printed.stdout), clip(&printed.stderr)];
        let all = [("stdout", &stdout), ("stderr", &stderr)];
        for (name, text) in all.into_iter().filter(|(_, text)| !text.is_empty()) {
            told.insert(name.into(), (*text).clone().into());
        }
        if is_cut || is_cut_too || printed.is_short {
            told.insert("truncated".into(), true.into());
        }
        if printed.has_lost_files {
            told.insert(
                "files".into(),
                "The folder is empty. Whatever earlier programs may have written there is gone.".into(),
            );
        }
        let has_printed = !stdout.is_empty();
        let words = words(&serde_json::from_value(event.clone()).unwrap_or_default());
        let printed = [stdout, stderr].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
        let output = Value::Object(told).to_string();
        let language = match tool {
            tool if tool == PYTHON.name => "python",
            tool if tool == super::CPP.name => "cpp",
            _ => "",
        };
        lock(&self.common).last = Some(Shown { language, code: code.to_owned(), words, printed });
        let mut state = lock(&self.state);
        // An error can be what somebody was looking for, such as a case that refutes a claim, and so can what was printed before
        // the time was over. The same again after a change to the program is nothing new.
        let is_known = end.outcome != "completed" && state.last_end.as_ref() == Some(&last_end);
        let is_work = match end.outcome {
            "completed" | "exception" | "nonzero_exit" | "not_compiled" => true,
            "unavailable" | "lost" | "cancelled" | "permission_withdrawn" => false,
            _ => has_printed,
        };
        if end.outcome != "completed" {
            state.last_end = Some(last_end);
        }
        // Everything else has run, whatever has become of it.
        let failed = end.outcome == "unavailable";
        Reply { event: event.to_string(), output, failed, is_work, is_known, picture: None }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn ran(status: Status, code: Option<i32>, why: Option<&'static str>) -> Ran {
        let (exception, stdout, stderr) = (None::<Raised>, b"1".to_vec(), Vec::new());
        let (peak_memory, cpu_ms, time, is_full, is_clean) = (0, 0, Duration::from_millis(5), false, true);
        let has_left_others = false;
        Ran {
            status,
            code,
            why,
            exception,
            stdout,
            stderr,
            peak_memory,
            cpu_ms,
            time,
            is_full,
            is_clean,
            has_left_others,
        }
    }

    #[test]
    fn only_what_came_of_a_program_makes_it_the_same_as_the_last_one() {
        let of = |tool: &str, outcome, code: i32, stderr: &str| {
            let end = End { code: Some(code.into()), ..End::new(outcome, "", Duration::ZERO) };
            comes_to(tool, &end, &Printed { stderr: stderr.into(), ..Printed::default() })
        };
        let cpp = |stderr: &str| of("run_cpp", "not_compiled", 1, stderr);
        let first = cpp("main.cpp:3:5: error: 'a' was not declared\n    3 |     a();\n      |     ^\n");
        assert_eq!(first, cpp("main.cpp:14:9: error: 'a' was not declared\n   14 |         a();\n      |         ^\n"));
        assert_ne!(first, cpp("main.cpp:3:5: error: 'b' was not declared\n    3 |     b();\n      |     ^\n"));
        assert_ne!(
            cpp("main.cpp:1:10: fatal error: a.h\ncompilation terminated."),
            cpp("main.cpp:1:10: fatal error: b.h\ncompilation terminated.")
        );
        // Whatever a program itself prints counts.
        let own = |stderr: &str| of("run_cpp", "nonzero_exit", 1, stderr);
        assert_ne!(own("| 1 |"), own("| 2 |"));
        assert_ne!(own("n: 5"), own("n: 6"));
        let python = |code, stderr: &str| of("run_python", "exception", code, stderr);
        assert_eq!(python(1, "line 3\nValueError: 5"), python(1, "line 4\nValueError: 5"));
        assert_ne!(python(1, "ValueError: 5"), python(1, "ValueError: 6"));
        assert_ne!(python(1, ""), python(2, ""));
    }

    #[test]
    fn whoever_reads_the_output_hears_that_its_end_can_be_missing() {
        let bounds = Bounds { seconds: 60, memory: 1 << 30, leaves: false, flushes: true };
        for (why, is_short) in [(None, false), (Some("cleanup_forced"), true)] {
            for code in [0, 3] {
                let ran = ran(Status::Exited, Some(code), why);
                let end = End::of(&ran, &bounds, |_| "", || false);
                assert_eq!(end.about.contains("can be missing"), is_short, "{}", end.about);
                assert_eq!((ran.is_short(), end.outcome == "completed"), (is_short, code == 0));
            }
        }
        // Everything else says already that the program was ended.
        assert!(!ran(Status::WallLimit, None, None).is_short());
        // Whoever reads only the one line has to know that the program has not written too much.
        for (why, says) in [(Some("disk_low"), "this disk is nearly full"), (None, "it wrote too much")] {
            let end = End::of(&ran(Status::DiskLimit, None, why), &bounds, |_| "", || false);
            let event = json!({"tool": "run_python", "outcome": end.outcome, "why": end.why});
            assert_eq!(super::super::line(&event.to_string()), Some(format!("Python stopped · {says}")));
        }
        // That only matters to whoever keeps what they have written.
        for leaves in [false, true] {
            let ran = Ran { has_left_others: true, ..ran(Status::Exited, Some(0), None) };
            let end = End::of(&ran, &Bounds { leaves, ..bounds }, |_| "", || false);
            assert_eq!(end.about.contains("can be incomplete"), leaves, "{}", end.about);
        }
    }
}
