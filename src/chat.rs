//! The conversation in a terminal: plain lines and ordinary scrollback.
//!
//! The calling thread runs the conversation and prints it. A second thread reads the keyboard, so that a command
//! can reach a run that is waiting for its model. Ctrl+C arrives on a third one, and only that decides what it means.
//! A terminal that can show more than lines gets a [place to write](crate::live) that stays, with a thread of its own.

mod folder;
mod helpers;
mod programs;
mod public;
mod saved;
mod setup;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use self::saved::HELD;
use crate::cancel::{Cancel, lock};
use crate::compute::{self, Ceiling, Compute};
use crate::connect::{Auth, Connection, Services};
use crate::engine::{Control, Conversation, Event, Failure, Limits, Mode};
use crate::files::Change;
use crate::helper::{Consent, Delegation, Team};
use crate::history;
use crate::live::{Act, Entry, Expects, GONE, Live, Move, Phase, Scene};
use crate::once;
use crate::os::{self, Cursor, Typed};
use crate::provider::Vendor;
use crate::record::{Message, Recorder};
use crate::report::Log;
use crate::screen::{self, Escaper, Line, Look, Place, Wrap};
use crate::settings::{self, Choice};
use crate::store::Store;
use crate::web::Web;
use crate::workspace::Permission;

/// Longer lines are hard to read.
const PROSE: usize = 97;
/// Two presses of Ctrl+C within this time mean that somebody wants to leave.
const TWICE: Duration = Duration::from_secs(2);
/// A paste arrives as one burst, and a person needs longer than this for the next key.
const BURST: Duration = Duration::from_millis(30);
/// Once there are several lines it is a paste, and a busy computer may need longer for the rest of it.
const PASTE: Duration = Duration::from_millis(200);
const BUSY: &str = "Thinking. Ctrl+C stops.";
const NATIVE_OFF: &str = "Native Persist is off again.";

/// What the keys do where the place to write stays.
const KEYS: &str = "\
Enter          Send, or queue while there is an answer to wait for
Ctrl+Enter     Send now: this adds to the question that is being answered
Shift+Enter    Begin a new line. So does Ctrl+J
Up             Bring back a queued message, or what you wrote before
Ctrl+C         Stop the answer, or empty the line. Twice leaves
Esc            Go back";
const LEAVE: &str = "Press Ctrl+C twice or type /quit to leave.";
const LEAVE_NOW: &str = "Press Ctrl+C again or type /quit to leave.";
/// What there is to connect with.
const CONNECT: &str = if cfg!(feature = "chatgpt") { "Connect ChatGPT or an API key" } else { "Connect an API key" };
const NOT_CONNECTED: &str = "Not connected. Type /login to choose how Lemma gets its answers.";

const HELP: &str = "\
/persist       Keep working on the next question until it is settled
/persist off   Go back to one answer per question
/persist native
               Not in this version: let OpenAI itself keep the model at it
/limits        Show what Persist may use, or change it: /limits 30m 40 $5
/stop          Stop the current answer, like Ctrl+C, or end what is paused
/pause         Let the current step finish and then wait
/resume        Go on with what is paused or was not sent. More for it: /resume 15m 10 $2
/attempt       Show the last work on a question that has no answer
/web           Choose whether the model can look things up: /web live, cached or off
/research TEXT Look into something without anything else from this conversation
/back          Go back from there
/sources       Show what was looked up, and what became of it
/workspace     Show the folder that this is about, and what the model may do there
/changes       Show which files were changed: /changes FILE shows how
/undo          Take back what the last question has changed, or one file: /undo FILE
/permissions   Choose what the model may do by itself: auto, ask or read-only
/compute       Choose how long one program may run and how much memory it may have: /compute 30m 4gb
/lean          Show what there is of Lean, or let the model use it: /lean on or off
/python        Show the last program of the model and what it printed
/artifacts     Show the files that programs have left
/evidence      Show what was checked, what somebody has objected to, and what became of it
/verify        Have somebody else look for errors in the last answer, or check a file again: /verify ID
/delegation    Choose whether the model can have a helper: off, ask or auto
/agents        Show who has helped, and what came of it
/now TEXT      Add this to the question that is being answered or paused
/queue TEXT    Ask this next. During an answer, plain messages do the same
/status        Show what is going on, who pays and what is left
/usage         Show what this conversation has used
/model         Choose the model
/effort        Choose how much the model thinks
/login         Choose how Lemma gets its answers, and who pays
/account       See or change who pays
/logout        Sign out, or delete the saved key
/quit          Leave
A message that starts with a space is sent as it is.
Conversations are saved on this computer. `lemma history` lists them.";

/// Holds a conversation, either with the demo or with whatever its user connects. It can be one that was saved under
/// `home` before.
///
/// If there is a `log`, it gets what each question has used.
pub fn run(
    demo: Option<Connection>,
    home: PathBuf,
    services: Option<Arc<Services>>,
    id: Option<&str>,
    log: Option<Log>,
    place: Option<PathBuf>,
) -> i32 {
    let modes = os::Modes::keep();
    let mut paper = Paper::detect();
    let mut chat = Chat {
        keyboard: Keyboard::new(paper),
        conversation: Conversation::default(),
        connection: demo,
        used: None,
        services,
        home,
        store: None,
        open: None,
        is_stale: false,
        withdrawn: Vec::new(),
        unclear: Vec::new(),
        is_answered: true,
        paper,
        mode: Mode::Usual,
        preset: settings::Preset::default(),
        web: Web::Off,
        here: None,
        is_turned_down: false,
        aside: None,
        compute: None,
        consent: Arc::default(),
        permission: Permission::default(),
        place: None,
        moved_from: None,
        is_apart: false,
        decided: None,
        log,
    };
    if let Some(services) = &chat.services {
        let settings = settings::load(&services.home);
        let compute = |install| Arc::new(Compute::new(install, &services.home, settings.permission()));
        chat.compute = services.compute.clone().map(compute);
        chat.compute.iter().for_each(|compute| compute.use_lean(settings.lean()));
        chat.compute.iter().for_each(|compute| compute.set_ceiling(settings.compute.unwrap_or_default()));
        // This is what counted before, and nobody has said it since a question was paused.
        chat.consent = Arc::new(Consent::new(settings.delegation()));
        (chat.web, chat.permission, chat.preset) = (settings.web(), settings.permission(), settings.persist);
    }
    let problem = match id.map(|id| chat.open(id)) {
        None => chat.resume().err(),
        Some(Ok(())) => None,
        Some(Err(failure)) => {
            once::note(&screen::failure(&failure.code, failure.detail.as_deref(), chat.vendor(), Place::Shell));
            return 1;
        }
    };
    if chat.connection.is_none() && paper.watched == Watched::Nothing {
        // Nobody would see the questions.
        once::note(&screen::failure("not_connected", None, None, Place::Shell));
        return 2;
    }
    chat.find_place(place.as_deref());
    let mut closing = Closing(None);
    if paper.watched == Watched::Output {
        paper.live = Live::start(paper.look, &modes);
        closing.0 = paper.live;
        (chat.paper, chat.keyboard) = (paper, Keyboard::new(paper));
        chat.head();
    }
    chat.keyboard.listen();
    if let Some(problem) = problem.filter(|problem| problem.code != "not_connected") {
        paper.aside("\n");
        chat.explain(&problem, Place::Menu);
    }
    if let Some(notice) = chat.compute.as_ref().and_then(|compute| compute.missing_lean()) {
        paper.aside("\n");
        chat.note(&notice);
    }
    if let Err(failure) = chat.show() {
        chat.explain(&failure, Place::Conversation);
    }
    // A terminal that is gone ends the conversation like any other way of leaving.
    let _ = chat.settle_place().and_then(|()| chat.converse());
    drop(closing);
    drop(modes);
    0
}

/// Whatever happens, the place to write is gone before the shell comes back.
struct Closing(Option<&'static Live>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.iter().for_each(|live| live.close());
        if let Some(problem) = crate::live::problem() {
            once::note(&problem);
        }
    }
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
    home: PathBuf,
    store: Option<Arc<Mutex<Store>>>,
    /// Missing until the first question is saved.
    open: Option<saved::Open>,
    /// The store may know more about the conversation than this window, because something could not be saved.
    is_stale: bool,
    /// Messages that somebody has taken back from the queue, by their names, as long as the store may not know it.
    withdrawn: Vec<String>,
    /// Messages that were waiting when nobody could tell whether they are saved.
    unclear: Vec<Message>,
    /// The last question has got its answer. What was queued behind it goes out only then.
    is_answered: bool,
    paper: Paper,
    /// How to work on the next question. Persist also applies to a paused one if that goes on instead.
    mode: Mode,
    /// What it may use then, unless it is a usual one.
    preset: settings::Preset,
    /// How far the model may look around in public, and what counts instead for the conversation that is here.
    web: Web,
    here: Option<Web>,
    /// The provider has said that it has no search for this model or account.
    is_turned_down: bool,
    /// The conversation that a question with one of its own has left behind.
    aside: Option<public::Aside>,
    /// Runs programs of the model, as far as somebody allows that. Missing in a build without it.
    compute: Option<Arc<Compute>>,
    /// How far the model may have others help it, and what somebody has decided about one of them.
    consent: Arc<Consent>,
    /// What the model may do by itself, wherever it may do anything.
    permission: Permission,
    /// Where this window is. Missing in the demo.
    place: Option<folder::Place>,
    /// Where the conversation was before, if that is somewhere else and nobody has heard of it.
    moved_from: Option<PathBuf>,
    /// The conversation that is here has nothing but what was written for it, and so no files.
    is_apart: bool,
    /// What somebody has just said about the change that waits.
    decided: Option<bool>,
    /// Missing if nobody has asked for one.
    log: Option<Log>,
}

/// What Persist may use here. Nobody promises a limit in dollars that nobody can keep to.
fn allowed(preset: &settings::Preset, connection: &Connection) -> Limits {
    let limits = preset.limits();
    if connection.allows(&limits).is_ok() { limits } else { Limits { cost: None, ..limits } }
}

/// Who answers and who pays for that.
fn who(connection: &Connection, mode: Mode) -> String {
    let billing = connection.auth.map(|auth| auth.billing()[0]);
    connection.answers(mode).into_iter().chain(billing).collect::<Vec<_>>().join(" · ")
}

/// The person wants to leave.
struct Leave;

impl Chat {
    fn converse(&mut self) -> Result<(), Leave> {
        let mut interrupted: Option<Instant> = None;
        let mut is_first = true;
        loop {
            // Where the place to write stays, somebody can look around without a connection.
            if self.connection.is_none() && (self.paper.live.is_none() || is_first) {
                self.account()?;
            }
            is_first = false;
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
                    match self.paper.live {
                        // Whoever is in the middle of something means that.
                        Some(live) if live.clear() => {
                            interrupted = None;
                            continue;
                        }
                        Some(live) => live.remark_for(LEAVE_NOW, TWICE),
                        None => self.note(LEAVE),
                    }
                    interrupted = Some(pressed);
                }
                Typed::Line(line) => {
                    interrupted = None;
                    self.entered(line.to_string())?;
                }
                Typed::Said { text, now, during } => {
                    interrupted = None;
                    self.said(text, now, during)?;
                }
                Typed::Back => {}
            }
        }
    }

    /// The first lines of the conversation. As long as they can be seen, they say how it goes on.
    fn head(&self) {
        let state = self.connection.as_ref().map_or_else(|| "Not connected".into(), Connection::title);
        let header = self.paper.look.header(&state, &self.place_line(), os::columns());
        match self.paper.live {
            Some(live) => live.set_header(&header),
            None => print(&header),
        }
    }

    /// What there is to know and to do around the place to write.
    fn scene(&mut self) -> Scene {
        let paused = self.standing_question();
        let web = self.web_state();
        let mut menu = Vec::new();
        let mut offer = |is_offered: bool, name: &'static str, about: &'static str| {
            menu.extend(is_offered.then_some(Entry { name, about, takes_text: name == "/research" }));
        };
        let connection = self.connection.as_ref();
        let has_accounts = self.services.is_some();
        let has_tools = connection.is_some_and(|connection| connection.traits.tools);
        offer(connection.is_none(), "/login", CONNECT);
        offer(connection.is_some() && paused.is_some(), "/resume", "Go on with what waits");
        offer(connection.is_some() && paused.is_some(), "/stop", "End what waits");
        offer(
            has_tools && self.mode == Mode::Usual,
            "/persist",
            "Keep working on the next question until it is settled",
        );
        offer(has_tools && self.mode != Mode::Usual, "/persist", "Keep it on for the next question");
        offer(self.mode != Mode::Usual, "/persist off", "Go back to one answer per question");
        offer(connection.is_some() && has_accounts, "/model", "Choose the model");
        offer(connection.is_some() && has_accounts, "/effort", "Choose how much the model thinks");
        offer(connection.is_some(), "/limits", "See or change what Persist may use");
        offer(connection.is_some() && has_accounts, "/web", "Choose whether the model can look things up");
        offer(connection.is_some() && has_accounts, "/research", "Look into something without the rest of this");
        offer(self.aside.is_some(), "/back", "Go back to the conversation from before");
        offer(self.open.is_some() && has_accounts, "/sources", "Show what was looked up, and what became of it");
        offer(self.has_place(), "/workspace", "See or change what the model may do in this folder");
        let has_changes = self.has_changes();
        offer(has_changes, "/changes", "Show which files were changed here");
        offer(has_changes, "/undo", "Take back what the last question has changed");
        offer(self.may_ask(), "/permissions", "Choose what the model may do by itself");
        offer(self.compute.is_some(), "/compute", "Choose how long a program may run, and its memory");
        offer(self.compute.is_some(), "/lean", "Choose whether the model can have proofs checked");
        offer(has_tools && has_accounts, "/delegation", "Choose whether the model can have a helper");
        let has_run = self.compute.as_ref().is_some_and(|compute| compute.last().is_some());
        offer(has_run, "/python", "Show the last program and what it printed");
        let has_records = self.has_records();
        offer(has_records, "/artifacts", "Show the files that programs have left");
        offer(has_records, "/evidence", "Show what was checked, and what was not");
        offer(self.has_helped(), "/agents", "Show who has helped, and what came of it");
        offer(connection.is_some(), "/status", "Show what is going on, who pays and what is left");
        offer(connection.is_some() && self.open.is_some(), "/usage", "Show what this conversation has used");
        offer(self.open.is_some(), "/attempt", "Show the last work on a question that has no answer");
        offer(connection.is_some() && has_accounts, "/login", CONNECT);
        offer(connection.is_some() && has_accounts, "/account", "See or change who pays");
        offer(connection.is_some() && has_accounts, "/logout", "Sign out, or delete the saved key");
        offer(true, "/help", "List the keys and commands");
        offer(true, "/quit", "Leave");
        let Some(connection) = connection else {
            return Scene { state: vec!["Not connected".into()], is_unconnected: true, menu, ..Scene::default() };
        };
        let mut state: Vec<String> = connection.answers(self.mode).into_iter().map(str::to_owned).collect();
        state.push(if self.mode == Mode::Usual { "Persist off".into() } else { "Persist on".into() });
        if self.mode != Mode::Usual {
            state.push(format!("up to {}", screen::either(&screen::limits(&self.limits()))));
        }
        state.extend(web.map(str::to_owned));
        state.extend(self.permission_state().map(str::to_owned));
        state.extend(self.ceiling_state());
        state.extend(self.lean_state().map(str::to_owned));
        state.extend(self.delegation_state().map(str::to_owned));
        if self.aside.is_some() {
            state.push("/back to the other conversation".into());
        }
        let billing = connection.auth.map_or(&[][..], Auth::billing).iter().map(|part| (*part).to_owned()).collect();
        let suggestion = if self.conversation.items.is_empty() { connection.suggestion } else { "" };
        let suggestion = suggestion.into();
        let is_strong = self.mode != Mode::Usual;
        Scene { state, is_strong, billing, suggestion, keys: paused, is_unconnected: false, menu }
    }

    /// The quiet lines above an empty prompt.
    fn compose(&mut self) {
        self.correct();
        if let Some(live) = self.paper.live {
            self.head();
            let scene = self.scene();
            return live.set_scene(scene);
        }
        let Some(connection) = &self.connection else { return };
        self.paper.aside("\n");
        if self.paper.watched != Watched::Nothing {
            let (look, room) = (self.paper.look, self.paper.room());
            let rule = if look == Look::Plain { "-" } else { "─" };
            self.paper.aside(&(look.dim(&rule.repeat((room + 2).min(72))) + "\n"));
            let limits = if self.mode == Mode::Usual { Vec::new() } else { screen::limits(&self.limits()) };
            let mut state = connection.answers(self.mode);
            state.extend(match self.mode {
                Mode::Usual => Some("Persist off"),
                Mode::Persist => Some("Persist on"),
                Mode::Native => None,
            });
            state.extend(limits.iter().map(String::as_str));
            state.extend(self.web_state());
            state.extend(self.permission_state());
            let ceiling = self.ceiling_state();
            state.extend(ceiling.as_deref());
            state.extend(self.lean_state());
            state.extend(self.delegation_state());
            state.extend(self.aside.as_ref().map(|_| "/back"));
            state.push("/help");
            let billing = connection.auth.map_or(&[][..], Auth::billing);
            for parts in [&state[..], billing] {
                self.note(&look.own(&screen::flow(parts.iter().copied(), " · ", room).join("\n")));
            }
            if self.conversation.items.is_empty() {
                self.note(&format!("Try: {}", connection.suggestion));
            }
        }
    }

    /// Takes a message from the place to write. Nothing gets lost there, and nothing goes to anybody that its author did
    /// not have in mind.
    fn said(&mut self, text: String, now: bool, during: bool) -> Result<(), Leave> {
        let Some(live) = self.paper.live else { return self.entered(text) };
        let command = Command::of(&text);
        let give_back = |text: String, why: &str| {
            live.give_back(text);
            live.remark(why);
        };
        if let Some(command) = command {
            if during && command.is_about_a_run() {
                // Whatever waits here now is not what somebody had in front of them.
                give_back(text, LATE);
                return Ok(());
            }
            // These have panels, and those say everything.
            let is_panel = matches!(command, Command::Account | Command::Model | Command::Effort);
            let is_panel = is_panel
                || matches!(command, Command::Limits | Command::Web | Command::Permissions | Command::Delegation)
                    && rest(&text).is_empty();
            // What it asks is shown as a question.
            let is_panel = is_panel || command == Command::Research && !rest(&text).is_empty();
            if !is_panel && command != Command::Quit {
                live.echo(&text);
            }
            return self.entered(text);
        }
        if self.connection.is_none() {
            // What was written stays there until somebody answers.
            live.give_back(text);
            return self.entered("/login".into());
        }
        let paused = self.standing_question().is_some_and(|keys| keys != HELD);
        if during && !now && !self.is_answered {
            give_back(
                text,
                if paused {
                    "The question before this is paused, so this was not sent. Ctrl+Enter adds it to that one."
                } else {
                    "The question before this has no answer, so this was not sent. Enter sends it."
                },
            );
        } else if during && now && !paused {
            give_back(text, "That answer was finished already, so this was not added. Enter asks it next.");
        } else {
            self.ask(text, now)?;
        }
        Ok(())
    }

    fn entered(&mut self, line: String) -> Result<(), Leave> {
        let command = Command::of(&line);
        let needs_nobody = [
            Command::Account,
            Command::Attempt,
            Command::Sources,
            Command::Back,
            Command::Status,
            Command::Permissions,
            Command::Workspace,
            Command::Changes,
            Command::Undo,
            Command::Compute,
            Command::Lean,
            Command::Delegation,
            Command::Agents,
            Command::Artifacts,
            Command::Evidence,
            Command::Verify,
            Command::Help,
            Command::Quit,
        ];
        if self.connection.is_none() && command.is_some_and(|command| !needs_nobody.contains(&command)) {
            self.note(NOT_CONNECTED);
            return Ok(());
        }
        match command {
            None if line.trim().is_empty() => {}
            None => self.ask(line, false)?,
            Some(Command::Resume) => self.go_on(rest(&line))?,
            Some(Command::Attempt) => self.attempt(),
            Some(Command::Usage) => self.usage(),
            Some(Command::Status) => self.status(),
            Some(Command::Limits) => self.set_limits(rest(&line)),
            Some(Command::Web) => self.set_web(rest(&line))?,
            Some(Command::Research) => self.research(rest(&line))?,
            Some(Command::Permissions) => self.set_permission(rest(&line))?,
            Some(Command::Workspace) => self.set_workspace(rest(&line))?,
            Some(Command::Changes) => self.changes(rest(&line)),
            Some(Command::Undo) => self.undo(rest(&line))?,
            Some(Command::Compute) => self.set_compute(rest(&line))?,
            Some(Command::Lean) => self.set_lean(rest(&line)),
            Some(Command::Delegation) => self.set_delegation(rest(&line))?,
            Some(Command::Agents) => self.show_agents(rest(&line)),
            Some(Command::Python) => self.show_program(),
            Some(Command::Verify) if rest(&line).is_empty() => self.review()?,
            Some(command @ (Command::Artifacts | Command::Evidence | Command::Verify)) => {
                self.show_records(command, rest(&line));
            }
            Some(Command::Sources) => self.sources(),
            Some(Command::Back) => self.back(),
            Some(Command::Queue) => match rest(&line) {
                // Nothing is running that this would have to wait for.
                text if !text.is_empty() => {
                    if !self.is_waiting() {
                        self.ask(text.to_owned(), false)?;
                    } else if let Some(live) = self.paper.live {
                        live.give_back(text.to_owned());
                    }
                }
                _ => {
                    if let Err(failure) = self.runs() {
                        self.explain(&failure, Place::Conversation);
                        return Ok(());
                    }
                    let lines: Vec<String> =
                        self.standing().into_iter().filter(|line| line.starts_with("Not sent")).collect();
                    self.note(if lines.is_empty() { "Nothing is queued.".into() } else { lines.join("\n") }.as_str());
                }
            },
            Some(Command::Pause) => self.note("Nothing is running."),
            Some(Command::Now) => match rest(&line) {
                "" => self.note("Type /now and what you want to add."),
                text => self.add(text),
            },
            // A question that waits is what somebody means, and otherwise the next one.
            Some(Command::Persist(true)) if self.connection.as_ref().is_some_and(|used| !used.traits.tools) => {
                self.explain(&Failure::new(crate::turn::Reason::Paused, "persist_unsupported"), Place::Conversation);
            }
            Some(Command::Native) => self.native(),
            Some(Command::Persist(on)) if self.persist_waiting(on, true) => {}
            Some(Command::Persist(true)) => {
                self.mode = Mode::Persist;
                self.note(&format!(
                    "Persist on for your next question, for up to {}. /persist off to cancel.{}{}",
                    screen::either(&screen::limits(&self.limits())),
                    self.why_no_dollars(),
                    self.why_no_web()
                ));
            }
            Some(Command::Persist(false)) => {
                self.mode = Mode::Usual;
                self.note("Persist off.");
            }
            Some(Command::Stop) => self.give_up(),
            Some(Command::Account) => self.account()?,
            Some(Command::Logout) => self.logout()?,
            Some(Command::Model) => self.model()?,
            Some(Command::Effort) => self.effort()?,
            Some(Command::Help) if self.paper.live.is_some() => self.note(&format!("{KEYS}\n\n{HELP}")),
            Some(Command::Help) => self.note(HELP),
            Some(Command::Quit) => return Err(Leave),
            Some(Command::Unknown) => self.note("There is no such command. /help lists them."),
        }
        Ok(())
    }

    /// Asks this. If an earlier question waits for a decision, or if this is meant for one that waits, it becomes a part
    /// of that instead, and nothing is sent yet.
    fn ask(&mut self, prompt: String, now: bool) -> Result<(), Leave> {
        if self.connection.is_none() {
            return Ok(());
        }
        match self.is_for_paused(now) {
            // What comes from a file or another program was hardly written for a question that waits here.
            Ok(true) if !os::is_console() && self.is_waiting() => return Ok(()),
            Ok(true) => {
                self.add(&prompt);
                return Ok(());
            }
            Ok(false) => {}
            Err(failure) => {
                self.unreachable(&failure);
                if let Some(live) = self.paper.live {
                    live.give_back(prompt);
                }
                return Ok(());
            }
        }
        match Message::new(prompt) {
            Ok(message) => self.send(vec![message]),
            // Without random numbers nothing could be sent anyway.
            Err(_) => {
                self.explain(&Failure::new(crate::turn::Reason::Failed, "internal"), Place::Conversation);
                Ok(())
            }
        }
    }

    /// Goes back to one answer per question. Whoever has asked for what only a provider can do hears of it.
    fn relax(&mut self) {
        if std::mem::take(&mut self.mode) == Mode::Native {
            self.note(NATIVE_OFF);
        }
    }

    /// Lets the provider keep the model at the next question, if it can and if somebody knows what that may cost.
    fn native(&mut self) {
        let Some(connection) = &self.connection else { return };
        let limits = self.preset.limits();
        if let Err(code) = connection.supports(Mode::Native, &limits) {
            self.explain(&Failure::new(crate::turn::Reason::Paused, code), Place::Conversation);
            // What was asked for before is not what is wanted now, and nothing else takes its place.
            if std::mem::take(&mut self.mode) != Mode::Usual {
                self.note("Persist is off as well.");
            }
            return;
        }
        self.mode = Mode::Native;
        self.note(&format!(
            "Native Persist on for your next question, for up to {}. OpenAI manages the effort. This is an experiment, and \
            one request can cost more than Lemma expects. /persist off to cancel.",
            screen::either(&screen::limits(&limits))
        ));
    }

    fn limits(&self) -> Limits {
        self.connection.as_ref().map_or_else(|| self.preset.limits(), |connection| allowed(&self.preset, connection))
    }

    /// What a question like this may use. Whoever lets others help it has said how much that may be, as for Persist.
    fn limits_of(&self, mode: Mode) -> Limits {
        let has_helpers = self.connection.as_ref().is_some_and(|connection| self.has_helpers(connection, mode));
        match mode {
            Mode::Usual if !has_helpers => Limits::standard(false),
            Mode::Usual | Mode::Persist => self.limits(),
            // It has every limit that there is, or it does not begin.
            Mode::Native => self.preset.limits(),
        }
    }

    /// Says so if somebody expects a limit in dollars and there can be none here.
    fn why_no_dollars(&self) -> String {
        let connection = self.connection.as_ref().filter(|_| self.services.is_some());
        let refused = connection.and_then(|connection| connection.allows(&self.preset.limits()).err());
        refused.map(|code| format!(" {}", screen::no_dollars(code))).unwrap_or_default()
    }

    fn set_limits(&mut self, words: &str) {
        if words.is_empty() && self.paper.live.is_some() {
            return self.in_panel(Self::ask_for_limits);
        }
        let is_change = !words.is_empty();
        if is_change {
            let Some(preset) = self.preset.changed(words) else {
                return self.note("Give a time, a number of requests or an amount, such as /limits 30m 40 $5.");
            };
            self.preset = preset.clone();
            let saved =
                self.services.as_ref().map(|services| settings::update(&services.home, |all| all.persist = preset));
            if let Some(Err(_)) = saved {
                self.note("This could not be saved, so it counts for this window only.");
            }
        }
        let who = if self.consent.is_on() { "Persist, and a question with helpers," } else { "Persist" };
        let text = format!("{who} may use up to {} for one question.", screen::either(&screen::limits(&self.limits())));
        let help = "Change this with, for example, /limits 30m 40 $5. $off drops the limit in dollars, and default \
            brings everything back.";
        self.note(&format!("{text}{}", self.why_no_dollars()));
        if !is_change {
            self.note(help);
        }
    }

    fn status(&mut self) {
        let Some(connection) = &self.connection else { return self.note("Not connected. Type /login.") };
        let limits = screen::either(&screen::limits(&self.limits()));
        let persist = match self.mode {
            Mode::Usual => format!("Persist off. /persist gives your next question up to {limits}."),
            Mode::Persist => format!("Persist on for your next question, for up to {limits}."),
            Mode::Native => format!("Native Persist on for your next question, for up to {limits}."),
        };
        let mut lines = vec![self.paper.look.own(&who(connection, self.mode)), persist + &self.why_no_dollars()];
        lines.extend(self.services.is_some().then(|| self.web_status()));
        lines.extend(self.workspace_status());
        lines.extend(self.permission_status());
        lines.extend(self.ceiling_status());
        lines.extend(self.delegation_status());
        lines.extend(self.standing());
        if self.paper.look == Look::Plain && std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            lines.push("There are no colors here, because NO_COLOR is set.".into());
        }
        self.note(&lines.join("\n"));
    }

    fn note(&self, text: &str) {
        self.paper.note(text);
    }

    fn explain(&self, failure: &Failure, place: Place) {
        self.explain_for(self.vendor(), failure, place);
    }

    fn explain_for(&self, vendor: Option<Vendor>, failure: &Failure, place: Place) {
        let text = screen::failure(&failure.code, failure.detail.as_deref(), vendor, place);
        // A question that somebody has paused is no problem.
        self.paper.say(&if failure.code == "held" { text } else { self.paper.marked(text) });
    }

    /// Whose models this conversation uses, or would use if that worked.
    fn vendor(&self) -> Option<Vendor> {
        self.used.as_ref().map(|(auth, _)| auth.vendor())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Persist(bool),
    Native,
    Stop,
    Pause,
    /// What follows it is how much more the question may use.
    Resume,
    Attempt,
    /// What follows it is what the person wants to add.
    Now,
    Queue,
    Limits,
    /// What follows it is how far the model may look around.
    Web,
    /// What follows it is a question for a conversation of its own.
    Research,
    /// What follows it is what the model may do by itself.
    Permissions,
    /// What follows it is what the model may do in the folder.
    Workspace,
    /// What has changed there. What follows it is one file.
    Changes,
    /// The same.
    Undo,
    /// What follows it is the most that one program can have.
    Compute,
    /// What follows it is whether the model can use Lean.
    Lean,
    /// What follows it is how far the model may have others help it.
    Delegation,
    /// Who has helped. What follows it is one of them.
    Agents,
    /// The last program of the model.
    Python,
    /// What programs have left. What follows it is one of these.
    Artifacts,
    /// What was checked.
    Evidence,
    /// What follows it is what shall be checked again. Otherwise somebody looks for errors in the last answer.
    Verify,
    Sources,
    Back,
    Status,
    Usage,
    Model,
    Effort,
    Account,
    Logout,
    Help,
    Quit,
    Unknown,
}

/// What follows the command in a line.
fn rest(line: &str) -> &str {
    line.split_once(char::is_whitespace).map_or("", |(_, rest)| rest.trim())
}

/// What somebody has written in a message, without the command that says where it goes. Other commands have nothing of
/// that kind.
pub(crate) fn words(text: &str) -> &str {
    match Command::of(text) {
        None | Some(Command::Unknown) => text,
        Some(Command::Now | Command::Queue | Command::Research) => rest(text),
        Some(_) => "",
    }
}

/// Whether this is a whole command that there is.
pub(crate) fn is_command(text: &str) -> bool {
    Command::of(text).is_some_and(|command| command != Command::Unknown)
}

impl Command {
    /// Whether it changes something about the question that there is. Then it is only about the one that somebody had
    /// in front of them.
    fn is_about_a_run(self) -> bool {
        matches!(self, Self::Persist(_) | Self::Native | Self::Stop | Self::Pause | Self::Resume | Self::Now)
    }

    /// A command is a single line that starts with a slash. Anything else is a message. Only what is to be looked into on
    /// its own can have more lines, because it must not end up with everything else.
    fn of(line: &str) -> Option<Self> {
        let first = line.split(char::is_whitespace).next().unwrap_or_default();
        if !line.starts_with('/') || line.contains('\n') && first != "/research" {
            return None;
        }
        Some(match line.trim_end() {
            "/persist" | "/persist on" => Self::Persist(true),
            "/persist off" => Self::Persist(false),
            "/persist native" => Self::Native,
            "/stop" => Self::Stop,
            "/pause" => Self::Pause,
            "/attempt" => Self::Attempt,
            "/usage" => Self::Usage,
            "/status" => Self::Status,
            "/sources" => Self::Sources,
            "/python" => Self::Python,
            "/evidence" => Self::Evidence,
            "/back" => Self::Back,
            "/model" => Self::Model,
            "/effort" => Self::Effort,
            "/account" | "/login" => Self::Account,
            "/logout" => Self::Logout,
            "/help" => Self::Help,
            "/quit" | "/exit" => Self::Quit,
            _ => match first {
                "/now" => Self::Now,
                "/queue" => Self::Queue,
                "/limits" => Self::Limits,
                "/resume" => Self::Resume,
                "/web" => Self::Web,
                "/research" => Self::Research,
                "/permissions" => Self::Permissions,
                "/workspace" => Self::Workspace,
                "/changes" => Self::Changes,
                "/undo" => Self::Undo,
                "/compute" => Self::Compute,
                "/lean" => Self::Lean,
                "/delegation" => Self::Delegation,
                "/agents" => Self::Agents,
                "/artifacts" => Self::Artifacts,
                "/verify" => Self::Verify,
                _ => Self::Unknown,
            },
        })
    }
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
    /// Where the place to write stays at the bottom. Then nobody else may print anything.
    live: Option<&'static Live>,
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
            return Self { look: Look::detect(), watched: Watched::Output, live: None };
        }
        let watched = if io::stderr().is_terminal() { Watched::Errors } else { Watched::Nothing };
        Self { look: Look::Plain, watched, live: None }
    }

    /// Says something quietly.
    fn note(self, text: &str) {
        self.lines(text, |line| self.look.dim(line));
    }

    fn say(self, text: &str) {
        self.lines(text, str::to_owned);
    }

    /// Makes a problem stand out among everything else that is said in the conversation.
    fn marked(self, text: String) -> String {
        if self.live.is_some_and(|live| !live.has_panel()) { format!("! {text}") } else { text }
    }

    fn lines(self, text: &str, style: impl Fn(&str) -> String) {
        if self.watched == Watched::Nothing {
            return once::note(text);
        }
        let text = screen::escape(text);
        if let Some(live) = self.live {
            // It breaks lines by itself, and again when the window changes.
            let lines = text.lines().map(|line| match (line, live.has_panel()) {
                ("", _) => "\n".into(),
                // There one key does what the other does elsewhere.
                (line, true) => format!("{}\n", line.replace("Ctrl+C", "Esc")),
                (line, false) => format!("  {}\n", style(line)),
            });
            return live.say(&lines.collect::<String>());
        }
        let lines = text.lines().flat_map(|line| screen::flow(line.split(' '), " ", self.room()));
        let indented = |line: String| match line.trim_end() {
            "" => "\n".into(),
            line => format!("  {}\n", style(line)),
        };
        self.aside(&lines.map(indented).collect::<String>());
    }

    /// Shows a program or what it has printed, so that nobody takes a line of it for one of ours.
    fn code(self, text: &str) {
        self.program(text, "");
    }

    /// The same in the colors of its language, if the terminal has any.
    fn program(self, text: &str, language: &str) {
        if let Some(live) = self.live.filter(|live| live.has_ground()) {
            return live.program(text, language);
        }
        let lines = screen::visible(text).lines().map(|line| format!("│ {line}\n")).collect::<String>();
        if self.live.is_some() || self.watched == Watched::Nothing {
            return self.say(&lines);
        }
        self.aside(&screen::escape(&lines));
    }

    /// Shows what is different in a file.
    fn change(self, change: &Change) {
        match self.live.filter(|live| !live.has_panel()) {
            Some(live) => live.change(change),
            None => self.code(&change.to_string()),
        }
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
        if let Some(live) = self.live {
            // The only thing that it does not know by itself is where a paragraph ends.
            return live.gap();
        }
        match self.watched {
            Watched::Output => print(text),
            Watched::Errors => {
                let _ = io::stderr().write_all(text.as_bytes());
            }
            Watched::Nothing => {}
        }
    }
}

/// What the terminal shows of one run. The keyboard thread adds to it as well.
struct Transcript {
    paper: Paper,
    /// Who pays. Every further attempt says so again.
    auth: Option<Auth>,
    /// What is left of what it may use. A conversation from the store has none.
    control: Option<Arc<Control>>,
    escaper: Escaper,
    wrap: Wrap,
    /// The last line only says that the model is busy.
    is_waiting: bool,
}

impl Transcript {
    fn new(paper: Paper, auth: Option<Auth>, control: Option<Arc<Control>>) -> Self {
        Self { paper, auth, control, escaper: Escaper::default(), wrap: Wrap::default(), is_waiting: false }
    }

    fn begin(paper: Paper, auth: Option<Auth>, control: Option<Arc<Control>>) -> Self {
        let mut transcript = Self::new(paper, auth, control);
        if paper.look == Look::Plain && paper.watched != Watched::Nothing && paper.live.is_none() {
            // A terminal like this may not be able to take it back.
            paper.note(BUSY);
        }
        transcript.wait();
        transcript
    }

    /// Says that the model is busy, until there is something else to say.
    fn wait(&mut self) {
        if let Some(live) = self.paper.live {
            return live.set_phase(Phase::Thinking);
        }
        if self.paper.look != Look::Plain && self.paper.room() >= BUSY.len() {
            self.paper.aside(&format!("  {}", self.paper.look.dim(BUSY)));
            self.is_waiting = true;
        }
    }

    /// What an event was about that says that a file was changed. In a conversation in lines the line about it has to do.
    fn change(&mut self, change: &Change) {
        if let Some(live) = self.paper.live.filter(|_| !change.lines.is_empty()) {
            live.gap();
            live.change(change);
            live.gap();
        }
    }

    fn show(&mut self, event: Event<'_>) {
        match event {
            Event::Text(text) => {
                let mut safe = String::with_capacity(text.len());
                self.escaper.push(text, &mut safe);
                if let Some(live) = self.paper.live {
                    live.answer(&safe);
                    return live.set_phase(Phase::Answering);
                }
                self.write(|wrap, cursor, out| wrap.push(&safe, cursor, out));
            }
            Event::Check { result, .. } => {
                self.end_line();
                self.paper.note(&history::checked(result.accepted, &result.summary));
                self.wait();
            }
            Event::Amended(_) => {
                self.end_line();
                self.paper.note("Your addition is on its way.");
                self.wait();
            }
            Event::Left(_) => {
                self.end_line();
                // Whether it stays depends on whether it could be saved, and that is said once for all of them.
                if self.paper.live.is_none() {
                    self.paper
                        .note("Your addition was not sent. It stays in this conversation for whatever you ask next.");
                }
            }
            Event::Addressed { how, .. } => {
                self.end_line();
                self.paper.note(&history::addressed(how));
                self.wait();
            }
            Event::Rolled(_) => {
                self.end_line();
                self.paper.note(screen::ROLLED);
                self.wait();
            }
            Event::Hosted(event) => {
                if let Some(line) = compute::line(event) {
                    self.end_line();
                    let (look, is_fine) = (self.paper.look, compute::is_fine(event));
                    match self.paper.live {
                        Some(_) => self.paper.lines(&line, |line| look.activity(line, is_fine)),
                        None => self.paper.note(&line),
                    }
                    self.wait();
                }
            }
            Event::Withheld => {
                self.end_line();
                self.paper.note(screen::WITHHELD);
                self.wait();
            }
            Event::Web(act) => match act.words() {
                Some(words) => {
                    self.end_line();
                    self.paper.note(&words);
                    self.wait();
                }
                None => {
                    if let Some(live) = self.paper.live {
                        live.set_phase(Phase::Searching);
                    }
                }
            },
            Event::Settled(_, asked) if asked.checks > 0 => {
                if let Some(live) = self.paper.live {
                    live.set_phase(Phase::Checking);
                }
            }
            Event::Settled(..) => {
                if let Some(live) = self.paper.live {
                    live.set_phase(Phase::Thinking);
                }
            }
            Event::Drafted(_) => {}
            Event::Attempt(number) => {
                self.end_line();
                let mut parts = vec![format!("attempt {number}")];
                if self.paper.live.is_some() {
                    // What is above this looks like an answer, and it is none.
                    parts.insert(0, "Not settled yet".into());
                }
                parts.extend(self.control.iter().flat_map(|control| allowance(control)));
                parts.extend(self.auth.map(|auth| auth.billing()[0].to_owned()));
                let lines = screen::flow(parts.iter().map(String::as_str), " · ", self.paper.room());
                self.paper.note(&self.paper.look.own(&lines.join("\n")));
                self.wait();
            }
        }
    }

    /// Says something in between.
    fn interject(&mut self, text: &str) {
        if let Some(live) = self.paper.live {
            let text = screen::escape(text);
            let lines = text.lines().map(|line| format!("  {}\n", self.paper.look.dim(line)));
            return live.interject(&lines.collect::<String>());
        }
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
        if let Some(live) = self.paper.live {
            return live.end_line();
        }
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
    /// One line that no menu can offer.
    Text,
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
    /// It reads the keyboard then, and there is no console to clear.
    live: Option<&'static Live>,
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
    /// Something else reads the keyboard all the time.
    is_live: bool,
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
    Run(Box<Running>),
    /// Something that only Ctrl+C can end.
    Work(Cancel),
}

/// What a run has used of what it may use.
fn allowance(control: &Control) -> Vec<String> {
    let (grant, (_, spent)) = (control.grant(), control.progress());
    screen::allowance(&grant, control.now(), control.requests(), spent)
}

struct Running {
    control: Arc<Control>,
    transcript: Arc<Mutex<Transcript>>,
    recorder: Option<Arc<Recorder>>,
    /// The model can call tools, and Persist needs that.
    can_persist: bool,
    is_native: bool,
    /// Where the settings are, if there are any.
    home: Option<PathBuf>,
    compute: Option<Arc<Compute>>,
    /// The folder in which the model works, if it does.
    desk: Option<Arc<crate::files::Desk>>,
    /// What it may do by itself from now on.
    permission: Permission,
    /// Whoever helps, if anybody can.
    team: Option<Arc<Team>>,
    consent: Arc<Consent>,
    /// What Persist may use if somebody turns it on now.
    limits: Limits,
    /// Who answers and who pays.
    who: String,
    queued: Vec<Message>,
    /// These were in the queue before, by their names.
    withdrawn: Vec<String>,
    /// These as well, and now they are a part of the question.
    promoted: Vec<Message>,
    leave: bool,
    /// Whether the next request can look anything up, as far as anybody knows here.
    has_web: bool,
    /// Somebody has turned that off since, for everything that follows.
    is_web_off: bool,
    /// Tells the questions of this window apart, where the place to write stays. Nobody needs that elsewhere.
    number: u64,
}

impl Running {
    fn stop(&self) {
        match &self.recorder {
            Some(recorder) => recorder.stop(&self.control),
            None => self.control.stop(),
        }
    }

    /// Whether its next request can still look something up.
    fn searches(&self) -> bool {
        let grant = self.control.grant();
        self.has_web && grant.web.is_on() && grant.cost.is_none()
    }

    fn set_persist(&self, on: bool) {
        match &self.recorder {
            Some(recorder) => recorder.set_persist(&self.control, on, &self.limits),
            None => self.control.set_persist(on, &self.limits),
        }
    }
}

impl Keyboard {
    fn new(paper: Paper) -> Self {
        let state = Mutex::new(State { is_live: paper.live.is_some(), ..State::default() });
        Self { shared: Arc::new(Shared { state, live: paper.live, changed: Condvar::new() }), paper }
    }

    fn listen(&self) {
        let on_interrupt = self.shared.clone();
        os::on_interrupt(Some(Box::new(move || on_interrupt.interrupt())));
        let reader = Reader::new(self.shared.clone(), self.paper);
        let Some(live) = self.paper.live else {
            std::thread::spawn(move || reader.read());
            return;
        };
        let (sender, receiver) = channel();
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            // Whatever happens, nobody goes on waiting for it.
            let end = End(shared);
            live.run(&mut |act| end.0.take(act, &sender));
        });
        // What a message leads to can take a while, and typing must not wait for that.
        std::thread::spawn(move || reader.pass_on(&receiver));
    }

    /// Makes room for a panel. A message that has not got anywhere yet goes back to where it was written, because who it
    /// goes to may change now.
    fn call_back(&self) {
        self.shared.lock().cut();
        self.shared.changed.notify_all();
    }

    /// Shows a prompt and waits for what is entered there.
    fn read(&self, ask: Ask) -> Typed {
        let is_console = os::is_console();
        if !is_console && self.paper.live.is_none() {
            // The other thread is in the middle of a read already.
            self.paper.prompt();
        }
        let mut state = self.shared.lock();
        assert!(ask != Ask::Secret || !state.is_reading, "an earlier read would show this");
        state.listener = Listener::Prompt { ask, is_shown: !is_console };
        self.shared.changed.notify_all();
        if let Some(live) = self.paper.live {
            // Only now is there somebody to take the answer.
            live.expect(match ask {
                Ask::Message => Expects::Nothing,
                Ask::Answer => Expects::Choice,
                Ask::Text => Expects::Text,
                Ask::Secret => Expects::Secret,
            });
        }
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
    fn watch(&self, mut run: Running) {
        let mut state = self.shared.lock();
        run.leave = state.has_ended;
        if state.entered.take().is_some() || run.leave {
            // Ctrl+C was faster than this.
            run.stop();
        }
        state.listener = Listener::Run(Box::new(run));
        self.shared.changed.notify_all();
    }

    fn release(&self) -> Running {
        let Listener::Run(run) = std::mem::take(&mut self.shared.lock().listener) else {
            panic!("no run is being watched");
        };
        *run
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
            Listener::Run(run) => run.stop(),
            Listener::Work(cancel) => cancel.trip(),
            Listener::Prompt { .. } | Listener::Nobody => {
                let earlier = state.entered.replace(Typed::Interrupted);
                if let (Some(live), Some(Typed::Said { text, .. })) = (self.live, earlier) {
                    // Nobody has seen it yet, so it goes back to where it was written.
                    live.give_back(text);
                }
            }
        }
        state.cut();
        self.changed.notify_all();
        drop(state);
        if let Some(live) = self.live {
            live.refresh();
        }
    }

    /// Takes what somebody has done where the place to write stays.
    fn take(&self, act: Act, sender: &Sender<(Act, u32)>) {
        match act {
            Act::Interrupt => self.interrupt(),
            Act::Answer(typed) => {
                let mut state = self.lock();
                if state.entered.is_none()
                    && matches!(state.listener, Listener::Prompt { ask, .. } if ask != Ask::Message)
                {
                    state.entered = Some(typed);
                    self.changed.notify_all();
                }
            }
            act => {
                let cuts = self.lock().cuts;
                // If nobody takes it, the conversation is over.
                let _ = sender.send((act, cuts));
            }
        }
    }

    /// Nobody may wait for a keyboard that is gone.
    fn end(&self) {
        let mut state = self.lock();
        state.has_ended = true;
        match &mut state.listener {
            Listener::Run(run) => {
                run.leave = true;
                run.stop();
            }
            Listener::Work(cancel) => cancel.trip(),
            Listener::Prompt { .. } | Listener::Nobody => {}
        }
        self.changed.notify_all();
    }
}

/// Says so when the keyboard is gone.
struct End(Arc<Shared>);

impl Drop for End {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl State {
    /// Makes everything void that has been typed so far.
    fn cut(&mut self) {
        self.cuts = self.cuts.wrapping_add(1);
        if self.is_live {
            // Nothing waits in the console then.
        } else if self.is_reading {
            os::end_line();
        } else if os::is_console() {
            os::forget_typed();
        }
    }

    /// Whether a message has somewhere to go. A panel wants an answer and not that.
    fn takes_messages(&self) -> bool {
        self.is_open() && !matches!(self.listener, Listener::Prompt { ask, .. } if ask != Ask::Message)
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
                Typed::End | Typed::Back | Typed::Said { .. } => return,
                // Ctrl+Z is the traditional end of input here, and Ctrl+D is elsewhere.
                Typed::Line(line) if self.message.is_empty() && line.starts_with(['\u{4}', '\u{1a}']) => return,
                // Whatever that means has happened already.
                Typed::Interrupted => continue,
                // This can be a key, so it is not copied without need.
                Typed::Line(mut line) if self.message.is_empty() => self.message = std::mem::take(&mut line),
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
                        return Typed::Line(line.into());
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
                state.entered = Some(Typed::Line(message.into()));
                self.shared.changed.notify_all();
            }
            Listener::Run(_) => self.on_run(state, |run| during_a_run(run, message, false)),
            Listener::Nobody | Listener::Work(_) => {}
        }
    }

    /// Passes on what somebody does where the place to write stays, one thing after the other. Whatever cannot get to
    /// where it was meant for goes back there.
    fn pass_on(self, receiver: &Receiver<(Act, u32)>) {
        let live = self.paper.live.expect("it has sent this");
        while let Ok((act, cuts)) = receiver.recv() {
            let is_waiting = |state: &mut State| state.cuts == cuts && !state.has_ended && !state.takes_messages();
            let mut state = self.shared.wait(self.shared.lock(), is_waiting);
            let is_void = state.cuts != cuts || state.has_ended;
            let is_running = matches!(state.listener, Listener::Run(_));
            match act {
                Act::Say { text, .. } if is_void => live.give_back(text),
                Act::Say { text, now, during } if is_running => {
                    self.on_run(state, |run| {
                        // The question that this was meant for can have ended a moment ago.
                        let is_other = during.is_some_and(|number| number != run.number);
                        let command = Command::of(&text);
                        let is_about_it = now && command.is_none() || command.is_some_and(Command::is_about_a_run);
                        if is_other && is_about_it { Some(Reply::late(text)) } else { during_a_run(run, text, now) }
                    });
                }
                Act::Say { text, now, during } => {
                    state.entered = Some(Typed::Said { text, now, during: during.is_some() });
                    self.shared.changed.notify_all();
                }
                Act::Queued(name, how, during) if is_running && !is_void => self.on_run(state, |run| {
                    // An addition is only for the question that somebody had in front of them.
                    let is_late = how == Move::Promote && during.is_some_and(|number| number != run.number);
                    if is_late {
                        let text = "The question before is finished already, so this stays in the queue.".into();
                        return Some(Reply { text, about: About::Remark });
                    }
                    moved(run, &name, how)
                }),
                Act::Queued(..) => live.remark(GONE),
                Act::Answer(_) | Act::Interrupt => {}
            }
        }
    }

    /// Has something act on the run, and says what has come of it.
    fn on_run(&self, mut state: MutexGuard<'_, State>, act: impl FnOnce(&mut Running) -> Option<Reply>) {
        let Listener::Run(run) = &mut state.listener else { return };
        let (reply, transcript) = (act(run), run.transcript.clone());
        let (recorder, control) = (run.recorder.clone(), run.control.clone());
        if let Some(live) = self.paper.live {
            live.set_queue(run.queued.clone());
        }
        // The disk and the terminal can block, and Ctrl+C must not wait for that.
        drop(state);
        let Some(Reply { mut text, about }) = reply else { return };
        let live = self.paper.live;
        let is_kept = match &about {
            About::Web(Some(home)) => settings::update(home, |all| all.web = Some(Web::Off.word().into())).is_ok(),
            About::Permission(Some(home), permission) => {
                let word = settings::permission_word(*permission).to_owned();
                settings::update(home, |all| all.permission = Some(word)).is_ok()
            }
            About::Ceiling(Some(home), ceiling) => settings::update(home, |all| all.compute = Some(*ceiling)).is_ok(),
            About::Delegation(Some(home), delegation) => {
                settings::update(home, |all| all.delegation = Some(delegation.word().into())).is_ok()
            }
            _ => true,
        };
        if !is_kept {
            text += " This could not be saved, so it counts for this window only.";
        }
        // Nobody is told that something is so before it is.
        let sealed = match (&about, &recorder) {
            // Persist can come with a limit that takes the web away.
            (About::Web(_) | About::Persist, Some(recorder)) if !control.grant().web.is_on() => recorder.seal(),
            _ => Ok(()),
        };
        let saved = recorder.as_ref().map_or(Ok(()), |recorder| recorder.confirm(&control)).and(sealed);
        // Once the run is over, nobody tries to save anything of it again.
        let is_over = || {
            let state = self.shared.lock();
            !matches!(&state.listener, Listener::Run(run) if Arc::ptr_eq(&run.control, &control))
        };
        let is_superseded = saved == Err("superseded") || saved.is_err() && is_over();
        // Otherwise whoever has ended the run has seen to it.
        let retract = |words: &str| recorder.as_ref().is_some_and(|recorder| recorder.retract(words));
        if saved.is_err() && !is_superseded && live.is_some() && control.grant().stopped {
            // Nobody tries again, and the end says what has become of it.
            return;
        }
        match (about, live) {
            // The run is over. If it can go on, whoever began it sees to this and says so.
            (About::Persist, _) if is_superseded => return,
            // The question waits, and this is not a part of it.
            (About::Addition(words), live) if is_superseded => {
                text =
                    "This could not be saved, so the question waits without it. Say it again with /now and then type \
                    /resume."
                        .into();
                let is_left = retract(&words);
                if let Some(live) = live {
                    // Otherwise it is there again already, and so is the reason.
                    if is_left {
                        live.give_back(words);
                        live.remark(if saved == Err("superseded") {
                            "The question waits without this. Ctrl+Enter adds it, and /resume goes on."
                        } else {
                            "This could not be saved with the question, so it is here again."
                        });
                    }
                    return;
                }
            }
            (About::Promotion(words), Some(live)) if is_superseded => {
                // Both would have happened together, so it is still in the queue. If the run is over, that says so.
                if retract(&words) {
                    live.remark("This could not be added to the question, so it still waits in the queue.");
                }
                return;
            }
            (About::Late(words), Some(live)) => {
                let is_command = Command::of(&words).is_some();
                live.give_back(words);
                return live.remark(if is_command {
                    LATE
                } else {
                    "That answer was finished already, so this was not added. Enter asks it next."
                });
            }
            (About::Remark, Some(live)) => return live.remark(&text),
            (About::Unsent(words), Some(live)) => {
                live.give_back(words);
                return live.remark(&text);
            }
            (About::Edit(words), Some(live)) => return live.edit(words),
            (About::Addition(words) | About::Promotion(words), Some(live)) => live.added(&words),
            _ => {}
        }
        match saved {
            // It counts, and whoever says it again says it twice.
            Err("history_busy") => {
                text =
                    "This counts, but it is not saved yet, because another program is using the saved conversations. \
                    Lemma keeps trying."
                        .into();
            }
            Err(code) if !is_superseded => {
                text = self.paper.marked(screen::failure(code, None, None, Place::Conversation));
            }
            _ => {}
        }
        if !text.is_empty() {
            lock(&transcript).interject(&text);
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.end();
    }
}

/// What to say about a command whose question is over.
const LATE: &str = "That came too late for the question that it was about, so nothing has happened.";

/// What to say about something once it is saved. There can be nothing to say.
struct Reply {
    text: String,
    about: About,
}

enum About {
    Other,
    /// This is only of interest for a moment.
    Remark,
    Persist,
    /// The web is off from now on, and these settings should say so.
    Web(Option<PathBuf>),
    /// The model may do this by itself from now on, and these settings should say so.
    Permission(Option<PathBuf>, Permission),
    /// A program can have this much at most from now on, and these settings should say so.
    Ceiling(Option<PathBuf>, Ceiling),
    /// The model may have others help it like this from now on, and these settings should say so.
    Delegation(Option<PathBuf>, Delegation),
    /// This has to wait for the end of the question.
    Unsent(String),
    /// These words were added to the question.
    Addition(String),
    /// These were in the queue before.
    Promotion(String),
    /// These came too late for that.
    Late(String),
    /// These are to be written again.
    Edit(String),
}

impl Reply {
    fn late(words: String) -> Self {
        Self { text: "This answer is finished already. Ask again instead.".into(), about: About::Late(words) }
    }
}

/// Lets a message act on the run. Returns what to say about that.
fn during_a_run(run: &mut Running, message: String, now: bool) -> Option<Reply> {
    let command = Command::of(&message);
    let words = match command {
        None if now => Some(message.trim_end()),
        Some(Command::Now) => Some(rest(&message)),
        _ => None,
    };
    if let (Some(words), Some(recorder)) = (words.filter(|words| !words.trim().is_empty()), &run.recorder) {
        return Some(if recorder.amend(&run.control, words, None) {
            run.compute.iter().for_each(|compute| _ = compute.make_way());
            let text = "Added to this question. The next request contains it.".into();
            Reply { text, about: About::Addition(words.to_owned()) }
        } else {
            Reply::late(words.to_owned())
        });
    }
    let permission = programs::named(rest(&message)).filter(|_| run.compute.is_some() || run.desk.is_some());
    let delegation = Delegation::named(rest(&message));
    let ceiling = match (command, &run.compute, rest(&message)) {
        (Some(Command::Compute), Some(compute), words) if !words.is_empty() => programs::ceiling(compute, words),
        _ => None,
    };
    let about = match (command, permission) {
        (Some(Command::Compute), _) if ceiling.is_some() => {
            About::Ceiling(run.home.clone(), ceiling.unwrap_or_default())
        }
        (Some(Command::Permissions), Some(permission)) => About::Permission(run.home.clone(), permission),
        (Some(Command::Delegation), _) if delegation.is_some() => {
            About::Delegation(run.home.clone(), delegation.unwrap_or_default())
        }
        (command, _) => match command {
            Some(Command::Persist(_)) => About::Persist,
            Some(Command::Web) if rest(&message) == Web::Off.word() => About::Web(run.home.clone()),
            Some(Command::Research) => About::Unsent(message.clone()),
            _ => About::Other,
        },
    };
    let text = match command {
        None if message.trim().is_empty() => return None,
        None => queue(run, message),
        Some(Command::Queue) if rest(&message).is_empty() => {
            let lines: Vec<String> =
                run.queued.iter().map(|message| format!("Queued: {}", screen::start(&message.text))).collect();
            if lines.is_empty() { "Nothing is queued. Whatever you type now is.".into() } else { lines.join("\n") }
        }
        Some(Command::Queue) => queue(run, rest(&message).to_owned()),
        Some(Command::Status | Command::Usage) => {
            let (attempt, _) = run.control.progress();
            let mut parts = vec![format!("Working, attempt {attempt}")];
            parts.extend(allowance(&run.control));
            let persist = match run.control.grant().persist {
                _ if run.is_native => "Native Persist on",
                true => "Persist on",
                false => "Persist off",
            };
            let queued = match run.queued.len() {
                0 => String::new(),
                number => format!(", {number} queued"),
            };
            let web = if run.searches() { format!(", web {}", run.control.grant().web.word()) } else { String::new() };
            format!("{}.\n{persist}{web}{queued}. {}.", parts.join(", "), run.who.replace(" · ", ", "))
        }
        Some(Command::Limits) if rest(&message).is_empty() => {
            format!(
                "Left for this question: {}. Persist may use up to {} for one question.",
                allowance(&run.control).join(", "),
                screen::either(&screen::limits(&run.limits))
            )
        }
        Some(Command::Limits) => {
            "What is running keeps its limits. Change them for the next question once this one is finished.".into()
        }
        Some(Command::Web) if rest(&message) == Web::Off.word() => {
            // Whatever has begun already is with the provider. No further request offers it.
            let was_on = run.searches();
            run.control.set_web(Web::Off);
            run.is_web_off = true;
            let late = if was_on { " The request on its way can still have searched." } else { "" };
            format!("Web off.{late}")
        }
        Some(Command::Web) => {
            "/web off counts at once. Anything else about the web can be changed once this answer is finished.".into()
        }
        Some(Command::Research) => {
            "This was not sent, because it needs a conversation of its own. Send it once this answer is finished."
                .into()
        }
        // Nobody waits for the disk or for the model with this.
        Some(Command::Permissions) => match permission {
            Some(permission) => {
                run.permission = permission;
                run.desk.iter().for_each(|desk| desk.allow(permission));
                run.compute.iter().for_each(|compute| compute.allow(permission));
                programs::allowed(permission, run.desk.is_some())
            }
            None if run.compute.is_some() || run.desk.is_some() => {
                "Type /permissions auto, /permissions ask or /permissions read-only.".into()
            }
            None => "This Lemma came without the parts that run programs.".into(),
        },
        Some(Command::Compute) => match (&run.compute, ceiling) {
            (Some(compute), Some(ceiling)) => {
                compute.set_ceiling(ceiling);
                format!("{} What is running keeps what it has.", programs::most(ceiling))
            }
            (Some(compute), None) if rest(&message).is_empty() => {
                format!("{} {}", programs::most(compute.ceiling()), programs::HOW_MUCH)
            }
            (Some(_), None) => programs::HOW_MUCH.into(),
            (None, _) => "This Lemma came without the parts that run programs.".into(),
        },
        Some(Command::Delegation) => match delegation {
            None => helpers::WHICH.into(),
            // Nothing that is said there counts for anything else.
            Some(_) if run.home.is_none() => helpers::NOT_IN_DEMO.into(),
            Some(delegation) => {
                run.consent.allow(delegation);
                let ended = run.team.as_ref().filter(|_| delegation == Delegation::Off).and_then(|team| team.stop());
                let ended = ended.map(|who| format!(" {who} is stopped.")).unwrap_or_default();
                let later = match () {
                    () if run.team.is_some() || delegation == Delegation::Off => String::new(),
                    () if !run.can_persist => format!(" {}", helpers::NO_TOOLS),
                    () => {
                        let limits = screen::either(&screen::limits(&run.limits));
                        let has_web = run.limits.cost.is_some() && run.searches();
                        let web = match has_web {
                            true => format!(" Web off for it. {}", screen::no_web("web_uncapped")),
                            false => String::new(),
                        };
                        format!(" From the next question on, for up to {limits}.{web}")
                    }
                };
                format!("{}{ended}{later}", helpers::allowed(delegation))
            }
        },
        Some(Command::Agents) => match (&run.team, rest(&message)) {
            (Some(team), "stop") => match team.stop() {
                Some(who) => format!("Stopping {who}. The question goes on."),
                None => "Nobody is helping right now.".into(),
            },
            (Some(team), "") => helpers::now(team),
            (Some(team), _) => {
                format!("{}\nWhat is on record can be read once this answer is finished.", helpers::now(team))
            }
            (None, _) => "Nobody helps with this question.".into(),
        },
        Some(Command::Python) => "/python shows the last program once this answer is finished.".into(),
        Some(Command::Artifacts | Command::Evidence | Command::Verify) => {
            "What is kept and what was checked can be seen once this answer is finished.".into()
        }
        Some(Command::Workspace | Command::Changes | Command::Undo) => {
            "This can be seen and changed once this answer is finished. /permissions read-only lets the model change nothing more.".into()
        }
        Some(Command::Sources) => "/sources shows everything once this answer is finished.".into(),
        Some(Command::Now) => "Type /now and what you want to add.".into(),
        Some(Command::Pause) => {
            run.control.pause();
            match run.compute.as_ref().and_then(|compute| compute.make_way()) {
                Some(true) => "Pausing once the program has ended. /stop ends it now.".into(),
                Some(false) => "Pausing. What the program needs is looked for again once this goes on.".into(),
                None => "Pausing. What is on its way still arrives.".into(),
            }
        }
        Some(Command::Stop) => {
            run.stop();
            return None;
        }
        Some(Command::Quit) => {
            run.leave = true;
            run.stop();
            return None;
        }
        Some(Command::Persist(_) | Command::Native) if run.is_native => {
            "OpenAI keeps the model at this question already. /stop ends it.".into()
        }
        Some(Command::Native) => "/persist native cannot change a question that is being answered.".into(),
        Some(Command::Persist(true)) if !run.can_persist => {
            screen::failure("persist_unsupported", None, None, Place::Menu)
        }
        Some(Command::Persist(true)) => {
            let (before, had_web) = (run.control.grant().cost, run.searches());
            run.set_persist(true);
            if let Some(compute) = &run.compute {
                compute.shorten(run.control.grant().deadline);
            }
            let limits = allowance(&run.control).join(", ");
            let is_late = run.control.grant().cost != before;
            let late = if is_late { " The request on its way is not held to the amount." } else { "" };
            let gone = had_web && !run.searches();
            if gone {
                // Whatever is added from here on is said while the web is off.
                run.control.set_web(Web::Off);
            }
            let web = if gone { format!(" Web off for it. {}", screen::no_web("web_uncapped")) } else { String::new() };
            format!("Persist on for this question: {limits}.{late}{web}")
        }
        Some(Command::Persist(false)) => {
            run.set_persist(false);
            "Persist off. No further attempt will start.".into()
        }
        Some(_) => "While an answer is running you can use /stop, /pause, /now, /queue, /status, /limits, /persist, \
                /persist off, /web off, /permissions, /compute, /delegation, /agents and /quit."
            .into(),
    };
    Some(Reply { text, about })
}

/// Does something with a queued message. It can have left the queue in the meantime.
fn moved(run: &mut Running, name: &str, how: Move) -> Option<Reply> {
    let Some(index) = run.queued.iter().position(|message| message.submission == name) else {
        return Some(Reply { text: GONE.into(), about: About::Remark });
    };
    if how == Move::Promote {
        let message = &run.queued[index];
        if !run.recorder.as_ref().is_some_and(|recorder| recorder.promote(&run.control, message)) {
            let text = "This answer is finished already, so the message stays in the queue.".into();
            return Some(Reply { text, about: About::Remark });
        }
        run.compute.iter().for_each(|compute| _ = compute.make_way());
        let text = "Added to this question. The next request contains it.".into();
        let message = run.queued.remove(index);
        run.promoted.push(message.clone());
        return Some(Reply { text, about: About::Promotion(message.text) });
    }
    let Message { submission, text } = run.queued.remove(index);
    run.withdrawn.push(submission.clone());
    if let Some(recorder) = &run.recorder {
        recorder.drop_queued(submission);
    }
    let about = if how == Move::Edit { About::Edit(text) } else { About::Other };
    Some(Reply { text: String::new(), about })
}

/// The commands that can be used while there is an answer to wait for.
fn menu_during(can_persist: bool, is_native: bool, has_web: bool, computes: bool, has_team: bool) -> Vec<Entry> {
    let entry = |name, about| Entry { name, about, takes_text: matches!(name, "/now" | "/queue") };
    let mut menu = vec![
        entry("/stop", "Stop this answer, like Ctrl+C"),
        entry("/pause", "Let the current step finish and then wait"),
        entry("/now", "Add something to this question"),
        entry("/queue", "Ask something once this is finished, like Enter"),
    ];
    if can_persist && !is_native {
        menu.push(entry("/persist", "Keep working on this question until it is settled"));
        menu.push(entry("/persist off", "Begin no further attempt"));
    }
    if has_web {
        menu.push(entry("/web off", "Let no further request look anything up"));
    }
    if computes {
        menu.push(entry("/permissions ask", "Show me each program first, and stop what is running"));
        menu.push(entry("/permissions read-only", "Run nothing, and stop what is running"));
        menu.push(entry("/compute", "Show how long a program may run, and its memory"));
    }
    if has_team {
        menu.push(entry("/agents", "Show who helps, and what they are doing"));
        menu.push(entry("/agents stop", "Stop whoever helps, and go on without them"));
        menu.push(entry("/delegation off", "Let nobody help, and stop whoever does"));
    }
    menu.push(entry("/status", "Show what is going on, who pays and what is left"));
    menu.push(entry("/limits", "Show what is left for this question"));
    menu.push(entry("/quit", "Stop and leave"));
    menu
}

/// Asks this once the answer is finished. It is an ordinary question then.
fn queue(run: &mut Running, text: String) -> String {
    // Where the queue can be seen, there is nothing to say about it.
    let reply = if run.number > 0 { String::new() } else { format!("Queued until this answer is finished: {text}") };
    match Message::new(text) {
        Ok(message) => {
            if let Some(recorder) = &run.recorder {
                recorder.queue(message.clone());
            }
            run.queued.push(message);
            reply
        }
        Err(_) => "This could not be queued.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: Paper = Paper { look: Look::Plain, watched: Watched::Nothing, live: None };

    fn keyboard() -> (Keyboard, Reader) {
        let shared = Arc::new(Shared::default());
        (Keyboard { shared: shared.clone(), paper: PAPER }, Reader::new(shared, PAPER))
    }

    fn watched(keyboard: &Keyboard) -> Arc<Control> {
        let run = running();
        let control = run.control.clone();
        keyboard.watch(run);
        control
    }

    fn running() -> Running {
        Running {
            control: Arc::new(Control::new(false, Limits::standard(false))),
            transcript: Arc::new(Mutex::new(Transcript::begin(PAPER, None, None))),
            recorder: None,
            can_persist: true,
            is_native: false,
            home: None,
            compute: None,
            desk: None,
            permission: Permission::Auto,
            team: None,
            consent: Arc::default(),
            limits: Limits::standard(true),
            who: String::new(),
            queued: Vec::new(),
            withdrawn: Vec::new(),
            promoted: Vec::new(),
            leave: false,
            has_web: false,
            is_web_off: false,
            number: 0,
        }
    }

    #[test]
    fn a_search_that_an_amount_ends_is_not_said_to_go_on() {
        for (cost, stays) in [(None, true), (Some(1), false)] {
            let mut run = Running { has_web: true, limits: Limits { cost, ..Limits::standard(true) }, ..running() };
            run.control.set_web(Web::Live);
            let mut say = |words: &str| match during_a_run(&mut run, words.into(), false) {
                Some(reply) => reply.text,
                None => String::new(),
            };
            assert!(say("/status").contains(", web live"));
            assert_eq!(say("/persist").contains("Web off for it."), !stays);
            assert_eq!(say("/status").contains(", web live"), stays);
        }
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
        let queued = keyboard.release().queued;
        assert_eq!(queued.iter().map(|message| &*message.text).collect::<Vec<_>>(), ["and another thing"]);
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
        assert_eq!(keyboard.shared.lock().entered, Some(Typed::Line("a moment too early".to_owned().into())));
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
        assert_eq!(Command::of("/persist native"), Some(Command::Native));
        assert_eq!(Command::of("/persist native 24h"), Some(Command::Unknown));
        assert_eq!(Command::of("/usr/bin"), Some(Command::Unknown));
        assert_eq!(Command::of("/now only over ℚ"), Some(Command::Now));
        assert_eq!(Command::of("/nowhere"), Some(Command::Unknown));
        for (line, command) in [("/queue", Command::Queue), ("/limits", Command::Limits), ("/status", Command::Status)]
        {
            assert_eq!(Command::of(line), Some(command));
        }
        assert_eq!((Command::of("/limits 30m $5"), rest("/limits 30m  $5 ")), (Some(Command::Limits), "30m  $5"));
        assert_eq!((Command::of("/status now"), rest("/queue")), (Some(Command::Unknown), ""));
        assert_eq!((Command::of("/web cached"), Command::of("/web")), (Some(Command::Web), Some(Command::Web)));
        assert_eq!((Command::of("/sources"), Command::of("/back")), (Some(Command::Sources), Some(Command::Back)));
        assert_eq!(
            (Command::of("/sources all"), Command::of("/webs")),
            (Some(Command::Unknown), Some(Command::Unknown))
        );
        assert_eq!(
            (Command::of("/research on cubes"), words("/research on cubes")),
            (Some(Command::Research), "on cubes")
        );
        // Whatever is in the first line would otherwise go to everything else that was said here.
        let long = "/research\non cubes\n\nand squares";
        assert_eq!((Command::of(long), rest(long)), (Some(Command::Research), "on cubes\n\nand squares"));
        assert_eq!((words("/web live"), words("/sources")), ("", ""));
        for message in ["", " /stop", "stop", "/stop\nhere", "/stop\n"] {
            assert_eq!(Command::of(message), None, "{message:?}");
        }
    }
}
