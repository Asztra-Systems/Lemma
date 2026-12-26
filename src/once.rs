//! `lemma run`: one prompt, one answer. Standard output holds only the answer.

use std::io::{self, Write};
use std::sync::Arc;

use crate::connect::Connection;
use crate::engine::{self, Control, Conversation, Event, Job, Limits};
use crate::os;
use crate::screen::{self, Escaper, Place};
use crate::turn::Reason;

pub struct Once {
    pub prompt: String,
    pub persist: bool,
    pub limits: Limits,
    /// Report how much work was done even for a plain answer.
    pub counts: bool,
}

pub fn run(once: Once, mut connection: Connection) -> i32 {
    let control = Arc::new(Control::new(once.persist, once.limits));
    let stopper = control.clone();
    os::on_interrupt(Some(Box::new(move || stopper.stop())));

    let mut answer = Answer { held: once.persist.then(String::new), ..Answer::default() };
    let job = Job { provider: &mut *connection.provider, checker: connection.checker, control: &control };
    let outcome = engine::run(&mut Conversation::default(), once.prompt, job, &mut |event| {
        if answer.show(event).is_err() {
            answer.broken = true;
            control.stop();
        }
    });
    if answer.finish(&outcome.answer).is_err() || answer.broken {
        return 1;
    }
    let mut notes: Vec<String> = screen::ending(&outcome, Place::Shell).into_iter().collect();
    if once.counts || outcome.requests > 1 {
        notes.push(format!("{}.", screen::work(&outcome)));
    }
    if !notes.is_empty() {
        note(&notes.join(" "));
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
