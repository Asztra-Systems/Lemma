//! `lemma run`: one prompt, one answer. Standard output holds only the answer.

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use crate::attempt::AttemptFile;
use crate::compute::{self, Compute, Kit, Step};
use crate::connect::{Auth, Connection};
use crate::engine::{self, Control, Conversation, Event, Job, Limits, Mode, Tools, Work};
use crate::history;
use crate::os;
use crate::report::Report;
use crate::screen::{self, Escaper, Place};
use crate::turn::Reason;
use crate::web::{Research, Web};

pub struct Once {
    pub prompt: String,
    pub mode: Mode,
    pub limits: Limits,
    /// Report how much work was done even for a plain answer.
    pub counts: bool,
    /// Missing if nobody has asked for one.
    pub report: Option<Report>,
    /// How far the model may look around in public.
    pub web: Web,
    /// Gets the last work that is no answer. An empty file, or missing if nobody has asked for one.
    pub attempt: Option<AttemptFile>,
    /// Lets the model run programs. Only for whoever says so, because nobody is there to ask.
    pub compute: Option<Compute>,
}

pub fn run(mut once: Once, mut connection: Connection) -> i32 {
    let control = Arc::new(Control::new(once.mode == Mode::Persist, once.limits));
    control.set_web(once.web);
    let stopper = control.clone();
    os::on_interrupt(Some(Box::new(move || stopper.stop())));

    if once.report.is_some() {
        connection.provider.measure();
    }
    let mut answer = Answer { held: (once.mode != Mode::Usual).then(String::new), ..Answer::default() };
    let mut attempt =
        once.attempt.map(|file| Attempt { file, said: String::new(), last: String::new(), is_kept: true });
    let kit = Kit { own: connection.checker.map(|own| own as _), compute: once.compute.as_ref() };
    let job = Job { provider: &mut *connection.provider, checker: Some(&kit), control: &control, journal: None };
    if let Some(compute) = &once.compute {
        // That a program runs shows once it has ended. A download is something that takes its time, and it is not on this
        // computer. A search can take an hour.
        let is_short = |step: &Step| match step {
            Step::Compiling(_) => true,
            Step::Running(what) => *what != compute::CADICAL,
            _ => false,
        };
        let tell = move |step: Step| step.words().filter(|_| !is_short(&step)).iter().for_each(|words| note(words));
        compute.on_begin(Some(Arc::new(tell)));
    }
    let mut conversation = Conversation::default();
    let work = Work::begin_as(&mut conversation, once.prompt, kit.tools(), once.mode, &*job.provider);
    let outcome = engine::go_on(&mut conversation, work, job, &mut |event| {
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
    if let Some(attempt) = &mut attempt {
        // Once more, because somebody can have been there since. Without anybody who has read the answer, this is all
        // that is left.
        let last = if is_read && outcome.draft.is_none() { String::new() } else { std::mem::take(&mut attempt.last) };
        attempt.keep(last);
    }
    let misplaced = attempt.as_ref().filter(|attempt| !attempt.is_kept).map(Attempt::misplaced);
    let unsettled = (once.mode == Mode::Native && outcome.is_unresolved).then_some(screen::NOT_CONFIRMED);
    let is_reported = || once.report.is_none_or(|report| report.close(&outcome, is_read).is_ok());
    if !is_read {
        is_reported();
        unsettled.into_iter().chain(screen::overrun(&outcome).as_deref()).chain(misplaced.as_deref()).for_each(note);
        return 1;
    }
    let vendor = connection.auth.map(Auth::vendor);
    let research = Research::of((1..).zip(&conversation.items));
    cited(&research, outcome.span()).iter().for_each(|line| note(line));
    let mut notes: Vec<String> = screen::ending(&outcome, vendor, Place::Shell).into_iter().collect();
    if once.counts || outcome.requests > 1 {
        notes.push(format!("{}.", screen::work(&outcome)));
    }
    notes.extend(unsettled.map(str::to_owned));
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
    misplaced.as_deref().into_iter().for_each(note);
    if !is_reported() {
        note("The report could not be written.");
        return 1;
    }
    if misplaced.is_some() {
        return 1;
    }
    match outcome.reason {
        Reason::Answered | Reason::Supported | Reason::Unverified => 0,
        Reason::Stopped => 130,
        _ => 1,
    }
}

/// What these items cite, a line for each address. That comes first, because a title can be anything. Nobody but the model
/// has compared the two.
fn cited(research: &Research, (after, last): (u64, u64)) -> Vec<String> {
    let lines = research.cited(after, last).map(|(source, form)| match form.title.as_deref().or(source.title()) {
        Some(title) => format!("source: {} {title:?}", form.url),
        None => format!("source: {}", form.url),
    });
    let left_out = research.unlisted.iter().filter(|item| **item > after && **item <= last).count();
    lines.chain(screen::unlisted(left_out)).collect()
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
    /// What the file should have.
    last: String,
    is_kept: bool,
}

impl Attempt {
    fn take(&mut self, event: &Event<'_>) {
        match event {
            Event::Text(text) => self.said.push_str(text),
            Event::Attempt(_) => self.said.clear(),
            // From here on it is there, whatever happens to the next request or to this process.
            Event::Drafted(_) => self.keep(screen::escape(self.said.trim())),
            _ => {}
        }
    }

    fn keep(&mut self, text: String) {
        let end = if text.is_empty() { "" } else { "\n" };
        self.is_kept = self.file.put(&format!("{text}{end}")).is_ok();
        self.last = text;
    }

    /// What to say if the latest attempt is not where it should be.
    fn misplaced(&self) -> String {
        let name = |path: Option<&Path>| Some(path?.file_name()?.to_string_lossy().into_owned());
        let mut text = match self.last.is_empty() {
            true => "The file for the attempt could not be emptied.".to_owned(),
            false => "The file for the attempt does not have the latest one.".to_owned(),
        };
        if let Some(name) = name(self.file.spare()) {
            text += &format!(" The latest one that could be written is next to it in {name}.");
        }
        if let Some(name) = name(self.file.stray()) {
            text += &format!(" What somebody else had put there is in {name}.");
        }
        text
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
    /// The current attempt, if it can say more than the answer. Which part that is shows once it has ended.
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
                note(&history::checked(result.accepted, &result.summary));
            }
            // Nothing can add to the only question there is.
            Event::Amended(_) | Event::Left(_) | Event::Addressed { .. } | Event::Drafted(_) | Event::Settled(..) => {}
            Event::Rolled(_) => note(screen::ROLLED),
            Event::Hosted(event) => compute::line(event).iter().for_each(|line| note(line)),
            Event::Web(act) => act.words().iter().for_each(|words| note(words)),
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

    /// Another program has the file to itself for so long that nobody waits for it.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_not_as_it_should_be_is_named() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = std::env::temp_dir().join(format!("lemma-once-{}", crate::vault::opaque().unwrap()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("attempt.txt");
        let file = AttemptFile::new(&path).unwrap();
        let mut attempt = Attempt { file, said: String::new(), last: String::new(), is_kept: true };
        attempt.keep("First.".into());
        assert!(attempt.is_kept);
        let reader = std::fs::File::options().read(true).share_mode(1).open(&path).unwrap();
        attempt.keep(String::new());
        assert!(!attempt.is_kept);
        assert_eq!(attempt.misplaced(), "The file for the attempt could not be emptied.");
        attempt.keep("Second.".into());
        let told = attempt.misplaced();
        assert!(told.contains("does not have the latest one") && told.contains("next to it in lemma-"), "{told}");
        drop((reader, attempt));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn progress_is_kept_apart_from_the_answer() {
        assert_eq!(parted("Checking.\n\nIt is 3.", "It is 3."), ("Checking.\n\n", "It is 3."));
        assert_eq!(parted("It is 3.", "It is 3."), ("", "It is 3."));
        // An attempt that was cut off has no answer, and what there is of it stays visible.
        assert_eq!(parted("It is", ""), ("", "It is"));
        assert_eq!(parted("It is", "Something else"), ("", "It is"));
    }
}
