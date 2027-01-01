//! Whether a proof shows that a formula has no solution. Two checkers look at it that have nothing in common: `lrat` in this process
//! and cake_lpr in the sandbox. It counts only if both accept it, and it is refused only if both refuse it.
//!
//! A proof names the clauses of its formula by their numbers, so both have to count them in the same way. cake_lpr also reads
//! a formula with comments, with more spaces, with the ends of lines from Windows or with a literal twice in a clause. But it
//! counts clauses that are always true, which Lemma leaves out, and it refuses a clause that goes over two lines. So this only
//! takes the one text that Lemma writes for a formula, byte for byte.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::lab::halted;
use super::super::sandbox::Install;
use super::super::{Halt, SPLIT, UNCLEAR};
use super::dimacs::{Dropped, Formula};
use super::lrat::{self, Refusal};
use super::programs::{Heard, Memory, Opened, heard};

/// So much memory may the checker in this process use besides the formula.
const ROOM: u64 = 192 << 20;

/// What one of the two says.
#[derive(Debug)]
enum Word {
    Right,
    /// Why it is none.
    Wrong(String),
    /// Why it does not say so or so.
    Open(&'static str),
}

/// What has come of it.
#[derive(Default)]
pub struct Found {
    pub verdict: &'static str,
    pub why: Option<String>,
    /// How many variables and clauses the formula has.
    pub size: Option<(u64, u64)>,
    /// What each of them has said and used, for the record.
    pub printed: Value,
    pub code: Option<i32>,
    pub cpu_ms: u64,
    pub memory: u64,
}

fn nothing(why: impl Into<String>) -> Found {
    Found { verdict: "inconclusive", why: Some(why.into()), ..Found::default() }
}

/// A sentence as a part of another one.
fn part(text: &str) -> String {
    let mut letters = text.trim_end_matches('.').chars();
    letters.next().map(|first| first.to_lowercase().chain(letters).collect()).unwrap_or_default()
}

/// Lets both look at a proof, each for so many seconds at most. Both files stay open until then, so nobody changes them.
pub fn check(
    install: &Install,
    programs: &Opened,
    place: &Path,
    files: [(&File, &Path); 2],
    seconds: u64,
    halt: &Halt,
) -> io::Result<Found> {
    let [(mut formula_file, formula_at), (mut proof_file, proof_at)] = files;
    let over = || nothing(if halt.cancel.tripped() { "cancelled" } else { "time_limit" });
    formula_file.rewind()?;
    let (formula, dropped) = match super::read(formula_file, halt) {
        Ok(read) => read,
        Err(trouble) => {
            return Ok(match trouble.code {
                "stopped" => over(),
                "formula_unfit" => nothing(format!("{UNCLEAR}{}", part(&trouble.more))),
                _ => nothing("artifact_damaged"),
            });
        }
    };
    let size = Some((u64::from(formula.variables()), formula.count() as u64));
    formula_file.rewind()?;
    if dropped != Dropped::default() || !is_own_text(&formula, halt.over(formula_file)) {
        if halt.is_over() {
            return Ok(over());
        }
        let why = format!(
            "{UNCLEAR}the formula is not in the one form that both checkers read in the same way, and solve_sat keeps it in that form"
        );
        return Ok(Found { size, ..nothing(why) });
    }
    proof_file.rewind()?;
    let until = Instant::now() + Duration::from_secs(seconds);
    let (own, report) = match lrat::check(&formula, proof_file, ROOM, &|| halt.is_over() || Instant::now() >= until) {
        Ok(report) => (Word::Right, Some(report)),
        Err(Refusal::Stopped) if halt.is_over() => return Ok(over()),
        Err(Refusal::Stopped) => (Word::Open("has run out of time"), None),
        Err(Refusal::Memory) => (Word::Open("has run out of memory"), None),
        Err(Refusal::Storage) => return Ok(nothing("artifact_damaged")),
        Err(refusal) => (Word::Wrong(part(&refusal.to_string())), None),
    };
    let longest = formula.clauses().map(<[i32]>::len).max().unwrap_or(0) as u64;
    let longest = longest.max(report.as_ref().map_or(0, |report| u64::from(report.longest)));
    // The other one can take minutes, and it reads the formula by itself.
    drop(formula);
    let own_text = match (&own, &report) {
        (Word::Right, Some(report)) => json!({"accepts": true, "added": report.added, "accepted_as_rat": report.rat,
            "removed": report.removed, "bytes": report.bytes}),
        (Word::Wrong(why), _) => json!({"accepts": false, "why": why}),
        (Word::Open(why), _) => json!(why),
        _ => Value::Null,
    };
    let work = place.join("work");
    std::fs::create_dir(&work)?;
    let id = place.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let bytes = |file: &File| file.metadata().map(|about| about.len());
    let mut memory = Memory::new(bytes(formula_file)?, bytes(proof_file)?, longest);
    let (mut tries, mut is_last) = (Vec::new(), false);
    let until = Instant::now() + Duration::from_secs(seconds);
    let (mut cpu_ms, mut peak) = (0, 0);
    loop {
        let left = until.saturating_duration_since(Instant::now()).as_millis().max(1) as u64;
        let ran = programs.check(install, (id, &work), [formula_at, proof_at], memory, left, halt)?;
        (cpu_ms, peak) = (cpu_ms + ran.cpu_ms, peak.max(ran.peak_memory));
        let said = String::from_utf8_lossy(&ran.stderr[..ran.stderr.len().min(500)]).into_owned();
        tries.push(json!({"heap_mb": memory.heap, "stack_mb": memory.stack, "exit_code": ran.code, "stderr": said,
            "ms": ran.time.as_millis() as u64}));
        let printed = |tries: Vec<Value>| json!({"own_checker": own_text, "cake_lpr": tries});
        let other = match halted(&ran) {
            Some("time_limit" | "cpu_limit") if !halt.is_over() => Word::Open("has run out of time"),
            Some(why) => {
                return Ok(Found { size, printed: printed(tries), cpu_ms, memory: peak, ..nothing(why) });
            }
            None => match heard(ran.code, &ran.stdout, &ran.stderr) {
                Heard::Verified => Word::Right,
                Heard::Refused => Word::Wrong(String::new()),
                Heard::NoMemory => Word::Open("did not get the memory that it needs"),
                Heard::Odd => Word::Open("has not ended as it should"),
                Heard::Short(short) => match memory.after(short).filter(|_| !is_last) {
                    Some(more) => {
                        (memory, is_last) = (more, true);
                        continue;
                    }
                    None => Word::Open("has run out of memory"),
                },
            },
        };
        let (verdict, why) = together(&own, &other);
        return Ok(Found { verdict, why, size, printed: printed(tries), code: ran.code, cpu_ms, memory: peak });
    }
}

/// Nobody is believed alone.
fn together(own: &Word, other: &Word) -> (&'static str, Option<String>) {
    let says = |word: &Word| match word {
        Word::Right => "accepts the proof".to_owned(),
        Word::Wrong(why) if why.is_empty() => "refuses it".into(),
        Word::Wrong(why) => format!("refuses it ({why})"),
        Word::Open(why) => (*why).into(),
    };
    match (own, other) {
        (Word::Right, Word::Right) => ("accepted", None),
        (Word::Wrong(why), Word::Wrong(_)) => ("rejected", Some(why.clone())),
        _ => ("inconclusive", Some(format!("{SPLIT}Lemma's own checker {}, and cake_lpr {}", says(own), says(other)))),
    }
}

/// Whether this is byte for byte what Lemma writes for this formula.
fn is_own_text(formula: &Formula, from: impl Read) -> bool {
    struct Same<R>(R, Vec<u8>);
    impl<R: Read> Write for Same<R> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.1.resize(bytes.len(), 0);
            self.0.read_exact(&mut self.1)?;
            if self.1 == bytes { Ok(bytes.len()) } else { Err(ErrorKind::InvalidData.into()) }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut same = Same(from, Vec::new());
    formula.write(&mut same).is_ok() && matches!(same.0.read(&mut [0]), Ok(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compute::{sat::MOST, undecided};

    #[test]
    fn nobody_is_believed_alone() {
        let words =
            || [Word::Right, Word::Wrong("in the line for clause 7, no".into()), Word::Open("has run out of time")];
        let found = words().map(|own| words().map(|other| together(&own, &other)));
        for (at, row) in found.iter().enumerate() {
            for (other, (verdict, why)) in row.iter().enumerate() {
                let expected = match (at, other) {
                    (0, 0) => "accepted",
                    (1, 1) => "rejected",
                    _ => "inconclusive",
                };
                assert_eq!((*verdict, why.is_none()), (expected, expected == "accepted"));
            }
        }
        assert_eq!(found[1][1].1.as_deref(), Some("in the line for clause 7, no"));
        let words = undecided(found[1][0].1.as_ref().unwrap());
        assert_eq!(
            words,
            "Lemma's own checker refuses it (in the line for clause 7, no), and cake_lpr accepts the proof."
        );
        let words = undecided(found[0][2].1.as_ref().unwrap());
        assert_eq!(words, "Lemma's own checker accepts the proof, and cake_lpr has run out of time.");
    }

    #[test]
    fn only_the_text_that_lemma_writes_is_taken() {
        const OWN: &str = "p cnf 3 2\n1 -2 0\n3 0\n";
        let is_own = |text: &str| {
            let (formula, dropped) = Formula::read(text.as_bytes(), MOST).unwrap();
            dropped == Dropped::default() && is_own_text(&formula, text.as_bytes())
        };
        assert!(is_own(OWN) && is_own("p cnf 0 1\n0\n") && is_own("p cnf 0 0\n"));
        for other in [
            &format!("c by hand\n{OWN}"),
            &OWN.replace('\n', "\r\n"),
            &OWN.replace("1 -2", "1  -2"),
            &OWN.replace("1 -2 0\n", "1 -2 0 "),
            &OWN.replace("1 -2", "1 -2 1"),
            &OWN.replace("3 2\n", "3 3\n1 -1 0\n"),
            &format!("{OWN}\n"),
            OWN.trim_end(),
        ] {
            assert!(!is_own(other), "{other:?}");
        }
        // It is compared to its end, also behind the piece that is written first.
        let long: String = (0..5_000).map(|_| "1 -2 0\n").collect();
        let long = format!("p cnf 3 5000\n{long}");
        assert!(is_own(&long) && !is_own(&(long[..long.len() - 5].to_owned() + "3  0\n")));
    }
}
