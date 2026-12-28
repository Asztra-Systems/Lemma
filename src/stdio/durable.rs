//! Conversations that outlive the session, for hosts that ask for them.
//!
//! The reader of the session only stops runs. Everything else it hands to the clerk, so it never waits for the disk. The
//! clerk carries out one command after the other, a worker does the run, and the follower sends what has been kept.
//! Nothing about a run reaches the host in any other way, so it has seen nothing that a new process would not know.

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::{Body, Bounds, Host, Outbox, limits, line, retryable};
use crate::cancel::{Cancel, lock};
use crate::connect::{Auth, Connection};
use crate::engine::{Checker, Control, Conversation, Limits, Work};
use crate::price;
use crate::provider::Vendor;
use crate::record::{Bell, Recorder};
use crate::store::{
    self, Drafted, Held, More, Owned, Party, Place, Question, Receipt, Refusal, Reopened, Run, Saved, Shown, Status,
    Store,
};
use crate::turn::Reason;

const CAPABILITIES: [&str; 10] =
    ["start", "stop", "shutdown", "durable", "attach", "history", "usage", "control", "cost_limit", "recovery"];

/// What a host can use. It hears of recovery only if it has asked for that.
pub(super) fn capabilities(recovers: bool) -> &'static [&'static str] {
    &CAPABILITIES[..CAPABILITIES.len() - usize::from(!recovers)]
}

/// Commands that wait for the clerk. A host that sends more is told to try again.
const COMMANDS: usize = 16;
/// How often to look for news of a run that another process works on.
const POLL: Duration = Duration::from_millis(100);
/// Nobody else rings, so there is nothing to look for.
const NEVER: Duration = Duration::from_secs(24 * 60 * 60);
const LISTED: u32 = 50;
const MOST_LISTED: u32 = 200;
const EVENTS: u32 = 100;
const MOST_EVENTS: u32 = 500;
const PAGE_BYTES: usize = 256 * 1024;
const FOLLOWED_BYTES: usize = 64 * 1024;
const LONGEST_CONSENT: u64 = 24 * 60 * 60;

/// What a host can ask for, besides `hello` and `shutdown`.
enum Command {
    Start {
        prompt: String,
        persist: bool,
        auth: Option<String>,
        limits: Option<Bounds>,
        conversation: Option<String>,
    },
    Queue {
        conversation: String,
        prompt: String,
        persist: bool,
        limits: Option<Bounds>,
    },
    List {
        before: Option<String>,
        limit: Option<u32>,
    },
    History {
        conversation: String,
        before: Option<Cursor>,
        limit: Option<u32>,
    },
    Attach {
        run: String,
        after_seq: u64,
    },
    Status {
        run: String,
    },
    Usage {
        conversation: Option<String>,
        run: Option<String>,
    },
    Stop {
        run: String,
    },
    Pause {
        run: String,
    },
    Resume {
        run: String,
        limits: Option<Bounds>,
    },
    /// Work on a question that has no answer.
    Provisional {
        run: String,
    },
    Steer {
        run: String,
        prompt: String,
    },
    SetPersist {
        run: String,
        on: bool,
    },
    AllowBackground {
        run: String,
        seconds: u64,
    },
    RevokeBackground {
        run: String,
    },
    Presence {
        present: bool,
    },
}

/// Every field that a command can have. A list for each command would make the program 66 KB larger.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Fields {
    #[serde(rename = "v")]
    _v: IgnoredAny,
    #[serde(rename = "op")]
    _op: IgnoredAny,
    #[serde(rename = "id")]
    _id: IgnoredAny,
    prompt: Option<String>,
    persist: Option<bool>,
    auth: Option<String>,
    limits: Option<Bounds>,
    conversation: Option<String>,
    run: Option<String>,
    before: Option<Box<RawValue>>,
    limit: Option<u32>,
    after_seq: Option<u64>,
    on: Option<bool>,
    seconds: Option<u64>,
    present: Option<bool>,
}

impl Fields {
    fn before<'a, T: Deserialize<'a>>(before: Option<&'a RawValue>) -> Result<Option<T>, Refusal> {
        before.map(|before| serde_json::from_str(before.get())).transpose().map_err(|_| "invalid_request")
    }
}

impl Command {
    /// The run that this stops.
    fn stops(&self) -> Option<&str> {
        if let Self::Stop { run } = self { Some(run) } else { None }
    }

    /// Reads a command. It must have what it needs and nothing that it does not know.
    fn read(op: Option<&str>, text: &str) -> Result<Self, Refusal> {
        const NEEDED: Refusal = "invalid_request";
        let read = serde_json::from_str::<Fields>(text);
        let is_read = read.is_ok();
        let mut fields = read.unwrap_or_default();
        let Fields { prompt, persist, auth, limits, conversation, run, .. } = &mut fields;
        let command = match op.unwrap_or_default() {
            "start" => Self::Start {
                prompt: prompt.take().ok_or(NEEDED)?,
                persist: persist.take().unwrap_or_default(),
                auth: auth.take(),
                limits: limits.take(),
                conversation: conversation.take(),
            },
            "queue" => Self::Queue {
                conversation: conversation.take().ok_or(NEEDED)?,
                prompt: prompt.take().ok_or(NEEDED)?,
                persist: persist.take().unwrap_or_default(),
                limits: limits.take(),
            },
            "list" => {
                Self::List { before: Fields::before(fields.before.take().as_deref())?, limit: fields.limit.take() }
            }
            "history" => Self::History {
                conversation: conversation.take().ok_or(NEEDED)?,
                before: Fields::before(fields.before.take().as_deref())?,
                limit: fields.limit.take(),
            },
            "attach" => {
                Self::Attach { run: run.take().ok_or(NEEDED)?, after_seq: fields.after_seq.take().unwrap_or_default() }
            }
            "status" => Self::Status { run: run.take().ok_or(NEEDED)? },
            "usage" => Self::Usage { conversation: conversation.take(), run: run.take() },
            "stop" => Self::Stop { run: run.take().ok_or(NEEDED)? },
            "pause" => Self::Pause { run: run.take().ok_or(NEEDED)? },
            "resume" => Self::Resume { run: run.take().ok_or(NEEDED)?, limits: limits.take() },
            "provisional" => Self::Provisional { run: run.take().ok_or(NEEDED)? },
            "steer" => Self::Steer { run: run.take().ok_or(NEEDED)?, prompt: prompt.take().ok_or(NEEDED)? },
            "set_persist" => Self::SetPersist { run: run.take().ok_or(NEEDED)?, on: fields.on.take().ok_or(NEEDED)? },
            "allow_background" => {
                Self::AllowBackground { run: run.take().ok_or(NEEDED)?, seconds: fields.seconds.take().ok_or(NEEDED)? }
            }
            "revoke_background" => Self::RevokeBackground { run: run.take().ok_or(NEEDED)? },
            "presence" => Self::Presence { present: fields.present.take().ok_or(NEEDED)? },
            _ => return Err("unsupported_operation"),
        };
        // Whatever is left belongs to another command.
        let Fields {
            prompt: None,
            persist: None,
            auth: None,
            limits: None,
            conversation: None,
            run: None,
            before: None,
            limit: None,
            after_seq: None,
            on: None,
            seconds: None,
            present: None,
            ..
        } = fields
        else {
            return Err(NEEDED);
        };
        if is_read { Ok(command) } else { Err(NEEDED) }
    }
}

/// Where a page of the history ended.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    run: String,
    seq: u64,
}

/// How much more a question may use, unless that makes no sense.
fn more(bounds: Option<Bounds>) -> Option<More> {
    let Some(Bounds { requests, seconds, dollars }) = bounds else { return Some(More::default()) };
    let more = More { requests, time: seconds.map(Duration::from_secs), cost: dollars };
    (requests != Some(0) && seconds != Some(0)).then_some(more)
}

/// What somebody does with a run that is there already.
#[derive(Debug, PartialEq)]
enum Act {
    Stop,
    Pause,
    Resume(More),
    Steer(String),
    SetPersist(bool),
    Allow(Duration),
    Revoke,
}

impl Act {
    /// The same for the same command, whoever sends it and whenever.
    fn request(&self, run: &str) -> String {
        match self {
            Self::Stop => json!(["stop", run]),
            Self::Pause => json!(["pause", run]),
            Self::Resume(more) if *more == More::default() => json!(["resume", run]),
            Self::Resume(More { requests, time, cost }) => {
                json!(["resume", run, requests, time.map(|time| time.as_secs()), cost])
            }
            Self::Steer(text) => json!(["steer", run, text]),
            Self::SetPersist(on) => json!(["set_persist", run, on]),
            Self::Allow(time) => json!(["allow_background", run, time.as_secs()]),
            Self::Revoke => json!(["revoke_background", run]),
        }
        .to_string()
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Reply<'a> {
    List {
        id: &'a str,
        conversations: Vec<Listed<'a>>,
        more: bool,
    },
    History {
        id: &'a str,
        conversation: &'a str,
        /// The oldest one first.
        events: Vec<Box<RawValue>>,
        /// Whether there is anything before these.
        more: bool,
        /// The runs of this conversation that have not ended.
        open: Vec<Open<'a>>,
    },
    Provisional {
        id: &'a str,
        run: &'a str,
        conversation: &'a str,
        attempt: u32,
        /// Whether the model had finished this attempt. That does not make it an answer.
        complete: bool,
        text: &'a str,
    },
    Attached {
        id: &'a str,
        run: &'a str,
        conversation: &'a str,
        state: &'a str,
        /// The last event that there is at this moment.
        seq: i64,
    },
    Run {
        id: &'a str,
        run: &'a str,
        conversation: &'a str,
        state: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<&'a str>,
        seq: i64,
        prompt: &'a str,
        persist: bool,
        /// How often the question was amended.
        amendments: u32,
        limits: Value,
        /// Milliseconds since 1970, like every time here.
        #[serde(skip_serializing_if = "Option::is_none")]
        deadline: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        background_until: Option<i64>,
    },
    Usage {
        id: &'a str,
        conversation: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        run: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        auth: Option<&'a str>,
        runs: i64,
        requests: i64,
        attempts: i64,
        checks: i64,
        active_ms: i64,
        tokens: Value,
        /// How many requests the tokens leave out, because nobody knows theirs.
        unknown: Value,
        /// Requests without a known end.
        unresolved: i64,
        /// What requests have cost, and what is reserved for those of which nobody knows that.
        #[serde(skip_serializing_if = "Option::is_none")]
        dollars: Option<Value>,
    },
}

#[derive(Serialize)]
struct Listed<'a> {
    id: &'a str,
    title: &'a str,
    model: &'a str,
    updated: i64,
    revision: i64,
}

#[derive(Serialize)]
struct Open<'a> {
    run: &'a str,
    state: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
}

/// Everything that a host asked for with a question, besides its words. Defaults are filled in, so that the same question
/// looks the same whether or not somebody spells them out.
fn request(op: &str, conversation: Option<&str>, persist: bool, auth: Option<&str>, limits: Limits) -> String {
    let time = limits.time.map(|time| time.as_millis() as u64);
    match limits.cost {
        // What was asked before there was such a limit still looks the same.
        None => json!([op, conversation, persist, auth, limits.requests, time]).to_string(),
        cost => json!([op, conversation, persist, auth, limits.requests, time, cost]).to_string(),
    }
}

/// An event of a run with its place, as JSON.
fn placed(shown: &Shown) -> String {
    let body = shown.body.trim_end();
    let body = body.strip_suffix('}').unwrap_or(body);
    format!("{body},\"run\":\"{}\",\"seq\":{}}}", shown.run, shown.seq)
}

pub(super) struct Desk {
    host: Arc<Host>,
    outbox: Arc<Outbox>,
    /// Never waited for by anybody who also has to notice a Stop. Whoever holds this may take `state`, not the other way
    /// around, and `watches` comes before both.
    store: Arc<Mutex<Store>>,
    state: Mutex<State>,
    changed: Condvar,
    watches: Mutex<Vec<Watch>>,
    bell: Arc<Bell>,
    clerk: Mutex<Option<SyncSender<(String, Command)>>>,
    /// The host knows what to do with a question that has come to a stop by itself.
    recovers: bool,
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    closing: bool,
    /// Nobody looks at the host program right now.
    is_absent: bool,
    /// Nothing will happen any more.
    is_done: bool,
    /// The runs that the host wants to stop, once for each command that is still to be carried out. None of them may
    /// begin before that.
    stopping: Vec<String>,
    /// The runs that such a command could not stop. They may not begin either, unless the host asks for that.
    unstopped: Vec<String>,
    /// Runs that were paused and that have turned out to be stopped. The host is still to hear of that.
    ended: Vec<Watch>,
}

/// The run that this process works on.
#[derive(Clone)]
struct Active {
    run: String,
    conversation: String,
    payer: String,
    control: Arc<Control>,
    recorder: Arc<Recorder>,
}

/// A run whose events the host wants, and the last one that is on its way.
struct Watch {
    saved: Saved,
    run: Run,
    after: i64,
    /// The command that has asked for this, unless this session has worked on the run itself.
    attached: Option<String>,
    /// Goes ahead of the events.
    hello: Option<String>,
}

/// Everything it takes to work on a run.
struct Job {
    saved: Saved,
    held: Arc<Held>,
    connection: Connection,
    conversation: Conversation,
    run: Run,
    owned: Owned,
    work: Work,
    amendments: Vec<String>,
    consent: Option<i64>,
}

/// Whether something is going on, or will without anybody doing anything about it.
fn is_begun(run: &Run) -> bool {
    matches!(run.status, Status::Active | Status::Queued)
}

impl Desk {
    pub(super) fn open(host: Arc<Host>, outbox: Arc<Outbox>, store: Store) -> io::Result<Arc<Self>> {
        let (send, commands) = sync_channel(COMMANDS);
        let desk = Arc::new(Self {
            recovers: store.recovers(),
            host,
            outbox,
            store: Arc::new(Mutex::new(store)),
            state: Mutex::default(),
            changed: Condvar::new(),
            watches: Mutex::default(),
            bell: Arc::default(),
            clerk: Mutex::new(Some(send)),
        });
        let (follower, clerk) = (desk.clone(), desk.clone());
        std::thread::Builder::new().spawn(move || follower.follow())?;
        std::thread::Builder::new().spawn(move || clerk.serve(commands))?;
        Ok(desk)
    }

    /// Takes a command from the reader.
    pub(super) fn command(&self, id: &str, op: Option<&str>, text: &str) -> Result<(), Refusal> {
        if op == Some("provisional") && !self.recovers {
            return Err("unsupported_operation");
        }
        let command = Command::read(op, text)?;
        if !self.recovers && matches!(command, Command::Resume { limits: Some(_), .. }) {
            return Err("invalid_request");
        }
        let stopping = command.stops().map(str::to_owned);
        if let Command::Resume { run, .. } = &command {
            lock(&self.state).unstopped.retain(|unstopped| unstopped != run);
        }
        if let Some(run) = &stopping {
            // This must not wait for anything. The clerk confirms it later.
            lock(&self.state).stopping.push(run.clone());
            if let Some(active) = self.active(run) {
                active.recorder.stop(&active.control);
            }
        }
        let clerk = lock(&self.clerk);
        let result = match &*clerk {
            Some(clerk) => clerk.try_send((id.to_owned(), command)).map_err(|error| match error {
                TrySendError::Full(_) => "busy",
                TrySendError::Disconnected(_) => "internal",
            }),
            None => Err("closing"),
        };
        if let (Some(run), Err(_)) = (&stopping, result) {
            self.has_stopped(run, result);
        }
        result
    }

    /// A command to stop this run was carried out or turned away.
    fn has_stopped(&self, run: &str, result: Result<(), Refusal>) {
        let state = &mut *lock(&self.state);
        if let Some(place) = state.stopping.iter().position(|stopping| stopping == run) {
            state.stopping.swap_remove(place);
        }
        state.unstopped.retain(|unstopped| unstopped != run);
        if !matches!(result, Ok(()) | Err("unknown_run")) {
            state.unstopped.push(run.to_owned());
        }
    }

    /// Lets nothing further begin and interrupts what is going on. Commands that have arrived still get their replies.
    pub(super) fn close(&self) {
        let mut state = lock(&self.state);
        state.closing = true;
        if let Some(active) = &state.active {
            active.control.interrupt();
        }
        drop(state);
        lock(&self.clerk).take();
    }

    /// Waits until the last run is kept as it is.
    pub(super) fn settled_within(&self, time: Duration) {
        let is_working = |state: &mut State| state.active.is_some();
        drop(self.changed.wait_timeout_while(lock(&self.state), time, is_working));
    }

    fn active(&self, run: &str) -> Option<Active> {
        lock(&self.state).active.clone().filter(|active| active.run == run)
    }

    fn reply(&self, line: String) {
        if !self.outbox.reply(line) {
            (self.host.give_up)();
        }
    }

    fn acknowledge(&self, id: &str, run: &str, state: &str, reason: Option<&str>) {
        self.reply(line(Body::Ack { id, run: Some(run), state, reason }));
    }

    fn serve(self: Arc<Self>, commands: Receiver<(String, Command)>) {
        for (id, command) in commands {
            let stopping = command.stops().map(str::to_owned);
            let result = catch_unwind(AssertUnwindSafe(|| self.perform(&id, command))).unwrap_or(Err("internal"));
            if let Some(run) = &stopping {
                self.has_stopped(run, result);
            }
            if let Err(code) = result {
                self.reply(line(Body::Error { id: Some(&id), code, retryable: retryable(code) }));
            }
        }
        let is_working = |state: &mut State| state.active.is_some();
        let state = self.changed.wait_while(lock(&self.state), is_working);
        state.unwrap_or_else(PoisonError::into_inner).is_done = true;
        self.bell.ring();
    }

    fn perform(self: &Arc<Self>, id: &str, command: Command) -> Result<(), Refusal> {
        match command {
            Command::Start { prompt, persist, auth, limits: bounds, conversation } => {
                let limits = limits(persist, bounds).ok_or("invalid_request")?;
                self.start(id, &prompt, persist, auth.as_deref(), limits, conversation.as_deref())
            }
            Command::Queue { conversation, prompt, persist, limits: bounds } => {
                let limits = limits(persist, bounds).ok_or("invalid_request")?;
                self.queue(id, &conversation, &prompt, persist, limits)
            }
            Command::List { before, limit } => self.list(id, before.as_deref(), limit),
            Command::History { conversation, before, limit } => self.history(id, &conversation, before, limit),
            Command::Attach { run, after_seq } => self.attach(id, &run, after_seq),
            Command::Status { run } => self.status(id, &run),
            Command::Usage { conversation: Some(conversation), run: None } => self.usage(id, Some(&conversation), None),
            Command::Usage { conversation: None, run: Some(run) } => self.usage(id, None, Some(&run)),
            Command::Usage { .. } => Err("invalid_request"),
            Command::Stop { run } => self.control(id, &run, &Act::Stop),
            Command::Pause { run } => self.control(id, &run, &Act::Pause),
            Command::Resume { run, limits } => {
                self.control(id, &run, &Act::Resume(more(limits).ok_or("invalid_request")?))
            }
            Command::Provisional { run } => self.provisional(id, &run),
            Command::Steer { prompt, .. } if prompt.trim().is_empty() => Err("invalid_request"),
            Command::Steer { run, prompt } => self.control(id, &run, &Act::Steer(prompt)),
            Command::SetPersist { run, on } => self.control(id, &run, &Act::SetPersist(on)),
            Command::AllowBackground { run, seconds } => {
                if !(1..=LONGEST_CONSENT).contains(&seconds) {
                    return Err("invalid_request");
                }
                self.control(id, &run, &Act::Allow(Duration::from_secs(seconds)))
            }
            Command::RevokeBackground { run } => self.control(id, &run, &Act::Revoke),
            Command::Presence { present } => {
                let mut state = lock(&self.state);
                state.is_absent = !present;
                let active = state.active.as_ref().map(|active| active.control.clone());
                if let Some(control) = &active {
                    control.leave_alone(!present);
                }
                drop(state);
                if let Some(control) = active {
                    control.admitted();
                }
                let state = if present { "present" } else { "absent" };
                self.reply(line(Body::Ack { id, run: None, state, reason: None }));
                Ok(())
            }
        }
    }

    /// The method that pays, if this host may name it.
    fn method<'a>(&'a self, auth: Option<&'a str>) -> Result<Option<&'a str>, Refusal> {
        match auth {
            Some(auth) if !self.host.auth_methods.contains(&auth) => Err("auth_not_allowed"),
            Some(auth) => Ok(Some(auth)),
            None => Ok(self.host.auth_methods.first().copied()),
        }
    }

    fn start(
        self: &Arc<Self>,
        id: &str,
        prompt: &str,
        persist: bool,
        auth: Option<&str>,
        limits: Limits,
        conversation: Option<&str>,
    ) -> Result<(), Refusal> {
        if prompt.trim().is_empty() {
            return Err("invalid_request");
        }
        let auth = self.method(auth)?;
        let party = (self.host.party)()?;
        let request = request("start", conversation, persist, auth, limits);
        let accepted = |run: &str, conversation: &str, state, reason| {
            let conversation = Some(conversation);
            self.reply(line(Body::Accepted { id, run, conversation, seq: 1, auth, state, reason }));
        };
        if let Some(run) = self.submitted(id, &request, prompt, &party)? {
            accepted(&run.id, &run.conversation, Some(run.status.word()), run.reason.as_deref());
            return Ok(());
        }
        self.idle()?;
        let question = Question { submission: id, request: &request, prompt, persist, limits };
        let mut store = lock(&self.store);
        let (saved, held, mut history, connection);
        match conversation {
            Some(conversation) => {
                let found = store.find(conversation, &party.payer)?;
                held = self.own(&mut store, &found)?;
                if !store.unfinished(&found)?.is_empty() {
                    return Err("run_open");
                }
                connection = self.connect(&party, Some(&found.party))?;
                history = store.history(&found, connection.checker.map(Checker::tool))?;
                saved = Some(found);
            }
            None => {
                connection = self.connect(&party, None)?;
                (saved, history) = (None, Conversation::default());
                held = None;
            }
        }
        if persist && !connection.traits.tools {
            return Err("persist_unsupported");
        }
        connection.allows(&limits)?;
        let work = Work::begin(&mut history, prompt.to_owned(), connection.checker.map(Checker::tool), persist);
        let effort = connection.effort;
        let (held, (saved, run, owned)) = match (&saved, held) {
            (Some(saved), Some(held)) => (held, store.accept(Place::In(saved), effort, &question, &history, &work)?),
            _ => {
                let (fresh, held) = store.fresh()?;
                let party = connection.party.as_ref().unwrap_or(&party);
                (held, store.accept(Place::New(party, &fresh), effort, &question, &history, &work)?)
            }
        };
        drop(store);
        history.keep();
        let watch = Watch { saved: saved.clone(), run: run.clone(), after: 1, attached: None, hello: None };
        let amendments = Vec::new();
        self.launch(Job {
            saved,
            held,
            connection,
            conversation: history,
            run,
            owned,
            work,
            amendments,
            consent: None,
        });
        accepted(&watch.run.id, &watch.saved.id, None, None);
        self.watch(watch);
        Ok(())
    }

    /// Saves a question that is to follow what is going on in its conversation. If nothing is, it waits for a resume.
    fn queue(
        self: &Arc<Self>,
        id: &str,
        conversation: &str,
        prompt: &str,
        persist: bool,
        limits: Limits,
    ) -> Result<(), Refusal> {
        if prompt.trim().is_empty() {
            return Err("invalid_request");
        }
        let party = (self.host.party)()?;
        let request = request("queue", Some(conversation), persist, None, limits);
        if let Some(run) = self.submitted(id, &request, prompt, &party)? {
            self.acknowledge(id, &run.id, run.status.word(), run.reason.as_deref());
            return Ok(());
        }
        let question = Question { submission: id, request: &request, prompt, persist, limits };
        let mut store = lock(&self.store);
        let saved = store.find(conversation, &party.payer)?;
        if limits.cost.is_some() {
            // The first request would only find out later that nobody can keep to this.
            let vendor = Vendor::named(&saved.party.provider).ok_or("cost_unsupported")?;
            Auth::ApiKey(vendor).tariff(&saved.party.model)?;
        }
        let held = self.own(&mut store, &saved)?;
        // The worker looks for queued questions under the same lock before it leaves.
        let runs = store.unfinished(&saved)?;
        // What is held comes first, and only a resume sends that.
        let follows = runs.iter().any(is_begun) && runs.iter().all(|run| run.status != Status::Held);
        let status = if follows { Status::Queued } else { Status::Held };
        let run = store.queue(&saved, &question, status)?;
        let run = store.run(&run, &party.payer)?;
        drop((held, store));
        self.acknowledge(id, &run.id, status.word(), None);
        self.watch(Watch { saved, run, after: 0, attached: None, hello: None });
        Ok(())
    }

    fn list(&self, id: &str, before: Option<&str>, limit: Option<u32>) -> Result<(), Refusal> {
        let limit = limit.unwrap_or(LISTED);
        if !(1..=MOST_LISTED).contains(&limit) {
            return Err("invalid_request");
        }
        let party = (self.host.party)()?;
        let store = lock(&self.store);
        if let Some(before) = before {
            store.find(before, &party.payer)?;
        }
        let list = store.list(Some(&party.payer), before, limit + 1)?;
        drop(store);
        let more = list.len() > limit as usize;
        let show = |saved| {
            let Saved { id, title, updated, revision, party, .. }: &Saved = saved;
            Listed { id, title, model: &party.model, updated: *updated, revision: *revision }
        };
        let conversations = list.iter().take(limit as usize).map(show).collect();
        self.reply(line(Reply::List { id, conversations, more }));
        Ok(())
    }

    fn history(&self, id: &str, conversation: &str, before: Option<Cursor>, limit: Option<u32>) -> Result<(), Refusal> {
        let limit = limit.unwrap_or(EVENTS);
        if !(1..=MOST_EVENTS).contains(&limit) {
            return Err("invalid_request");
        }
        let party = (self.host.party)()?;
        let mut store = lock(&self.store);
        let saved = store.find(conversation, &party.payer)?;
        self.settle(&mut store, &saved)?;
        let before = match &before {
            Some(cursor) => Some((&*cursor.run, i64::try_from(cursor.seq).map_err(|_| "invalid_cursor")?)),
            None => None,
        };
        let page = store.page(&saved, before, limit, PAGE_BYTES)?;
        let more = match page.last() {
            Some(first) => !store.page(&saved, Some((&first.run, first.seq)), 1, 1)?.is_empty(),
            None => false,
        };
        let runs = store.unfinished(&saved)?;
        drop(store);
        let events = page.iter().rev().filter_map(|shown| RawValue::from_string(placed(shown)).ok()).collect();
        let show = |run| {
            let Run { id, status, code, .. }: &Run = run;
            Open { run: id, state: status.word(), code: code.as_deref() }
        };
        let open = runs.iter().map(show).collect();
        self.reply(line(Reply::History { id, conversation, events, more, open }));
        Ok(())
    }

    /// Finds a run for somebody who only wants to look at it.
    fn look(&self, store: &mut Store, run: &str, party: &Party) -> Result<(Saved, Run), Refusal> {
        let found = store.run(run, &party.payer)?;
        let saved = store.find(&found.conversation, &party.payer)?;
        self.settle(store, &saved)?;
        Ok((saved, store.run(run, &party.payer)?))
    }

    fn attach(&self, id: &str, run: &str, after: u64) -> Result<(), Refusal> {
        let party = (self.host.party)()?;
        let mut store = lock(&self.store);
        let (saved, run) = self.look(&mut store, run, &party)?;
        drop(store);
        let after = i64::try_from(after).ok().filter(|after| *after <= run.seq).ok_or("invalid_cursor")?;
        let (state, seq) = (run.status.word(), run.seq);
        // This goes the way of the events, so everything that comes after it is what this command has asked for.
        let hello = Some(line(Reply::Attached { id, run: &run.id, conversation: &saved.id, state, seq }));
        self.watch(Watch { saved, run, after, attached: Some(id.to_owned()), hello });
        Ok(())
    }

    fn status(&self, id: &str, run: &str) -> Result<(), Refusal> {
        let party = (self.host.party)()?;
        let mut store = lock(&self.store);
        let (_, run) = self.look(&mut store, run, &party)?;
        let background_until = store.consented(&run)?;
        drop(store);
        self.reply(line(Reply::Run {
            id,
            run: &run.id,
            conversation: &run.conversation,
            state: run.status.word(),
            reason: run.reason.as_deref(),
            code: run.code.as_deref(),
            seq: run.seq,
            prompt: &run.prompt,
            persist: run.persist,
            amendments: run.amendments,
            limits: store::bounds(&run.limits),
            deadline: run.deadline,
            background_until,
        }));
        Ok(())
    }

    fn usage(&self, id: &str, conversation: Option<&str>, run: Option<&str>) -> Result<(), Refusal> {
        let party = (self.host.party)()?;
        let mut store = lock(&self.store);
        let (saved, run) = match (conversation, run) {
            (_, Some(run)) => self.look(&mut store, run, &party).map(|(saved, run)| (saved, Some(run)))?,
            (conversation, None) => {
                let saved = store.find(conversation.unwrap_or_default(), &party.payer)?;
                self.settle(&mut store, &saved)?;
                (saved, None)
            }
        };
        let spent = store.spent(&saved, run.as_ref())?;
        drop(store);
        self.reply(line(Reply::Usage {
            id,
            conversation: &saved.id,
            run: run.as_ref().map(|run| &*run.id),
            auth: saved.party.auth.as_deref(),
            runs: spent.runs,
            requests: spent.requests,
            attempts: spent.attempts,
            checks: spent.checks,
            active_ms: spent.active,
            tokens: json!({"input": spent.input, "cached": spent.cached, "cache_written": spent.written,
                "output": spent.output, "reasoning": spent.reasoning}),
            unknown: json!({"requests": spent.unknown, "cached": spent.unknown_cached,
                "cache_written": spent.unknown_written, "reasoning": spent.unknown_reasoning}),
            unresolved: spent.unresolved,
            dollars: spent.is_priced.then(|| {
                let mut dollars = json!({"spent": price::bare(spent.cost), "reserved": price::bare(spent.reserved)});
                if spent.unpriced > 0 {
                    dollars["unpriced"] = spent.unpriced.into();
                }
                dollars
            }),
        }));
        Ok(())
    }

    /// Work on a question that has no answer, from the disk.
    fn provisional(&self, id: &str, run: &str) -> Result<(), Refusal> {
        let party = (self.host.party)()?;
        let mut store = lock(&self.store);
        let (saved, run) = self.look(&mut store, run, &party)?;
        let Drafted { draft, text, .. } = store.draft(&saved, Some(&run))?.ok_or("no_attempt")?;
        drop(store);
        let (attempt, complete) = (draft.attempt, draft.is_whole);
        self.reply(line(Reply::Provisional {
            id,
            run: &run.id,
            conversation: &saved.id,
            attempt,
            complete,
            text: &text,
        }));
        Ok(())
    }

    fn control(self: &Arc<Self>, id: &str, run: &str, act: &Act) -> Result<(), Refusal> {
        let request = act.request(run);
        loop {
            let active = self.active(run);
            let payer = match &active {
                // Whatever has happened to the key, this only ends what was begun here.
                Some(active) if *act == Act::Stop => active.payer.clone(),
                _ => (self.host.party)()?.payer,
            };
            let mut store = lock(&self.store);
            if self.active(run).is_some() != active.is_some() {
                // It has begun or ended in the meantime.
                continue;
            }
            if let Some(active) = &active
                && active.recorder.is_pending(id)
            {
                // It has been carried out before, and only that could not be kept.
                drop(store);
                self.confirm(active)?;
                continue;
            }
            if let Some((_, outcome)) = store.earlier(id, &request, &payer)? {
                let reason = store.run(run, &payer)?.reason.filter(|_| outcome == Status::Finished.word());
                drop(store);
                self.acknowledge(id, run, &outcome, reason.as_deref());
                return Ok(());
            }
            let found = store.run(run, &payer)?;
            let saved = store.find(&found.conversation, &payer)?;
            let receipt = |outcome: &str| Receipt { id: id.into(), request: request.clone(), outcome: outcome.into() };
            if let Some(active) = &active {
                if matches!(act, Act::Resume(_)) && active.control.is_over() {
                    // It waits by now, and only its worker has not left yet.
                    drop(store);
                    self.left(run);
                    continue;
                }
                if matches!(act, Act::Resume(_)) && active.control.grant().paused {
                    // There is nothing to resume before the current step has come to its end.
                    return Err("busy");
                }
                if matches!(act, Act::Resume(more) if *more != More::default()) {
                    // Whoever hears that it is active would take it that it has got more.
                    return Err("not_paused");
                }
                if let Act::Allow(_) | Act::Revoke = act {
                    let (outcome, time) = consent(act);
                    let until = store.consent(&found, time, &receipt(outcome))?;
                    active.control.consent(until.and_then(|until| active.recorder.moment(until)));
                    drop(store);
                    active.control.admitted();
                    self.acknowledge(id, run, outcome, None);
                    return Ok(());
                }
                drop(store);
                let outcome = match act {
                    Act::Stop => {
                        active.recorder.stop(&active.control);
                        "stopping"
                    }
                    Act::Pause => {
                        active.control.pause();
                        "pausing"
                    }
                    Act::Steer(text) if !active.recorder.amend(&active.control, text, Some(receipt("amended"))) => {
                        // It has ended in the meantime.
                        self.left(run);
                        continue;
                    }
                    Act::Steer(_) => "amended",
                    Act::SetPersist(on) => {
                        active.recorder.set_persist(&active.control, *on, &Limits::standard(true));
                        "active"
                    }
                    Act::Resume(_) | Act::Allow(_) | Act::Revoke => "active",
                };
                if !matches!(act, Act::Steer(_)) {
                    active.recorder.receive(receipt(outcome));
                }
                if self.confirm(active)? {
                    self.acknowledge(id, run, outcome, None);
                    return Ok(());
                }
                continue;
            }

            if let Act::Resume(more) = act {
                drop(store);
                return self.resume(id, &payer, run, more, &receipt);
            }
            let before = found;
            let held = self.own(&mut store, &saved)?;
            let found = store.run(run, &payer)?;
            // Its process has died, and it turns out that it was stopped before.
            if *act == Act::Stop && (before.status, found.status) == (Status::Active, Status::Finished) {
                self.ended(&saved, &before);
            }
            let outcome = match (act, found.status) {
                (Act::Steer(text), Status::Paused) => {
                    store.amend(&found, text, Some(&receipt("amended")))?;
                    "amended"
                }
                (Act::Steer(_), _) => return Err("not_active"),
                (Act::Stop, status) if status != Status::Finished => {
                    if let Some(held) = held.as_ref().filter(|_| status == Status::Paused) {
                        // If the store is busy, that still counts.
                        held.stop(found.key);
                    }
                    store.end(&found, &saved, Some(&receipt("finished")))?;
                    self.ended(&saved, &found);
                    "finished"
                }
                (Act::SetPersist(on), status) if status != Status::Finished => {
                    store.set_persist(&found, *on, &Limits::standard(true), Some(&receipt(status.word())))?;
                    status.word()
                }
                (Act::Allow(_) | Act::Revoke, status) if status != Status::Finished => {
                    let (outcome, time) = consent(act);
                    store.consent(&found, time, &receipt(outcome))?;
                    outcome
                }
                (_, status) => {
                    store.receive(&found, &receipt(status.word()))?;
                    status.word()
                }
            };
            let reason = store.run(run, &payer)?.reason.filter(|_| outcome == Status::Finished.word());
            drop(store);
            self.acknowledge(id, run, outcome, reason.as_deref());
            return Ok(());
        }
    }

    /// Keeps what a command has changed about a run. Returns false if that run has ended before, so it was too late.
    fn confirm(&self, active: &Active) -> Result<bool, Refusal> {
        match active.recorder.confirm(&active.control) {
            Err("superseded") => {
                self.left(&active.run);
                Ok(false)
            }
            result => result.map(|()| true),
        }
    }

    /// Goes on with a run that was paused or held.
    fn resume(
        self: &Arc<Self>,
        id: &str,
        payer: &str,
        run: &str,
        more: &More,
        receipt: &dyn Fn(&str) -> Receipt,
    ) -> Result<(), Refusal> {
        let is_free = self.idle();
        let mut store = lock(&self.store);
        let found = store.run(run, payer)?;
        let saved = store.find(&found.conversation, payer)?;
        let held = self.own(&mut store, &saved)?;
        let found = store.run(run, payer)?;
        if let Some((_, outcome)) = store.earlier(id, &receipt("").request, payer)? {
            // Another process has carried it out since anybody looked.
            let reason = found.reason.filter(|_| outcome == Status::Finished.word());
            drop(store);
            self.acknowledge(id, run, &outcome, reason.as_deref());
            return Ok(());
        }
        if held.is_none() && matches!(found.status, Status::Held | Status::Queued) {
            // This process still works on the question before it. Later the same command can do something.
            return Err("run_open");
        }
        let (Status::Paused | Status::Held, Some(held)) = (found.status, held) else {
            if *more != More::default() && found.status != Status::Finished {
                return Err("not_paused");
            }
            // There is nothing to resume, now or whenever this command comes again.
            let state = found.status.word();
            store.receive(&found, &receipt(state))?;
            drop(store);
            self.acknowledge(id, run, state, found.reason.as_deref().filter(|_| found.status == Status::Finished));
            return Ok(());
        };
        is_free?;
        if found.status == Status::Held && *more != More::default() {
            return Err("not_paused");
        }
        if store.unfinished(&saved)?.first().is_some_and(|first| first.id != found.id) {
            // The question before it comes first.
            return Err("run_open");
        }
        let party = (self.host.party)()?;
        if party.payer != payer {
            return Err("payer_changed");
        }
        let connection = self.connect(&party, Some(&saved.party))?;
        connection.allows(&found.limits)?;
        let tool = connection.checker.map(Checker::tool);
        let (receipt, state) = (receipt("active"), Status::Active.word());
        let watch = Watch { saved: saved.clone(), run: found.clone(), after: found.seq, attached: None, hello: None };
        let job = if found.status == Status::Paused {
            let reopened = store.extend(&found, &saved, tool, connection.effort, Some(&receipt), more)?;
            let Reopened { owned, conversation, work, limits, amendments, consent } = reopened;
            let mut run = found.clone();
            run.limits = limits;
            Job { saved, held, connection, conversation, run, owned, work, amendments, consent }
        } else {
            let consent = store.consented(&found)?;
            let mut conversation = store.history(&saved, tool)?;
            let work = Work::begin(&mut conversation, found.prompt.clone(), tool, found.persist);
            let owned = store.begin(&found, connection.effort, &conversation, &work, Some(&receipt))?;
            conversation.keep();
            let amendments = Vec::new();
            Job { saved, held, connection, conversation, run: found.clone(), owned, work, amendments, consent }
        };
        drop(store);
        self.launch(job);
        self.acknowledge(id, run, state, None);
        self.watch(watch);
        Ok(())
    }

    /// The run that this submission has led to, if the host has sent it before.
    fn submitted(&self, id: &str, request: &str, prompt: &str, party: &Party) -> Result<Option<Run>, Refusal> {
        let mut store = lock(&self.store);
        let Some(run) = store.submitted(id, &party.payer)? else { return Ok(None) };
        if run.request != request || run.prompt != prompt {
            return Err("conflict");
        }
        self.look(&mut store, &run.id, party).map(|(_, run)| Some(run))
    }

    /// Makes sure that this process works on nothing, and that it may begin with something.
    fn idle(&self) -> Result<(), Refusal> {
        self.finished();
        let state = lock(&self.state);
        match &state.active {
            _ if state.closing => Err("closing"),
            Some(_) => Err("busy"),
            None => Ok(()),
        }
    }

    /// Waits for the worker to leave a run whose end the host may have seen already.
    fn finished(&self) {
        let is_leaving = |state: &mut State| state.active.as_ref().is_some_and(|active| active.control.is_over());
        drop(self.changed.wait_while(lock(&self.state), is_leaving));
    }

    /// Waits for the worker to leave this run, which is about to happen.
    fn left(&self, run: &str) {
        let is_there = |state: &mut State| state.active.as_ref().is_some_and(|active| active.run == run);
        drop(self.changed.wait_while(lock(&self.state), is_there));
    }

    /// Keeps every other process from working on this conversation, and clears up if one has died over it. Nothing has to
    /// be kept if this process works on it anyway.
    fn own(&self, store: &mut Store, saved: &Saved) -> Result<Option<Arc<Held>>, Refusal> {
        if lock(&self.state).active.as_ref().is_some_and(|active| active.conversation == saved.id) {
            return Ok(None);
        }
        let held = store.hold(&saved.id)?;
        if let Some(run) = store.recover(saved, &held)? {
            self.ended(saved, &run);
        }
        Ok(Some(held))
    }

    /// The host is to hear that this run is over, unless its events are on their way anyway. Only while the store is
    /// locked, so that nobody has sent the end before.
    fn ended(&self, saved: &Saved, before: &Run) {
        let (saved, run, after) = (saved.clone(), before.clone(), before.seq);
        lock(&self.state).ended.push(Watch { saved, run, after, attached: None, hello: None });
        self.bell.ring();
    }

    /// Clears up if a process has died over this conversation. If one is alive, everything is as it should be.
    fn settle(&self, store: &mut Store, saved: &Saved) -> Result<(), Refusal> {
        if !store.unfinished(saved)?.iter().any(is_begun) {
            return Ok(());
        }
        match self.own(store, saved) {
            Ok(_) | Err("conversation_busy") => Ok(()),
            Err(refusal) => Err(refusal),
        }
    }

    /// Connects with whoever pays for this, and with nobody else.
    fn connect(&self, party: &Party, saved: Option<&Party>) -> Result<Connection, Refusal> {
        let connection = (self.host.open)(None, saved)?;
        let provider = saved.map_or(&party.provider, |saved| &saved.provider);
        match &connection.party {
            Some(other) if other.payer == party.payer && other.provider == *provider => Ok(connection),
            _ => Err("payer_changed"),
        }
    }

    /// Lets a worker do this. If there can be none, the run waits for a resume.
    fn launch(self: &Arc<Self>, job: Job) {
        let (desk, saved, active) = (self.clone(), job.saved.clone(), self.activate(&job));
        if std::thread::Builder::new().spawn(move || desk.work(job, active)).is_err() {
            lock(&self.state).active = None;
            let _ = self.settle(&mut lock(&self.store), &saved);
            self.changed.notify_all();
            self.bell.ring();
        }
    }

    fn activate(&self, job: &Job) -> Active {
        let recorder =
            Recorder::new(self.store.clone(), job.owned, &job.held, self.host.clock.clone(), self.bell.clone());
        let control = recorder.control(job.run.persist, &job.run.limits, job.amendments.clone());
        control.consent(job.consent.and_then(|until| recorder.moment(until)));
        let active = Active {
            run: job.run.id.clone(),
            conversation: job.saved.id.clone(),
            payer: job.saved.party.payer.clone(),
            control: Arc::new(control),
            recorder: Arc::new(recorder),
        };
        let mut state = lock(&self.state);
        active.control.leave_alone(state.is_absent);
        if state.closing {
            active.control.interrupt();
        }
        state.active = Some(active.clone());
        let is_stopped = state.stopping.contains(&active.run) || state.unstopped.contains(&active.run);
        drop(state);
        if is_stopped {
            // The clerk has not come to that yet, or it could not do it.
            active.recorder.stop(&active.control);
        }
        active
    }

    /// Works on a run, and then on the questions that are to follow it for as long as each is answered.
    fn work(&self, mut job: Job, mut active: Active) {
        loop {
            let is_answered = catch_unwind(AssertUnwindSafe(|| {
                let Job { connection, conversation, work, .. } = &mut job;
                let checker = connection.checker.map(|checker| checker as &dyn Checker);
                let (answerer, work) = ((&mut *connection.provider as _, checker), std::mem::take(work));
                let outcome = active.recorder.work(conversation, work, answerer, &active.control, &mut |_| {});
                let is_answer = matches!(outcome.reason, Reason::Answered | Reason::Supported | Reason::Unverified);
                is_answer && !outcome.is_lost
            }));
            let mut store = lock(&self.store);
            // Whoever stops or pauses this run holds what was to follow, up to this moment.
            let grant = active.control.grant();
            let goes_on = is_answered.unwrap_or(false) && !grant.stopped && !grant.paused;
            if goes_on && !lock(&self.state).closing && self.follow_up(&mut store, &mut job) {
                active = self.activate(&job);
                drop(store);
                self.bell.ring();
                self.changed.notify_all();
                continue;
            }
            // What was to follow is held. If the end of the run is not in the store, what was kept before decides. A stop
            // can come after a pause. The command that brings it is still to be carried out, and the host hears of that.
            let run = store.run(&job.run.id, &job.saved.party.payer);
            let _ = match run {
                Ok(run) if run.status == Status::Paused => store.hold_queue(&job.saved),
                _ => store.recover(&job.saved, &job.held).map(drop),
            };
            // Whoever comes next must find the conversation free.
            drop(job);
            lock(&self.state).active = None;
            drop(store);
            self.changed.notify_all();
            self.bell.ring();
            return;
        }
    }

    /// Begins with the next question in this conversation, if one was queued.
    fn follow_up(&self, store: &mut Store, job: &mut Job) -> bool {
        let runs = store.unfinished(&job.saved).unwrap_or_default();
        let Some(run) = runs.into_iter().next().filter(|run| run.status == Status::Queued) else { return false };
        let (mood, tool) = (job.conversation.mood, job.connection.checker.map(Checker::tool));
        let consent = store.consented(&run).unwrap_or_default();
        let work = Work::begin(&mut job.conversation, run.prompt.clone(), tool, run.persist);
        match store.begin(&run, job.connection.effort, &job.conversation, &work, None) {
            Ok(owned) => {
                job.conversation.keep();
                (job.run, job.owned, job.work, job.consent) = (run, owned, work, consent);
                job.amendments.clear();
                true
            }
            Err(_) => {
                job.conversation.revert(mood);
                false
            }
        }
    }

    /// Sends the events of a run. If they are on their way already, only an attach begins again.
    fn watch(&self, new: Watch) {
        let mut watches = lock(&self.watches);
        match watches.iter_mut().find(|watch| watch.run.id == new.run.id) {
            Some(watch) if new.hello.is_some() => {
                (watch.after, watch.attached, watch.hello) = (new.after, new.attached, new.hello);
            }
            Some(_) => {}
            None => watches.push(new),
        }
        drop(watches);
        self.bell.ring();
    }

    /// Sends events until the session is over. This only ever waits for the host, for news and for the disk.
    fn follow(&self) {
        let (never, mut heard, mut was_over) = (Cancel::default(), 0, false);
        loop {
            let is_done = lock(&self.state).is_done;
            let ended = std::mem::take(&mut lock(&self.state).ended);
            ended.into_iter().for_each(|watch| self.watch(watch));
            let (lines, is_elsewhere) = self.news();
            let is_quiet = lines.is_empty();
            for line in lines {
                if !self.outbox.text(line, &never) {
                    return;
                }
            }
            // Looking for news can have ended a run, so one look is not enough.
            let is_over = is_quiet && is_done;
            if is_over && was_over {
                lock(&self.store).close();
                return self.outbox.close();
            }
            was_over = is_over;
            if is_quiet && !is_done {
                heard = self.bell.wait(heard, if is_elsewhere { POLL } else { NEVER });
            }
        }
    }

    /// The next lines about every run that the host wants to see, and whether another process may add some.
    fn news(&self) -> (Vec<String>, bool) {
        let (mut lines, mut is_elsewhere) = (Vec::new(), false);
        lock(&self.watches).retain_mut(|watch| {
            lines.extend(watch.hello.take());
            let progress = lock(&self.store).progress(&watch.run);
            match progress {
                Ok((_, seq)) if seq > watch.after => {
                    if let Some(id) = &watch.attached
                        && let Err(code) = self.still(&watch.saved)
                    {
                        lines.push(line(Body::Error { id: Some(id), code, retryable: retryable(code) }));
                        return false;
                    }
                    if let Ok(more) = lock(&self.store).events(&watch.run, watch.after, FOLLOWED_BYTES) {
                        watch.after = more.last().map_or(watch.after, |last| last.seq);
                        lines.extend(
                            more.iter().map(|shown| format!("{{\"v\":{},{}\n", super::VERSION, &placed(shown)[1..])),
                        );
                    }
                    is_elsewhere = true;
                    true
                }
                // Everything has been sent, and nothing more comes before somebody asks for it.
                Ok((true, _)) | Err("unknown_run") => false,
                Ok((false, _)) => {
                    if self.active(&watch.run.id).is_none() {
                        is_elsewhere = true;
                        // Whoever worked on it may have died.
                        let _ = self.settle(&mut lock(&self.store), &watch.saved);
                    }
                    true
                }
                Err(_) => {
                    is_elsewhere = true;
                    true
                }
            }
        });
        (lines, is_elsewhere)
    }

    /// Makes sure that whoever pays now may see this conversation.
    fn still(&self, saved: &Saved) -> Result<(), Refusal> {
        if (self.host.party)()?.payer == saved.party.payer { Ok(()) } else { Err("payer_changed") }
    }
}

fn consent(act: &Act) -> (&'static str, Option<Duration>) {
    match act {
        Act::Allow(time) => ("allowed", Some(*time)),
        _ => ("revoked", None),
    }
}
