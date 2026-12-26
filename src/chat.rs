//! The conversation in a terminal: plain lines and ordinary scrollback.
//!
//! The calling thread runs the conversation and prints it. A second thread reads the keyboard, so that a command
//! can reach a run that is waiting for its model. Ctrl+C arrives on a third one, and only that decides what it means.

mod setup;

use std::io::{self, IsTerminal, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::cancel::{Cancel, lock};
use crate::connect::{Auth, Connection, Services};
use crate::engine::{self, Control, Conversation, Event, Failure, Job, Limits};
use crate::once;
use crate::os::{self, Cursor, Typed};
use crate::screen::{self, Escaper, Line, Look, Place, Wrap};
use crate::settings::Choice;
use crate::turn::Reason;

/// Longer lines are hard to read.
const PROSE: usize = 97;
/// Two presses of Ctrl+C within this time mean that somebody wants to leave.
const TWICE: Duration = Duration::from_secs(2);
/// A paste arrives as one burst, and a person needs longer than this for the next key.
const BURST: Duration = Duration::from_millis(30);
/// Once there are several lines it is a paste, and a busy computer may need longer for the rest of it.
const PASTE: Duration = Duration::from_millis(200);
const BUSY: &str = "Thinking. Ctrl+C stops.";

const HELP: &str = "\
/persist       Keep working on the next question until it is settled
/persist off   Go back to one answer per question
/stop          Stop the current answer, like Ctrl+C
/model         Choose the model
/effort        Choose how much the model thinks
/account       See or change who pays
/logout        Sign out, or delete the saved key
/quit          Leave
A message that starts with a space is sent as it is.";

/// Holds a conversation, either with the demo or with whatever its user connects.
pub fn run(demo: Option<Connection>, services: Option<Arc<Services>>) -> i32 {
    let _modes = os::Modes::keep();
    let paper = Paper::detect();
    let mut chat = Chat {
        keyboard: Keyboard::listen(paper),
        conversation: Conversation::default(),
        connection: demo,
        used: None,
        services,
        paper,
        persist: false,
    };
    let problem = chat.resume().err();
    if chat.connection.is_none() && paper.watched == Watched::Nothing {
        // Nobody would see the questions.
        once::note(&screen::failure("not_connected", None, Place::Shell));
        return 2;
    }
    if paper.watched == Watched::Output {
        let (state, provider) = match &chat.connection {
            None => ("Not connected", None),
            Some(connection) => (&*connection.name, connection.auth.map(|_| "OpenAI")),
        };
        print(&paper.look.header(state, provider, &directory(), os::columns()));
    }
    if let Some(problem) = problem.filter(|problem| problem.code != "not_connected") {
        paper.aside("\n");
        chat.explain(&problem, Place::Menu);
    }
    // A terminal that is gone ends the conversation like any other way of leaving.
    let _ = chat.converse();
    0
}

struct Chat {
    keyboard: Keyboard,
    conversation: Conversation,
    /// Missing until somebody has chosen who pays.
    connection: Option<Connection>,
    /// What the conversation was last connected with. It stays with that payer and model.
    used: Option<(Auth, Choice)>,
    /// The demo has none and needs none.
    services: Option<Arc<Services>>,
    paper: Paper,
    /// Persist applies to the next question only.
    persist: bool,
}

/// The person wants to leave.
struct Leave;

impl Chat {
    fn converse(&mut self) -> Result<(), Leave> {
        let mut interrupted: Option<Instant> = None;
        loop {
            if self.connection.is_none() {
                self.account()?;
            }
            self.compose();
            match self.keyboard.read(Ask::Message) {
                Typed::End => return Err(Leave),
                Typed::Interrupted => {
                    // On a busy computer or a slow terminal, that can have been a while ago.
                    let pressed = os::pressed();
                    self.paper.aside("\n");
                    if interrupted.is_some_and(|earlier| pressed - earlier < TWICE) {
                        return Err(Leave);
                    }
                    self.note("Press Ctrl+C twice or type /quit to leave.");
                    interrupted = Some(pressed);
                }
                Typed::Line(line) => {
                    interrupted = None;
                    self.entered(line)?;
                }
            }
        }
    }

    /// The quiet lines above an empty prompt.
    fn compose(&self) {
        let Some(connection) = &self.connection else { return };
        self.paper.aside("\n");
        if self.paper.watched != Watched::Nothing {
            let (look, room) = (self.paper.look, self.paper.room());
            let rule = if look == Look::Plain { "-" } else { "─" };
            self.paper.aside(&(look.dim(&rule.repeat((room + 2).min(72))) + "\n"));
            let persist = if self.persist { "Persist on" } else { "Persist off" };
            let billing = connection.auth.map_or(&[][..], Auth::billing);
            for parts in [&[&connection.name, persist, "/help"], billing] {
                self.note(&look.own(&screen::flow(parts.iter().copied(), " · ", room).join("\n")));
            }
            if self.conversation.items.is_empty() {
                self.note(&format!("Try: {}", connection.suggestion));
            }
        }
    }

    fn entered(&mut self, line: String) -> Result<(), Leave> {
        match Command::of(&line) {
            None if line.trim().is_empty() => {}
            None => self.ask(line)?,
            Some(Command::Persist(true)) => {
                self.persist = true;
                let requests = Limits::standard(true).requests;
                self.note(&format!(
                    "Persist on for your next question, for up to {} minutes or {requests} requests. /persist off to cancel.",
                    persist_minutes()
                ));
            }
            Some(Command::Persist(false)) => {
                self.persist = false;
                self.note("Persist off.");
            }
            Some(Command::Stop) => self.note("Nothing is running."),
            Some(Command::Account) => self.account()?,
            Some(Command::Logout) => self.logout()?,
            Some(Command::Model) => self.model()?,
            Some(Command::Effort) => self.effort()?,
            Some(Command::Help) => self.note(HELP),
            Some(Command::Quit) => return Err(Leave),
            Some(Command::Unknown) => self.note("There is no such command. /help lists them."),
        }
        Ok(())
    }

    fn ask(&mut self, prompt: String) -> Result<(), Leave> {
        let mut waiting = vec![prompt];
        while !waiting.is_empty() {
            let Some(connection) = &mut self.connection else { return Ok(()) };
            let persist = std::mem::take(&mut self.persist);
            let control = Arc::new(Control::new(persist, Limits::standard(persist)));
            self.paper.aside("\n");
            let transcript = Arc::new(Mutex::new(Transcript::begin(self.paper, connection.auth)));
            self.keyboard.watch(control.clone(), transcript.clone());
            let job = Job { provider: &mut *connection.provider, checker: connection.checker, control: &control };
            let outcome =
                engine::run(&mut self.conversation, waiting.remove(0), job, &mut |event| lock(&transcript).show(event));
            let typed = self.keyboard.release();
            lock(&transcript).end_line();
            let is_answer = matches!(outcome.reason, Reason::Answered | Reason::Supported | Reason::Unverified);
            if let Some(ending) = screen::ending(&outcome, Place::Conversation) {
                let work = if outcome.requests > 1 { format!(" {}.", screen::work(&outcome)) } else { String::new() };
                let ending = format!("{ending}{work}");
                if is_answer { self.note(&ending) } else { self.paper.say(&ending) }
            }
            waiting.extend(typed.queued);
            if typed.leave {
                return Err(Leave);
            }
            // Only a finished answer lets queued messages go out. After anything else the person decides again. Stop can
            // also come after the last words of an answer.
            if !is_answer || control.grant().stopped {
                for message in waiting.drain(..) {
                    self.note(&format!("Not sent: {message}"));
                }
            }
            if let Some(next) = waiting.first() {
                self.note(&format!("Sending: {next}"));
            }
        }
        Ok(())
    }

    fn note(&self, text: &str) {
        self.paper.note(text);
    }

    fn explain(&self, failure: &Failure, place: Place) {
        self.paper.say(&screen::failure(&failure.code, failure.detail.as_deref(), place));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Persist(bool),
    Stop,
    Model,
    Effort,
    Account,
    Logout,
    Help,
    Quit,
    Unknown,
}

impl Command {
    /// A command is a single line that starts with a slash. Anything else is a message.
    fn of(line: &str) -> Option<Self> {
        if !line.starts_with('/') || line.contains('\n') {
            return None;
        }
        Some(match line.trim_end() {
            "/persist" | "/persist on" => Self::Persist(true),
            "/persist off" => Self::Persist(false),
            "/stop" => Self::Stop,
            "/model" => Self::Model,
            "/effort" => Self::Effort,
            "/account" => Self::Account,
            "/logout" => Self::Logout,
            "/help" => Self::Help,
            "/quit" | "/exit" => Self::Quit,
            _ => Self::Unknown,
        })
    }
}

fn persist_minutes() -> u64 {
    Limits::standard(true).time.unwrap_or_default().as_secs() / 60
}

/// Prints to the terminal. If it is gone, reading the keyboard will report that too.
fn print(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush());
}

/// What a conversation is printed on. An output that was redirected gets the answers and nothing else.
#[derive(Clone, Copy)]
struct Paper {
    look: Look,
    watched: Watched,
}

/// Where a person sees more than the answers.
#[derive(Clone, Copy, PartialEq)]
enum Watched {
    Output,
    Errors,
    Nothing,
}

impl Paper {
    fn detect() -> Self {
        if io::stdout().is_terminal() {
            return Self { look: Look::detect(), watched: Watched::Output };
        }
        let watched = if io::stderr().is_terminal() { Watched::Errors } else { Watched::Nothing };
        Self { look: Look::Plain, watched }
    }

    /// Says something quietly.
    fn note(self, text: &str) {
        self.lines(text, |line| self.look.dim(line));
    }

    fn say(self, text: &str) {
        self.lines(text, str::to_owned);
    }

    fn lines(self, text: &str, style: impl Fn(&str) -> String) {
        if self.watched == Watched::Nothing {
            return once::note(text);
        }
        let text = screen::escape(text);
        let lines = text.lines().flat_map(|line| screen::flow(line.split(' '), " ", self.room()));
        let indented = |line: String| match line.trim_end() {
            "" => "\n".into(),
            line => format!("  {}\n", style(line)),
        };
        self.aside(&lines.map(indented).collect::<String>());
    }

    /// How wide a line of text may be. The last column stays free, because some terminals wrap once it is filled.
    fn room(self) -> usize {
        os::columns().saturating_sub(3).min(PROSE)
    }

    fn prompt(self) {
        self.aside(if self.look == Look::Plain { "> " } else { "› " });
    }

    /// Prints what only matters to somebody who is watching.
    fn aside(self, text: &str) {
        match self.watched {
            Watched::Output => print(text),
            Watched::Errors => {
                let _ = io::stderr().write_all(text.as_bytes());
            }
            Watched::Nothing => {}
        }
    }
}

/// The working directory, relative to the home directory when it is inside.
fn directory() -> String {
    let current = std::env::current_dir().unwrap_or_default();
    match std::env::home_dir().and_then(|home| current.strip_prefix(home).ok().map(|rest| rest.to_owned())) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => current.display().to_string(),
    }
}

/// What the terminal shows of one run. The keyboard thread adds to it as well.
struct Transcript {
    paper: Paper,
    /// Who pays. Every further attempt says so again.
    auth: Option<Auth>,
    escaper: Escaper,
    wrap: Wrap,
    /// The last line only says that the model is busy.
    is_waiting: bool,
}

impl Transcript {
    fn begin(paper: Paper, auth: Option<Auth>) -> Self {
        let (escaper, wrap) = (Escaper::default(), Wrap::default());
        let mut transcript = Self { paper, auth, escaper, wrap, is_waiting: false };
        if paper.look == Look::Plain && paper.watched != Watched::Nothing {
            // A terminal like this may not be able to take it back.
            paper.note(BUSY);
        }
        transcript.wait();
        transcript
    }

    /// Says that the model is busy, until there is something else to say.
    fn wait(&mut self) {
        if self.paper.look != Look::Plain && self.paper.room() >= BUSY.len() {
            self.paper.aside(&format!("  {}", self.paper.look.dim(BUSY)));
            self.is_waiting = true;
        }
    }

    fn show(&mut self, event: Event<'_>) {
        match event {
            Event::Text(text) => {
                let mut safe = String::with_capacity(text.len());
                self.escaper.push(text, &mut safe);
                self.write(|wrap, cursor, out| wrap.push(&safe, cursor, out));
            }
            Event::Check { result, .. } => {
                self.end_line();
                let verdict = if result.accepted { "accepted" } else { "rejected" };
                self.paper.note(&format!("{verdict}: {}", result.summary));
                self.wait();
            }
            Event::Attempt(number) => {
                self.end_line();
                let payer = self.auth.map(|auth| format!(" · {}", auth.billing()[0])).unwrap_or_default();
                self.paper.note(&self.paper.look.own(&format!("attempt {number}{payer}")));
                self.wait();
            }
        }
    }

    /// Says something in between.
    fn interject(&mut self, text: &str) {
        let was_waiting = self.is_waiting;
        self.clear();
        if self.paper.watched == Watched::Output && self.wrap.interrupt() {
            print("\n");
        }
        self.paper.note(text);
        if was_waiting {
            self.wait();
        }
    }

    /// Shows what has waited long enough.
    fn look(&mut self) {
        self.write(Wrap::look);
    }

    fn end_line(&mut self) {
        self.write(|wrap, cursor, out| {
            if wrap.finish(cursor, out) == Line::Text {
                out.push('\n');
            }
        });
        self.clear();
    }

    fn write(&mut self, add: impl FnOnce(&mut Wrap, &mut Cursor, &mut String)) {
        // What goes into a file stays as it is, and so does what nobody can measure.
        let place = if self.paper.watched == Watched::Output { os::cursor() } else { None };
        let mut cursor = place.unwrap_or(Cursor { column: 0, columns: usize::MAX });
        if self.is_waiting {
            cursor.column = 0;
        }
        let mut out = String::new();
        add(&mut self.wrap, &mut cursor, &mut out);
        if !out.is_empty() {
            self.clear();
            print(&out);
        }
    }

    fn clear(&mut self) {
        if std::mem::take(&mut self.is_waiting) {
            self.paper.aside("\r\x1b[K");
        }
    }
}

/// What a prompt is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    /// Lines that are pasted together are one message.
    Message,
    /// One line.
    Answer,
    /// One line that nobody can see.
    Secret,
}

/// Passes on what is entered.
struct Keyboard {
    shared: Arc<Shared>,
    paper: Paper,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    listener: Listener,
    /// What the prompt has got. If nobody listens to Ctrl+C, that waits here for whoever is next.
    entered: Option<Typed>,
    /// Everything that was typed before one of these is void.
    cuts: u32,
    /// The console is collecting a line.
    is_reading: bool,
    has_ended: bool,
}

/// Who gets what is entered.
#[derive(Default)]
enum Listener {
    #[default]
    Nobody,
    Prompt {
        ask: Ask,
        is_shown: bool,
    },
    Run(Running),
    /// Something that only Ctrl+C can end.
    Work(Cancel),
}

struct Running {
    control: Arc<Control>,
    transcript: Arc<Mutex<Transcript>>,
    queued: Vec<String>,
    leave: bool,
}

impl Keyboard {
    fn listen(paper: Paper) -> Self {
        let shared = Arc::new(Shared::default());
        let on_interrupt = shared.clone();
        os::on_interrupt(Some(Box::new(move || on_interrupt.interrupt())));
        let reader = Reader::new(shared.clone(), paper);
        std::thread::spawn(move || reader.read());
        Self { shared, paper }
    }

    /// Shows a prompt and waits for what is entered there.
    fn read(&self, ask: Ask) -> Typed {
        let is_console = os::is_console();
        if !is_console {
            // The other thread is in the middle of a read already.
            self.paper.prompt();
        }
        let mut state = self.shared.lock();
        assert!(ask != Ask::Secret || !state.is_reading, "an earlier read would show this");
        state.listener = Listener::Prompt { ask, is_shown: !is_console };
        self.shared.changed.notify_all();
        loop {
            state = self.shared.wait(state, |state| state.entered.is_none() && !state.has_ended);
            if state.entered != Some(Typed::Interrupted) {
                break;
            }
            // Ctrl+C is here before the line that it ends.
            let wait = self.shared.changed.wait_timeout_while(state, Duration::from_secs(1), |state| state.is_reading);
            drop(wait);
            let is_held = os::is_held();
            state = self.shared.lock();
            if !is_held {
                break;
            }
            // Whatever the first press meant has happened, and nobody wants it twice.
            state.entered = None;
            self.shared.changed.notify_all();
        }
        state.listener = Listener::Nobody;
        state.entered.take().unwrap_or(Typed::End)
    }

    /// Does something that may take a while. Ctrl+C ends it. What is typed meanwhile cannot be meant for the next
    /// question, which nobody has seen yet.
    fn attend<T>(&self, work: impl FnOnce(&Cancel) -> T) -> T {
        let cancel = Cancel::default();
        let mut state = self.shared.lock();
        if state.entered.take().is_some() || state.has_ended {
            // Ctrl+C was faster than this.
            cancel.trip();
        }
        state.listener = Listener::Work(cancel.clone());
        drop(state);
        let result = work(&cancel);
        let mut state = self.shared.lock();
        state.listener = Listener::Nobody;
        state.cut();
        self.shared.changed.notify_all();
        result
    }

    /// From now on, what is entered acts on this run.
    fn watch(&self, control: Arc<Control>, transcript: Arc<Mutex<Transcript>>) {
        let mut state = self.shared.lock();
        let leave = state.has_ended;
        if state.entered.take().is_some() || leave {
            // Ctrl+C was faster than this.
            control.stop();
        }
        state.listener = Listener::Run(Running { control, transcript, queued: Vec::new(), leave });
        self.shared.changed.notify_all();
    }

    fn release(&self) -> Running {
        let Listener::Run(run) = std::mem::take(&mut self.shared.lock().listener) else {
            panic!("no run is being watched");
        };
        run
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        condition: impl FnMut(&mut State) -> bool,
    ) -> MutexGuard<'a, State> {
        self.changed.wait_while(state, condition).unwrap_or_else(PoisonError::into_inner)
    }

    /// Ctrl+C. It also takes back whatever was typed before.
    fn interrupt(&self) {
        let mut state = self.lock();
        match &state.listener {
            Listener::Run(run) => run.control.stop(),
            Listener::Work(cancel) => cancel.trip(),
            Listener::Prompt { .. } | Listener::Nobody => state.entered = Some(Typed::Interrupted),
        }
        state.cut();
        self.changed.notify_all();
    }
}

impl State {
    /// Makes everything void that has been typed so far.
    fn cut(&mut self) {
        self.cuts = self.cuts.wrapping_add(1);
        if self.is_reading {
            os::end_line();
        } else if os::is_console() {
            os::forget_typed();
        }
    }

    /// Whether what is entered now has somewhere to go.
    fn is_open(&self) -> bool {
        self.entered.is_none() && matches!(self.listener, Listener::Prompt { .. } | Listener::Run(_))
    }
}

/// Reads the keyboard until that ends.
struct Reader {
    shared: Arc<Shared>,
    paper: Paper,
    is_console: bool,
    /// What there is of the next message, and how many cuts there had been when it began.
    message: String,
    cuts: u32,
    /// The console would show further lines, though only one is wanted.
    is_single: bool,
}

impl Reader {
    fn new(shared: Arc<Shared>, paper: Paper) -> Self {
        Self { shared, paper, is_console: os::is_console(), message: String::new(), cuts: 0, is_single: false }
    }

    fn read(mut self) {
        loop {
            match if self.is_console { self.console_line() } else { self.piped_line() } {
                Typed::End => return,
                // Ctrl+Z is the traditional end of input here, and Ctrl+D is elsewhere.
                Typed::Line(line) if self.message.is_empty() && line.starts_with(['\u{4}', '\u{1a}']) => return,
                // Whatever that means has happened already.
                Typed::Interrupted => continue,
                // This can be a key, so it is not copied without need.
                Typed::Line(line) if self.message.is_empty() => self.message = line,
                Typed::Line(line) => self.message.push_str(&line),
            }
            if self.is_complete() {
                self.deliver();
            }
        }
    }

    /// The next line of a console. At a prompt this shows what is typed. During a run it does not, because that would
    /// get into the answer, and a line without an end stays where it is.
    fn console_line(&mut self) -> Typed {
        loop {
            let mut state = self.shared.wait(self.shared.lock(), |state| !state.is_open());
            if std::mem::replace(&mut self.cuts, state.cuts) != state.cuts {
                self.message.clear();
            }
            match &mut state.listener {
                Listener::Prompt { ask, is_shown } => {
                    let ask = *ask;
                    if !std::mem::replace(is_shown, true) {
                        self.paper.prompt();
                        self.paper.aside(&screen::escape(&self.message));
                    }
                    self.is_single = ask != Ask::Message;
                    state.is_reading = true;
                    drop(state);
                    let typed = os::read_line(ask != Ask::Secret);
                    self.shared.lock().is_reading = false;
                    self.shared.changed.notify_all();
                    return typed;
                }
                Listener::Run(run) => {
                    self.is_single = false;
                    if let Some(line) = os::take_line() {
                        return Typed::Line(line);
                    }
                    let transcript = run.transcript.clone();
                    drop(self.shared.changed.wait_timeout(state, Duration::from_millis(50)));
                    lock(&transcript).look();
                }
                Listener::Nobody | Listener::Work(_) => {}
            }
        }
    }

    /// The next line of any other terminal. Those show by themselves what is typed. Ctrl+C does not end such a read, so
    /// a line is as old as its end.
    fn piped_line(&mut self) -> Typed {
        let typed = os::read_line(true);
        if self.message.is_empty() {
            self.cuts = self.shared.lock().cuts;
        }
        typed
    }

    /// Whether the message ends here. If it does not, this begins its next line.
    fn is_complete(&mut self) -> bool {
        let is_first = !self.message.contains('\n');
        if is_first && !self.is_single && Command::of(&self.message).is_some_and(|command| command != Command::Unknown)
        {
            return true;
        }
        if !os::more_pasted(if is_first { BURST } else { PASTE }) {
            return true;
        }
        self.message.push('\n');
        if self.is_single {
            // The next line could be a key.
            while os::more_pasted(PASTE) {
                os::forget_typed();
            }
        }
        self.is_single
    }

    /// Gives the message to whoever listens next, unless it has become void.
    fn deliver(&mut self) {
        let message = std::mem::take(&mut self.message);
        let mut state = self.shared.wait(self.shared.lock(), |state| state.cuts == self.cuts && !state.is_open());
        if state.cuts != self.cuts {
            if !self.is_console {
                // What is still in the pipe was typed as early.
                os::forget_typed();
            }
            return;
        }
        match &mut state.listener {
            Listener::Prompt { is_shown, .. } => {
                if !std::mem::replace(is_shown, true) {
                    // It was typed during a run.
                    self.paper.prompt();
                    self.paper.aside(&(screen::escape(&message) + "\n"));
                }
                state.entered = Some(Typed::Line(message));
                self.shared.changed.notify_all();
            }
            Listener::Run(run) => {
                let (reply, transcript) = (during_a_run(run, message), run.transcript.clone());
                // Printing can block, and Ctrl+C must not wait for that.
                drop(state);
                if let Some(reply) = reply {
                    lock(&transcript).interject(&reply);
                }
            }
            Listener::Nobody | Listener::Work(_) => {}
        }
    }
}

impl Drop for Reader {
    /// Nobody may wait for a keyboard that is gone.
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.has_ended = true;
        match &mut state.listener {
            Listener::Run(run) => {
                run.leave = true;
                run.control.stop();
            }
            Listener::Work(cancel) => cancel.trip(),
            Listener::Prompt { .. } | Listener::Nobody => {}
        }
        self.shared.changed.notify_all();
    }
}

/// Lets a message act on the run. Returns what to say about that.
fn during_a_run(run: &mut Running, message: String) -> Option<String> {
    Some(match Command::of(&message) {
        None if message.trim().is_empty() => return None,
        None => {
            let reply = format!("Queued until this answer is finished: {message}");
            run.queued.push(message);
            reply
        }
        Some(Command::Stop) => {
            run.control.stop();
            return None;
        }
        Some(Command::Quit) => {
            run.leave = true;
            run.control.stop();
            return None;
        }
        Some(Command::Persist(true)) => {
            run.control.set_persist(true);
            let minutes = persist_minutes();
            format!("Persist on for this question. Further attempts can start within the next {minutes} minutes.")
        }
        Some(Command::Persist(false)) => {
            run.control.set_persist(false);
            "Persist off. No further attempt will start.".into()
        }
        Some(_) => "While an answer is running you can use /stop, /persist, /persist off and /quit.".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: Paper = Paper { look: Look::Plain, watched: Watched::Nothing };

    fn keyboard() -> (Keyboard, Reader) {
        let shared = Arc::new(Shared::default());
        (Keyboard { shared: shared.clone(), paper: PAPER }, Reader::new(shared, PAPER))
    }

    fn watched(keyboard: &Keyboard) -> Arc<Control> {
        let control = Arc::new(Control::new(false, Limits::standard(false)));
        keyboard.watch(control.clone(), Arc::new(Mutex::new(Transcript::begin(PAPER, None))));
        control
    }

    #[test]
    fn ctrl_c_right_after_a_question_stops_its_run() {
        let (keyboard, _reader) = keyboard();
        for is_pressed in [false, true, false] {
            if is_pressed {
                keyboard.shared.interrupt();
            }
            assert_eq!(watched(&keyboard).grant().stopped, is_pressed);
            keyboard.release();
            keyboard.attend(|cancel| assert!(!cancel.tripped()));
        }
        keyboard.shared.interrupt();
        keyboard.attend(|cancel| assert!(cancel.tripped()));
        keyboard.attend(|cancel| assert!(!cancel.tripped()));
    }

    #[test]
    fn what_comes_between_two_runs_acts_on_the_second() {
        let (keyboard, mut reader) = keyboard();
        watched(&keyboard);
        keyboard.release();
        let thread = std::thread::spawn(move || {
            for message in ["and another thing", "/stop"] {
                reader.message = message.into();
                reader.deliver();
            }
            reader
        });
        let control = watched(&keyboard);
        let _reader = thread.join().unwrap();
        assert!(control.grant().stopped);
        assert_eq!(keyboard.release().queued, ["and another thing"]);
    }

    #[test]
    fn what_was_typed_before_ctrl_c_is_void() {
        let (keyboard, mut reader) = keyboard();
        keyboard.shared.interrupt();
        // Nobody listens, but this does not wait either.
        reader.message = "too early".into();
        reader.deliver();
        reader.cuts = keyboard.shared.lock().cuts;
        // It has been delivered, but nobody has taken it.
        keyboard.shared.lock().listener = Listener::Prompt { ask: Ask::Message, is_shown: true };
        keyboard.shared.lock().entered = None;
        reader.message = "a moment too early".into();
        reader.deliver();
        assert_eq!(keyboard.shared.lock().entered, Some(Typed::Line("a moment too early".into())));
        keyboard.shared.interrupt();
        assert_eq!(keyboard.read(Ask::Message), Typed::Interrupted);
    }

    #[test]
    fn an_interrupted_line_is_over_before_anything_else_is_shown() {
        let (keyboard, _reader) = keyboard();
        let mut state = keyboard.shared.lock();
        (state.is_reading, state.entered) = (true, Some(Typed::Interrupted));
        drop(state);
        std::thread::scope(|scope| {
            let prompt = scope.spawn(|| keyboard.read(Ask::Message));
            std::thread::sleep(Duration::from_millis(50));
            let is_early = prompt.is_finished();
            keyboard.shared.lock().is_reading = false;
            keyboard.shared.changed.notify_all();
            assert_eq!((is_early, prompt.join().unwrap()), (false, Typed::Interrupted));
        });
    }

    #[test]
    fn nobody_waits_for_a_keyboard_that_is_gone() {
        let (keyboard, reader) = keyboard();
        let control = watched(&keyboard);
        drop(reader);
        assert!(control.grant().stopped && keyboard.release().leave);
        assert_eq!(keyboard.read(Ask::Message), Typed::End);
        keyboard.attend(|cancel| assert!(cancel.tripped()));
        assert!(watched(&keyboard).grant().stopped && keyboard.release().leave);
        let (keyboard, reader) = self::keyboard();
        keyboard.attend(|cancel| {
            drop(reader);
            assert!(cancel.tripped());
        });
    }

    #[test]
    fn a_command_is_one_line_with_a_slash() {
        assert_eq!(Command::of("/persist on  "), Some(Command::Persist(true)));
        assert_eq!(Command::of("/persist off"), Some(Command::Persist(false)));
        assert_eq!(Command::of("/usr/bin"), Some(Command::Unknown));
        for message in ["", " /stop", "stop", "/stop\nhere", "/stop\n"] {
            assert_eq!(Command::of(message), None, "{message:?}");
        }
    }
}
