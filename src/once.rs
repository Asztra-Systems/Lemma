//! `lemma run`: one prompt, one answer. Standard output holds only the answer.

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use crate::attempt::AttemptFile;
use crate::connect::{Auth, Connection};
use crate::engine::{self, Control, Conversation, Event, Job, Limits};
use crate::os;
use crate::report::Report;
use crate::screen::{self, Escaper, Place};
use crate::turn::Reason;

pub struct Once {
    pub prompt: String,
    pub persist: bool,
    pub limits: Limits,
    /// Report how much work was done even for a plain answer.
    pub counts: bool,
    /// Missing if nobody has asked for one.
    pub report: Option<Report>,
    /// Gets the last work that is no answer. An empty file, or missing if nobody has asked for one.
    pub attempt: Option<AttemptFile>,
}

pub fn run(mut once: Once, mut connection: Connection) -> i32 {
    let control = Arc::new(Control::new(once.persist, once.limits));
    let stopper = control.clone();
    os::on_interrupt(Some(Box::new(move || stopper.stop())));

    if once.report.is_some() {
        connection.provider.measure();
    }
    let mut answer = Answer { held: once.persist.then(String::new), ..Answer::default() };
    let mut attempt = once.attempt.map(|file| Attempt { file, said: String::new(), is_kept: true });
    let job =
        Job { provider: &mut *connection.provider, checker: connection.checker, control: &control, journal: None };
    let outcome = engine::run(&mut Conversation::default(), once.prompt, job, &mut |event| {
        if let Some(report) = &mut once.report {
            report.take(&event);
        }
        if let Some(attempt) = &mut attempt {
            attempt.take(&event);
        }
        if answer.show(event).is_err() {
            answer.broken = true;
            control.stop();
        }
    });
    let is_read = answer.finish(&outcome.answer).is_ok() && !answer.broken;
    let is_reported = || once.report.is_none_or(|report| report.close(&outcome, is_read).is_ok());
    if !is_read {
        is_reported();
        return 1;
    }
    if let Some(attempt) = &mut attempt
        && outcome.draft.is_none()
    {
        attempt.keep("");
    }
    let vendor = connection.auth.map(Auth::vendor);
    let mut notes: Vec<String> = screen::ending(&outcome, vendor, Place::Shell).into_iter().collect();
    if once.counts || outcome.requests > 1 {
        notes.push(format!("{}.", screen::work(&outcome)));
    }
    if let Some(draft) = outcome.draft {
        let place = match &attempt {
            Some(attempt) if attempt.is_kept => "It is in the file for it.",
            Some(_) => "It is above.",
            None => "It is above. --attempt keeps it.",
        };
        notes.push(format!("{} {place}", screen::drafted(draft)));
    }
    if !notes.is_empty() {
        note(&notes.join(" "));
    }
    if !is_reported() {
        note("The report could not be written.");
        return 1;
    }
    if let Some(attempt) = attempt.filter(|attempt| !attempt.is_kept) {
        let instead = attempt.file.spare().and_then(Path::file_name).map(|name| name.to_string_lossy());
        let instead = instead
            .map(|name| format!(" The latest one that could be written is next to it in {name}."))
            .unwrap_or_default();
        note(&format!(
            "The file for the attempt could not be brought up to date, so do not rely on what is in there.{instead}"
        ));
        return 1;
    }
    match outcome.reason {
        Reason::Answered | Reason::Supported | Reason::Unverified => 0,
        Reason::Stopped => 130,
        _ => 1,
    }
}

/// Writes a line to standard error. A closed standard error is not worth failing for.
pub fn note(line: &str) {
    let _ = writeln!(io::stderr(), "lemma: {}", screen::escape(line));
}

/// Work that is no answer, in a file for whoever wants to have it anyway.
struct Attempt {
    file: AttemptFile,
    /// What the current attempt has said so far.
    said: String,
    is_kept: bool,
}

impl Attempt {
    fn take(&mut self, event: &Event<'_>) {
        match event {
            Event::Text(text) => self.said.push_str(text),
            Event::Attempt(_) => self.said.clear(),
            // From here on it is there, whatever happens to the next request or to this process.
            Event::Drafted(_) => self.keep(&screen::escape(self.said.trim())),
            _ => {}
        }
    }

    fn keep(&mut self, text: &str) {
        let end = if text.is_empty() { "" } else { "\n" };
        self.is_kept = self.file.put(&format!("{text}{end}")).is_ok();
    }
}

/// Splits what a finished attempt said into its progress and its answer.
fn parted<'a>(said: &'a str, answer: &str) -> (&'a str, &'a str) {
    match said.strip_suffix(answer) {
        Some(before) if !answer.is_empty() => said.split_at(before.len()),
        _ => ("", said),
    }
}

#[derive(Default)]
struct Answer {
    /// With Persist, the current attempt. Whether it is the answer is only known once it has ended.
    held: Option<String>,
    escaper: Escaper,
    unfinished_line: bool,
    broken: bool,
}

impl Answer {
    fn show(&mut self, event: Event<'_>) -> io::Result<()> {
        match event {
            Event::Text(text) => match &mut self.held {
                Some(held) => held.push_str(text),
                None => return self.print(text),
            },
            Event::Check { result, .. } => {
                note(&format!("{}: {}", if result.accepted { "accepted" } else { "rejected" }, result.summary));
            }
            // Nothing can add to the only question there is.
            Event::Amended(_) | Event::Left(_) | Event::Addressed { .. } | Event::Drafted(_) | Event::Settled(..) => {}
            Event::Rolled(_) => note(screen::ROLLED),
            Event::Withheld => note(screen::WITHHELD),
            Event::Attempt(number) => {
                let earlier = self.held.as_mut().map(std::mem::take).unwrap_or_default();
                note(&format!("attempt {} was not the answer:\n{}", number - 1, earlier.trim_end()));
            }
        }
        Ok(())
    }

    fn print(&mut self, text: &str) -> io::Result<()> {
        let mut safe = String::with_capacity(text.len());
        self.escaper.push(text, &mut safe);
        if let Some(last) = safe.chars().next_back() {
            self.unfinished_line = last != '\n';
        }
        let mut stdout = io::stdout().lock();
        stdout.write_all(safe.as_bytes())?;
        stdout.flush()
    }

    fn finish(&mut self, answer: &str) -> io::Result<()> {
        if let Some(held) = self.held.take() {
            let (progress, answer) = parted(&held, answer);
            if !progress.trim().is_empty() {
                note(progress.trim());
            }
            self.print(answer)?;
        }
        if self.unfinished_line { self.print("\n") } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_kept_apart_from_the_answer() {
        assert_eq!(parted("Checking.\n\nIt is 3.", "It is 3."), ("Checking.\n\n", "It is 3."));
        assert_eq!(parted("It is 3.", "It is 3."), ("", "It is 3."));
        // An attempt that was cut off has no answer, and what there is of it stays visible.
        assert_eq!(parted("It is", ""), ("", "It is"));
        assert_eq!(parted("It is", "Something else"), ("", "It is"));
    }
}
