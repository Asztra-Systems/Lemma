//! Conversations that outlive the session, for hosts that ask for them.
//!
//! The reader of the session only stops runs. Everything else it hands to the clerk, so it never waits for the disk. The
//! clerk carries out one command after the other, a worker does the run, and the follower sends what has been kept.
//! Nothing that has happened in a run reaches the host in any other way, so it has seen nothing that a new process would
//! not know. Only what a run wants from its host right now goes past all that, see [`super::hands`].

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::hands::Hands;
use super::{Body, Bounds, Host, Outbox, limits, line, retryable};
use crate::cancel::{Cancel, lock};
use crate::connect::{Auth, Connection, Pick};
use crate::engine::{Control, Conversation, Limits, Mode, Tools, Work};
use crate::price;
use crate::provider::{EFFORTS, Vendor};
use crate::record::{Bell, Recorder};
use crate::store::{
    self, Drafted, Held, More, Owned, Party, Place, Question, Receipt, Refusal, Reopened, Run, Saved, Shown, Spent,
    Status, Store,
};
use crate::turn::Reason;
use crate::web::{Citation, Counts, Source, Web};
use crate::workspace::{self, Permission, Scope, Shared, Workspace};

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
        wish: Wish,
    },
    Queue {
        conversation: String,
        prompt: String,
        persist: bool,
        limits: Option<Bounds>,
        web: Option<Web>,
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
        workspace: Option<Scope>,
        web: Option<Web>,
    },
    /// From now on this run looks nothing up any more, and neither does what follows it.
    RevokeWeb {
        run: String,
    },
    /// Everything that was looked up for a conversation.
    Sources {
        conversation: String,
    },
    /// Somebody has seen what a model wants to do. The run goes on either way.
    Decide {
        run: String,
        approval: String,
        is_approved: bool,
        is_trusted: bool,
    },
    SetPermission {
        run: String,
        permission: Permission,
        is_trusted: bool,
    },
    /// What has become of a request to the host.
    Result {
        run: String,
        operation: String,
        outcome: String,
        code: Option<String>,
        result: Option<Box<RawValue>>,
    },
    Models,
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
    model: Option<String>,
    effort: Option<String>,
    workspace: Option<Scope>,
    permission: Option<Permission>,
    approval: Option<String>,
    operation: Option<String>,
    outcome: Option<String>,
    code: Option<String>,
    result: Option<Box<RawValue>>,
    payer: Option<String>,
    trusted: Option<bool>,
    web: Option<Web>,
}

/// What else a host can ask for with a question. Whatever is missing leaves that open.
#[derive(Default, PartialEq, Serialize)]
struct Wish {
    model: Option<String>,
    effort: Option<String>,
    workspace: Option<Scope>,
    /// The only one who may pay, even if somebody else has paid for this conversation so far.
    #[serde(skip_serializing_if = "Option::is_none")]
    payer: Option<String>,
    /// How far the model may look around in public. Then nothing of the conversation is a secret of the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    web: Option<Web>,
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
                wish: Wish {
                    model: fields.model.take(),
                    effort: fields.effort.take(),
                    workspace: fields.workspace.take(),
                    payer: fields.payer.take(),
                    web: fields.web.take().filter(|web| web.is_on()),
                },
            },
            "queue" => Self::Queue {
                conversation: conversation.take().ok_or(NEEDED)?,
                prompt: prompt.take().ok_or(NEEDED)?,
                persist: persist.take().unwrap_or_default(),
                limits: limits.take(),
                web: fields.web.take().filter(|web| web.is_on()),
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
            "resume" => Self::Resume {
                run: run.take().ok_or(NEEDED)?,
                limits: limits.take(),
                workspace: fields.workspace.take(),
                web: fields.web.take().filter(|web| web.is_on()),
            },
            "revoke_web" => Self::RevokeWeb { run: run.take().ok_or(NEEDED)? },
            "sources" => Self::Sources { conversation: conversation.take().ok_or(NEEDED)? },
            op @ ("approve" | "reject") => Self::Decide {
                run: run.take().ok_or(NEEDED)?,
                approval: fields.approval.take().ok_or(NEEDED)?,
                is_approved: op == "approve",
                is_trusted: fields.trusted.take().unwrap_or_default(),
            },
            "set_permission" => Self::SetPermission {
                run: run.take().ok_or(NEEDED)?,
                permission: fields.permission.take().ok_or(NEEDED)?,
                is_trusted: fields.trusted.take().unwrap_or_default(),
            },
            "result" => Self::Result {
                run: run.take().ok_or(NEEDED)?,
                operation: fields.operation.take().ok_or(NEEDED)?,
                outcome: fields.outcome.take().ok_or(NEEDED)?,
                code: fields.code.take(),
                result: fields.result.take(),
            },
            "models" => Self::Models,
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
            model: None,
            effort: None,
            workspace: None,
            permission: None,
            approval: None,
            operation: None,
            outcome: None,
            code: None,
            result: None,
            payer: None,
            trusted: None,
            web: None,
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
    Resume(More, How),
    /// The last word is whether the user trusts the project.
    SetPermission(Permission, bool),
    Steer(String),
    SetPersist(bool),
    Allow(Duration),
    Revoke,
    RevokeWeb,
}

/// On what terms a run goes on.
#[derive(Debug, Default, PartialEq)]
enum How {
    /// As one that no host works for.
    #[default]
    Alone,
    In(Scope),
    /// Without a project, but with the web.
    Looking(Web),
    /// With what somebody has decided about this approval, and whether the user trusts the project.
    Decided(String, bool, bool),
}

impl Act {
    /// The same for the same command, whoever sends it and whenever.
    fn request(&self, run: &str) -> String {
        match self {
            Self::Stop => json!(["stop", run]),
            Self::Pause => json!(["pause", run]),
            Self::Resume(_, How::Decided(approval, is_approved, is_trusted)) => {
                let word = if *is_approved { "approve" } else { "reject" };
                if *is_trusted { json!([word, run, approval, "trusted"]) } else { json!([word, run, approval]) }
            }
            Self::Resume(more, How::Alone) if *more == More::default() => json!(["resume", run]),
            Self::Resume(More { requests, time, cost }, how) => {
                let mut request = json!(["resume", run, requests, time.map(|time| time.as_secs()), cost]);
                if let Value::Array(request) = &mut request {
                    match how {
                        How::In(scope) => request.push(json!(scope)),
                        How::Looking(web) => request.push(json!({"web": web})),
                        How::Alone | How::Decided(..) => {}
                    }
                }
                request
            }
            Self::SetPermission(permission, false) => json!(["set_permission", run, permission]),
            Self::SetPermission(permission, true) => json!(["set_permission", run, permission, "trusted"]),
            Self::Steer(text) => json!(["steer", run, text]),
            Self::SetPersist(on) => json!(["set_persist", run, on]),
            Self::Allow(time) => json!(["allow_background", run, time.as_secs()]),
            Self::Revoke => json!(["revoke_background", run]),
            Self::RevokeWeb => json!(["revoke_web", run]),
        }
        .to_string()
    }
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Reply<'a> {
    List {
        id: &'a str,
        /// Who would pay for something new. Missing if there is no key.
        #[serde(skip_serializing_if = "Option::is_none")]
        payer: Option<String>,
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
    /// What a provider has said about where a model has looked. Nobody has compared it with what the answers make of it.
    Sources {
        id: &'a str,
        conversation: &'a str,
        looked: Counts,
        queries: Vec<&'a String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        queries_left_out: Option<usize>,
        /// How often a text cites something without an address that a person could be sent to.
        #[serde(skip_serializing_if = "Option::is_none")]
        unlisted: Option<usize>,
        sources: Vec<Value>,
        /// How many there are besides these.
        #[serde(skip_serializing_if = "Option::is_none")]
        left_out: Option<usize>,
    },
    /// What Lemma knows about the models of this provider. Whether a key can use them shows once it does.
    Models { id: &'a str, models: Vec<Value> },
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
        payer: &'a str,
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
        /// How often a provider has looked around in public, if it has.
        #[serde(skip_serializing_if = "Option::is_none")]
        web: Option<Counts>,
        /// How many requests this leaves out, because nobody knows theirs.
        #[serde(skip_serializing_if = "Option::is_none")]
        unknown_web: Option<i64>,
        /// Who has paid for what of this, in the order in which they began.
        payers: Vec<Share<'a>>,
    },
}

#[derive(Serialize)]
struct Share<'a> {
    payer: &'a str,
    runs: i64,
    requests: i64,
    unresolved: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    dollars: Option<Value>,
}

#[derive(Serialize)]
struct Listed<'a> {
    id: &'a str,
    title: &'a str,
    model: &'a str,
    updated: i64,
    revision: i64,
    /// Who has paid for its last question. Anybody else has to be named to go on with it.
    payer: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<&'a str>,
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
fn request(
    op: &str,
    conversation: Option<&str>,
    persist: bool,
    auth: Option<&str>,
    limits: Limits,
    wish: &Wish,
) -> String {
    let time = limits.time.map(|time| time.as_millis() as u64);
    // What was asked before there was such a limit or such a wish still looks the same.
    let mut request =
        vec![json!(op), json!(conversation), json!(persist), json!(auth), json!(limits.requests), json!(time)];
    let is_plain = *wish == Wish::default();
    if limits.cost.is_some() || !is_plain {
        request.push(json!(limits.cost));
    }
    if !is_plain {
        request.push(json!(wish));
    }
    Value::Array(request).to_string()
}

/// What something has cost, for programs. Missing if there are no prices.
fn dollars(spent: &Spent) -> Option<Value> {
    spent.is_priced.then(|| {
        let mut dollars = json!({"spent": price::bare(spent.cost), "reserved": price::bare(spent.reserved)});
        if spent.unpriced > 0 {
            dollars["unpriced"] = spent.unpriced.into();
        }
        dollars
    })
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
    /// Whose models answer here. A conversation with another one is nothing for this host.
    provider: &'static str,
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
    capabilities: Arc<[&'static str]>,
    /// How many requests without effects the host has got.
    numbers: Arc<AtomicU64>,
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
    control: Arc<Control>,
    recorder: Arc<Recorder>,
    hands: Option<Arc<Hands>>,
}

impl Active {
    /// Somebody has changed what holds for it. What it is about to ask of the host has to hear of that.
    fn look_again(&self) {
        if let Some(hands) = &self.hands {
            hands.hold(&self.control);
        }
    }
}

/// A run whose events the host wants, and the last one that is on its way.
struct Watch {
    saved: Saved,
    run: Run,
    after: i64,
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
    /// What its host does for it.
    hands: Option<Arc<Hands>>,
    /// How far its model may look around in public.
    web: Web,
}

/// What a question that was saved earlier has asked for. One that says nothing about it does not get it.
fn wanted(run: &Run) -> Web {
    let request = serde_json::from_str::<Value>(&run.request).unwrap_or_default();
    let wish = request.as_array().and_then(|request| request.last()).and_then(|wish| wish["web"].as_str());
    wish.and_then(Web::named).unwrap_or_default()
}

/// The most sources that one reply names, and the most places in answers for each of them.
const SOURCES: usize = 500;
const CITATIONS: usize = 100;

/// Whether something is going on, or will without anybody doing anything about it.
fn is_begun(run: &Run) -> bool {
    matches!(run.status, Status::Active | Status::Queued)
}

impl Desk {
    pub(super) fn open(
        host: Arc<Host>,
        outbox: Arc<Outbox>,
        store: Store,
        capabilities: Arc<[&'static str]>,
    ) -> io::Result<Arc<Self>> {
        let (send, commands) = sync_channel(COMMANDS);
        let desk = Arc::new(Self {
            recovers: store.recovers(),
            provider: host.vendor.map_or("demo", |vendor| vendor.facts().word),
            host,
            outbox,
            store: Arc::new(Mutex::new(store)),
            state: Mutex::default(),
            changed: Condvar::new(),
            watches: Mutex::default(),
            bell: Arc::default(),
            clerk: Mutex::new(Some(send)),
            capabilities,
            numbers: Arc::default(),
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
        // To a host that has not asked for them, these are as unknown as they always were.
        let needed = match op {
            Some("models") => Some("models"),
            Some("sources" | "revoke_web") => Some("web"),
            Some("result" | "set_permission") => Some("workspace"),
            Some("approve" | "reject") => Some("approvals"),
            _ => None,
        };
        if needed.is_some_and(|needed| !self.can(needed)) {
            return Err("unsupported_operation");
        }
        let command = Command::read(op, text)?;
        if let Command::Result { run, operation, outcome, code, result } = &command {
            // The clerk may be waiting for the work that waits for this.
            let hands = self.active(run).and_then(|active| active.hands).ok_or("unknown_operation")?;
            hands.answer(operation, outcome, code.as_deref(), result.as_deref())?;
            self.reply(line(Body::Ack { id, run: Some(run), state: "received", reason: None }));
            return Ok(());
        }
        let stopping = command.stops().map(str::to_owned);
        if let Command::Resume { run, .. } | Command::Decide { run, .. } = &command {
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
        let active = state.active.clone();
        drop(state);
        if let Some(active) = active {
            active.control.interrupt();
            if let Some(hands) = active.hands {
                hands.leave();
            }
        }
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
            Command::Start { prompt, persist, auth, limits: bounds, conversation, wish } => {
                let limits = limits(persist, bounds).ok_or("invalid_request")?;
                self.start(id, &prompt, persist, auth.as_deref(), limits, conversation.as_deref(), &wish)
            }
            Command::Queue { conversation, prompt, persist, limits: bounds, web } => {
                let limits = limits(persist, bounds).ok_or("invalid_request")?;
                self.queue(id, &conversation, &prompt, persist, limits, web)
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
            Command::Resume { run, limits, workspace, web } => {
                let how = match (workspace, web) {
                    (Some(_), Some(_)) => return Err("web_sealed"),
                    (Some(scope), None) => How::In(scope),
                    (None, Some(web)) => How::Looking(web),
                    (None, None) => How::Alone,
                };
                self.control(id, &run, &Act::Resume(more(limits).ok_or("invalid_request")?, how))
            }
            Command::Decide { run, approval, is_approved, is_trusted } => {
                let how = How::Decided(approval, is_approved, is_trusted);
                self.control(id, &run, &Act::Resume(More::default(), how))
            }
            Command::SetPermission { run, permission, is_trusted } => {
                self.control(id, &run, &Act::SetPermission(permission, is_trusted))
            }
            // The reader has done that.
            Command::Result { .. } => Err("internal"),
            Command::Models => self.models(id),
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
            Command::RevokeWeb { run } => self.control(id, &run, &Act::RevokeWeb),
            Command::Sources { conversation } => self.sources(id, &conversation),
            Command::Presence { present } => {
                let mut state = lock(&self.state);
                state.is_absent = !present;
                let active = state.active.clone();
                if let Some(active) = &active {
                    active.control.leave_alone(!present);
                }
                drop(state);
                if let Some(active) = active {
                    active.look_again();
                    active.control.admitted();
                }
                let state = if present { "present" } else { "absent" };
                self.reply(line(Body::Ack { id, run: None, state, reason: None }));
                Ok(())
            }
        }
    }

    /// Finds a conversation of this host. Whoever may use its profile may read all of them, whichever key has paid.
    fn find(&self, store: &Store, conversation: &str) -> Result<Saved, Refusal> {
        let saved = store.find(conversation)?;
        if saved.party.provider == self.provider { Ok(saved) } else { Err("payer_changed") }
    }

    /// The method that pays, if this host may name it.
    fn method<'a>(&'a self, auth: Option<&'a str>) -> Result<Option<&'a str>, Refusal> {
        match auth {
            Some(auth) if !self.host.auth_methods.contains(&auth) => Err("auth_not_allowed"),
            Some(auth) => Ok(Some(auth)),
            None => Ok(self.host.auth_methods.first().copied()),
        }
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities.contains(&capability)
    }

    /// Whether anybody can answer for this permission.
    fn permits(&self, permission: Permission) -> Result<(), Refusal> {
        if permission == Permission::Ask && !self.can("approvals") { Err("capability_missing") } else { Ok(()) }
    }

    /// Whether a question can look around like that in this conversation. Nobody gets less without hearing of it.
    fn searches(&self, connection: &Connection, web: Web, limits: &Limits, is_sealed: bool) -> Result<(), Refusal> {
        if web.is_on() && is_sealed { Err("web_sealed") } else { connection.searches(web, Mode::Usual, limits) }
    }

    /// Whether this host can let a model work there.
    fn admits(&self, scope: &Scope) -> Result<(), Refusal> {
        // To a host that has not asked for it, this is a field that does not belong here.
        if !scope.is_valid() || !self.can("workspace") {
            return Err("invalid_request");
        }
        // Whoever leaves that open has not said that anything may change.
        if !scope.is_backed() {
            return Err("trust_required");
        }
        self.permits(scope.permission)
    }

    /// What the model knows of this project from earlier questions. Without a list of changes nobody can say whether it
    /// still holds, so then it hears that it has to read again.
    fn known(&self, store: &Store, saved: &Saved, scope: &Scope) -> Result<Option<Workspace>, Refusal> {
        let mut known = store.workspace(saved, Some(&scope.project))?;
        if !self.can("changes") {
            known.iter_mut().for_each(Workspace::doubt);
        }
        Ok(known)
    }

    /// Puts a question into the history, with everything that the model can ask for there.
    fn begin(
        &self,
        history: &mut Conversation,
        prompt: &str,
        persist: bool,
        connection: &Connection,
        workspace: Option<Workspace>,
        (payer, web): (&str, Web),
    ) -> Work {
        let served = workspace.as_ref().map(|workspace| workspace.tools(&self.capabilities)).unwrap_or_default();
        let tools = connection.tools().into_iter().chain(served);
        let mut work = Work::begin(history, prompt.to_owned(), tools, persist);
        work.workspace = workspace.map(Shared::new);
        history.mood.sealed |= !web.is_on();
        work.payer = Some(payer.to_owned());
        work
    }

    fn hands(&self, run: &str, connection: &Connection, workspace: Shared) -> Arc<Hands> {
        let own = connection.checker.map(|checker| checker as &dyn Tools);
        Hands::new(run, self.capabilities.clone(), own, workspace, self.outbox.clone(), self.numbers.clone())
    }

    fn models(&self, id: &str) -> Result<(), Refusal> {
        let show = |vendor: Vendor| {
            let facts = vendor.facts();
            let show = move |(model, name): &(&str, &str)| {
                let traits = (facts.traits)(model);
                let efforts: Vec<_> =
                    EFFORTS.iter().map(|(effort, _)| effort).filter(|one| traits.accepts(one)).collect();
                let mut model = json!({"model": model, "name": name, "efforts": efforts, "persist": traits.tools});
                if self.can("web") {
                    let modes = [("live", Web::Live), ("cached", Web::Cached)];
                    let modes = modes.into_iter().filter(|(_, web)| vendor.searches(*web, &traits));
                    model["web"] = modes.map(|(word, _)| word).collect();
                }
                model
            };
            facts.models.iter().map(show).collect()
        };
        let demo = || vec![json!({"model": "demo", "name": "Demo", "efforts": [], "persist": true})];
        let models = self.host.vendor.map_or_else(demo, show);
        self.reply(line(Reply::Models { id, models }));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        self: &Arc<Self>,
        id: &str,
        prompt: &str,
        persist: bool,
        auth: Option<&str>,
        limits: Limits,
        conversation: Option<&str>,
        wish: &Wish,
    ) -> Result<(), Refusal> {
        if prompt.trim().is_empty() {
            return Err("invalid_request");
        }
        let auth = self.method(auth)?;
        let request = request("start", conversation, persist, auth, limits, wish);
        let accepted = |run: &str, conversation: &str, state, reason| {
            let conversation = Some(conversation);
            self.reply(line(Body::Accepted { id, run, conversation, seq: 1, auth, state, reason }));
        };
        if let Some(run) = self.submitted(id, &request, prompt)? {
            accepted(&run.id, &run.conversation, Some(run.status.word()), run.reason.as_deref());
            return Ok(());
        }
        // Whoever has lost the answer hears of it above, even in a session that offers less by now.
        if (wish.model.is_some() || wish.effort.is_some()) && !self.can("models") {
            return Err("invalid_request");
        }
        wish.workspace.as_ref().map_or(Ok(()), |scope| self.admits(scope))?;
        if wish.web.is_some() && !self.can("web") {
            return Err("invalid_request");
        }
        let web = wish.web.unwrap_or_default();
        if web.is_on() && wish.workspace.is_some() {
            // Whatever a model reads in a project could get into what it searches for.
            return Err("web_sealed");
        }
        let party = (self.host.party)()?;
        if wish.payer.as_ref().is_some_and(|payer| *payer != party.payer) {
            // Somebody has agreed to another key than the one that is there now.
            return Err("payer_changed");
        }
        self.idle()?;
        let question = Question { submission: id, request: &request, prompt, persist, limits };
        let mut store = lock(&self.store);
        let (saved, held, mut history, connection);
        match conversation {
            Some(conversation) => {
                let found = self.find(&store, conversation)?;
                let is_other = found.party.payer != party.payer;
                if is_other && wish.payer.is_none() {
                    return Err("payer_changed");
                }
                held = self.own(&mut store, &found)?;
                if !store.unfinished(&found)?.is_empty() {
                    return Err("run_open");
                }
                // Without a word about it, everything goes on as before.
                let effort = wish.effort.as_deref().or(found.effort.as_deref());
                connection = self.connect(&party, Some(&found.party), wish.model.as_deref(), effort)?;
                history = store.history(&found, connection.tools())?;
                if is_other {
                    // What a provider has sealed for one account is nothing for another one. The next request begins a
                    // new window with nothing but words.
                    history.frame.spoil(history.last());
                }
                saved = Some(found);
            }
            None => {
                connection = self.connect(&party, None, wish.model.as_deref(), wish.effort.as_deref())?;
                (saved, history) = (None, Conversation::default());
                held = None;
            }
        }
        if persist && !connection.traits.tools {
            return Err("persist_unsupported");
        }
        connection.allows(&limits)?;
        self.searches(&connection, web, &limits, history.mood.sealed)?;
        let before = match (&saved, &wish.workspace) {
            (Some(saved), Some(scope)) => self.known(&store, saved, scope)?,
            _ => None,
        };
        // What the model has read somewhere else is still in the conversation, and nobody looks there now.
        let last = saved.as_ref().map(|saved| store.workspace(saved, None)).transpose()?.flatten();
        let is_here = |last: &Workspace| wish.workspace.as_ref().is_some_and(|scope| scope.project == last.project);
        let has_left = last.is_some_and(|last| last.has_read() && !is_here(&last));
        let workspace = wish.workspace.as_ref().map(|scope| Workspace::after(scope, before));
        let work = self.begin(&mut history, prompt, persist, &connection, workspace, (&party.payer, web));
        if has_left {
            history.note(workspace::ELSEWHERE);
        }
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
        let watch = Watch { saved: saved.clone(), run: run.clone(), after: 1, hello: None };
        let amendments = Vec::new();
        let hands = work.workspace.clone().map(|workspace| self.hands(&run.id, &connection, workspace));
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
            hands,
            web,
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
        web: Option<Web>,
    ) -> Result<(), Refusal> {
        if prompt.trim().is_empty() {
            return Err("invalid_request");
        }
        let request = request("queue", Some(conversation), persist, None, limits, &Wish { web, ..Wish::default() });
        if let Some(run) = self.submitted(id, &request, prompt)? {
            self.acknowledge(id, &run.id, run.status.word(), run.reason.as_deref());
            return Ok(());
        }
        if web.is_some() && !self.can("web") {
            return Err("invalid_request");
        }
        let party = (self.host.party)()?;
        let question = Question { submission: id, request: &request, prompt, persist, limits };
        let mut store = lock(&self.store);
        let saved = self.find(&store, conversation)?;
        if saved.party.payer != party.payer {
            return Err("payer_changed");
        }
        if limits.cost.is_some() {
            // The first request would only find out later that nobody can keep to this.
            let vendor = Vendor::named(&saved.party.provider).ok_or("cost_unsupported")?;
            Auth::ApiKey(vendor).tariff(&saved.party.model)?;
        }
        let held = self.own(&mut store, &saved)?;
        // The worker looks for queued questions under the same lock before it leaves.
        let runs = store.unfinished(&saved)?;
        if let Some(web) = web {
            let vendor = Vendor::named(&saved.party.provider);
            let is_able = |vendor: Vendor| vendor.searches(web, &(vendor.facts().traits)(&saved.party.model));
            if !vendor.is_some_and(is_able) {
                let has_other = vendor
                    .is_some_and(|vendor| vendor.searches(Web::Live, &(vendor.facts().traits)(&saved.party.model)));
                return Err(if has_other { "web_not_cached" } else { "web_unsupported" });
            }
            if limits.cost.is_some() {
                return Err("web_uncapped");
            }
            // By then it knows what every question before it has said.
            if store.is_sealed(&saved)? || !runs.iter().all(|run| wanted(run).is_on()) {
                return Err("web_sealed");
            }
        }
        // What is held comes first, and only a resume sends that.
        let follows = runs.iter().any(is_begun) && runs.iter().all(|run| run.status != Status::Held);
        let status = if follows { Status::Queued } else { Status::Held };
        let run = store.queue(&saved, &question, status)?;
        let run = store.run(&run)?;
        drop((held, store));
        self.acknowledge(id, &run.id, status.word(), None);
        self.watch(Watch { saved, run, after: 0, hello: None });
        Ok(())
    }

    fn list(&self, id: &str, before: Option<&str>, limit: Option<u32>) -> Result<(), Refusal> {
        let limit = limit.unwrap_or(LISTED);
        if !(1..=MOST_LISTED).contains(&limit) {
            return Err("invalid_request");
        }
        // Nobody needs a key to look.
        let payer = (self.host.party)().ok().map(|party| party.payer);
        let store = lock(&self.store);
        if let Some(before) = before {
            self.find(&store, before)?;
        }
        let list = store.list(Some(self.provider), before, limit + 1)?;
        drop(store);
        let more = list.len() > limit as usize;
        let show = |saved| {
            let Saved { id, title, updated, revision, party, project, .. }: &Saved = saved;
            let (updated, revision, project) = (*updated, *revision, project.as_deref());
            Listed { id, title, model: &party.model, updated, revision, payer: &party.payer, project }
        };
        let conversations = list.iter().take(limit as usize).map(show).collect();
        self.reply(line(Reply::List { id, payer, conversations, more }));
        Ok(())
    }

    fn history(&self, id: &str, conversation: &str, before: Option<Cursor>, limit: Option<u32>) -> Result<(), Refusal> {
        let limit = limit.unwrap_or(EVENTS);
        if !(1..=MOST_EVENTS).contains(&limit) {
            return Err("invalid_request");
        }
        let mut store = lock(&self.store);
        let saved = self.find(&store, conversation)?;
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
    fn look(&self, store: &mut Store, run: &str) -> Result<(Saved, Run), Refusal> {
        let saved = self.find(store, &store.run(run)?.conversation)?;
        self.settle(store, &saved)?;
        Ok((saved, store.run(run)?))
    }

    fn attach(&self, id: &str, run: &str, after: u64) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (saved, run) = self.look(&mut store, run)?;
        drop(store);
        let after = i64::try_from(after).ok().filter(|after| *after <= run.seq).ok_or("invalid_cursor")?;
        let (state, seq) = (run.status.word(), run.seq);
        // This goes the way of the events, so everything that comes after it is what this command has asked for.
        let hello = Some(line(Reply::Attached { id, run: &run.id, conversation: &saved.id, state, seq }));
        self.watch(Watch { saved, run, after, hello });
        Ok(())
    }

    fn status(&self, id: &str, run: &str) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (_, run) = self.look(&mut store, run)?;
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
            payer: &run.payer,
        }));
        Ok(())
    }

    fn usage(&self, id: &str, conversation: Option<&str>, run: Option<&str>) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (saved, run) = match (conversation, run) {
            (_, Some(run)) => self.look(&mut store, run).map(|(saved, run)| (saved, Some(run)))?,
            (conversation, None) => {
                let saved = self.find(&store, conversation.unwrap_or_default())?;
                self.settle(&mut store, &saved)?;
                (saved, None)
            }
        };
        let spent = store.spent(&saved, run.as_ref())?;
        let shares = match &run {
            Some(run) => vec![(run.payer.clone(), spent)],
            None => store.shares(&saved)?,
        };
        drop(store);
        let share = |(payer, spent)| {
            let Spent { runs, requests, unresolved, .. }: &Spent = spent;
            Share { payer, runs: *runs, requests: *requests, unresolved: *unresolved, dollars: dollars(spent) }
        };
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
            unknown_web: Some(spent.unknown_looks).filter(|looks| self.can("web") && *looks > 0),
            unresolved: spent.unresolved,
            dollars: dollars(&spent),
            web: Some(spent.looked).filter(|looked| self.can("web") && looked.is_any()),
            payers: shares.iter().map(|(payer, spent)| share((payer, spent))).collect(),
        }));
        Ok(())
    }

    /// Where the models of a conversation have looked, from the disk.
    fn sources(&self, id: &str, conversation: &str) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let saved = self.find(&store, conversation)?;
        self.settle(&mut store, &saved)?;
        let (research, lookups) = store.research(&saved)?;
        drop(store);
        let is_cited = |source: &&Source| !source.citations.is_empty();
        let (cited, others): (Vec<_>, Vec<_>) = research.sources.iter().partition(is_cited);
        let show = |source: &Source| {
            let place = |item: u64| lookups.get(&item).map(|lookup| (&*lookup.run, lookup.request));
            let cite = |citation: &Citation| {
                let Citation { item, part, url, start, end, pages } = citation;
                let (run, request) = place(*item).unzip();
                json!({"run": run, "request": request, "part": part, "url": url, "start": start, "end": end, "pages": pages})
            };
            let (run, request) = place(source.item).unzip();
            let citations: Vec<_> = source.citations.iter().take(CITATIONS).map(cite).collect();
            json!({
                "title": source.title(), "arxiv": source.arxiv, "doi": source.doi,
                "run": run, "request": request, "time": lookups.get(&source.item).map(|lookup| lookup.time),
                "forms": source.forms, "citations": citations,
                "citations_left_out": source.citations.len().saturating_sub(CITATIONS),
                // Only a person or a check of its own could say so, and neither has.
                "examined": null, "verified": null,
            })
        };
        // The latest searches and the first sources, as far as a host can take them at once.
        let (mut left, fits) = (PAGE_BYTES, |left: &mut usize, length: usize| {
            *left = left.saturating_sub(length);
            *left > 0
        });
        let queries = research.queries.iter().rev().take(SOURCES).take_while(|query| fits(&mut left, query.len()));
        let queries: Vec<&String> = queries.collect();
        let mut left = PAGE_BYTES;
        let sources = cited.into_iter().chain(others).take(SOURCES).map(show);
        let sources: Vec<_> = sources.take_while(|source| fits(&mut left, source.to_string().len())).collect();
        let some = |number: usize| Some(number).filter(|number| *number > 0);
        self.reply(line(Reply::Sources {
            id,
            conversation: &saved.id,
            looked: research.counts,
            left_out: some(research.sources.len() - sources.len()),
            queries_left_out: some(research.queries.len() - queries.len()),
            unlisted: some(research.unlisted.len()),
            queries: queries.into_iter().rev().collect(),
            sources,
        }));
        Ok(())
    }

    /// Work on a question that has no answer, from the disk.
    fn provisional(&self, id: &str, run: &str) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (saved, run) = self.look(&mut store, run)?;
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
            // Whatever has happened to the key, these spend nothing and allow nothing more.
            let is_free = match act {
                Act::Stop | Act::Pause | Act::Revoke | Act::RevokeWeb => true,
                Act::SetPermission(permission, _) => {
                    let hands = active.as_ref().and_then(|active| active.hands.as_ref());
                    hands.is_none_or(|hands| *permission >= hands.workspace.get().permission())
                }
                _ => false,
            };
            let party = (!is_free).then(|| (self.host.party)());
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
            let found = store.run(run)?;
            let saved = self.find(&store, &found.conversation)?;
            if let Some((_, outcome)) = store.earlier(id, &request)? {
                let reason = found.reason.filter(|_| outcome == Status::Finished.word());
                drop(store);
                if let (Act::SetPermission(permission, _), Some(hands)) = (act, active.and_then(|active| active.hands))
                {
                    // Another process can have heard it, and nobody has said it here. Then it only counts if it allows less,
                    // and never if nobody here could agree to anything.
                    let is_less = *permission > hands.workspace.get().permission() && self.permits(*permission).is_ok();
                    is_less.then(|| hands.allow(*permission));
                    let mut workspace = hands.workspace.get();
                    if workspace.permission() == *permission {
                        // What could not be kept at first has been by now.
                        workspace.settle();
                    }
                }
                self.acknowledge(id, run, &outcome, reason.as_deref());
                return Ok(());
            }
            // Whoever has lost the reply hears of it above, even in a session that offers less by now.
            match act {
                Act::Resume(more, _) if *more != More::default() && !self.recovers => return Err("invalid_request"),
                Act::SetPermission(permission, _) => self.permits(*permission)?,
                _ => {}
            }
            if party.transpose()?.is_some_and(|party| party.payer != found.payer) {
                return Err("payer_changed");
            }
            let receipt = |outcome: &str| Receipt { id: id.into(), request: request.clone(), outcome: outcome.into() };
            if let Some(active) = &active {
                if matches!(act, Act::Resume(..)) && active.control.is_over() {
                    // It waits by now, and only its worker has not left yet.
                    drop(store);
                    self.left(run);
                    continue;
                }
                if matches!(act, Act::Resume(..)) && active.control.grant().paused {
                    // There is nothing to resume before the current step has come to its end.
                    return Err("busy");
                }
                if matches!(act, Act::Resume(_, How::Decided(..))) {
                    return Err("approval_outdated");
                }
                if matches!(act, Act::Resume(more, how) if *more != More::default() || *how != How::Alone) {
                    // Whoever hears that it is active would take it that it has got more.
                    return Err("not_paused");
                }
                if let Act::Allow(_) | Act::Revoke = act {
                    let (outcome, time) = consent(act);
                    let until = store.consent(&found, time, &receipt(outcome))?;
                    active.control.consent(until.and_then(|until| active.recorder.moment(until)));
                    drop(store);
                    active.look_again();
                    active.control.admitted();
                    self.acknowledge(id, run, outcome, None);
                    return Ok(());
                }
                if *act == Act::RevokeWeb {
                    // What comes from now on stays away from the web, even if this process gets no further.
                    active.control.set_web(Web::Off);
                    store.set_sealed(&saved, true)?;
                }
                drop(store);
                let outcome = match act {
                    Act::SetPermission(permission, is_trusted) => {
                        let hands = active.hands.as_ref().ok_or("no_workspace")?;
                        if *permission < hands.workspace.get().permission() && !is_trusted {
                            return Err("trust_required");
                        }
                        hands.allow(*permission);
                        "active"
                    }
                    Act::Stop => {
                        active.recorder.stop(&active.control);
                        active.look_again();
                        "stopping"
                    }
                    Act::RevokeWeb => "revoked",
                    Act::Pause => {
                        active.control.pause();
                        active.look_again();
                        "pausing"
                    }
                    Act::Steer(text) if !active.recorder.amend(&active.control, text, Some(receipt("amended"))) => {
                        // It has ended in the meantime.
                        self.left(run);
                        continue;
                    }
                    Act::Steer(_) => {
                        active.look_again();
                        "amended"
                    }
                    Act::SetPersist(on) => {
                        active.recorder.set_persist(&active.control, *on, &Limits::standard(true));
                        // It can have a deadline now.
                        active.look_again();
                        "active"
                    }
                    Act::Resume(..) | Act::Allow(_) | Act::Revoke => "active",
                };
                if !matches!(act, Act::Steer(_)) {
                    active.recorder.receive(receipt(outcome));
                }
                if self.confirm(active)? {
                    if let Some(hands) = active.hands.as_ref().filter(|_| matches!(act, Act::SetPermission(..))) {
                        hands.workspace.get().settle();
                    }
                    self.acknowledge(id, run, outcome, None);
                    return Ok(());
                }
                continue;
            }

            if let Act::Resume(more, how) = act {
                drop(store);
                return self.resume(id, run, (more, how), &receipt);
            }
            if let Act::SetPermission(..) = act {
                // Whoever goes on with it says what is allowed then.
                return Err(if found.status == Status::Finished { "run_finished" } else { "not_active" });
            }
            let before = found;
            let held = self.own(&mut store, &saved)?;
            let found = store.run(run)?;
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
                (Act::RevokeWeb, _) => {
                    // This is about the conversation, so it counts for what is running in it as well.
                    if let Some(active) =
                        lock(&self.state).active.as_ref().filter(|active| active.conversation == saved.id)
                    {
                        active.control.set_web(Web::Off);
                    }
                    store.set_sealed(&saved, true)?;
                    store.receive(&found, &receipt("revoked"))?;
                    "revoked"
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
            let reason = store.run(run)?.reason.filter(|_| outcome == Status::Finished.word());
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
        run: &str,
        (more, how): (&More, &How),
        receipt: &dyn Fn(&str) -> Receipt,
    ) -> Result<(), Refusal> {
        let is_free = self.idle();
        let mut store = lock(&self.store);
        let saved = self.find(&store, &store.run(run)?.conversation)?;
        let held = self.own(&mut store, &saved)?;
        let found = store.run(run)?;
        if let Some((_, outcome)) = store.earlier(id, &receipt("").request)? {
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
            if (*more != More::default() || *how != How::Alone) && found.status != Status::Finished {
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
        if found.status == Status::Held && (*more != More::default() || matches!(how, How::Decided(..))) {
            return Err("not_paused");
        }
        let (workspace, is_amended, begun) = match found.status {
            Status::Paused => store.standing(&found)?,
            // It was to go on where the one before it was.
            _ => (store.workspace(&saved, None)?, false, None),
        };
        let (scope, decision) = match (how, &workspace) {
            // Once anything else has come of it, somebody has to look again.
            (How::Decided(approval, is_approved, is_trusted), Some(workspace))
                if found.code.as_deref() == Some("approval_required")
                    && workspace.waits_for(approval)
                    && !is_amended =>
            {
                // That is a word about exactly these calls. Whatever else the model wants to do needs another one. A no
                // is always possible, but it lets nothing begin that somebody has not allowed.
                let is_open = *is_approved || *is_trusted;
                let permission = if is_open { Permission::Ask } else { Permission::ReadOnly };
                let project = workspace.project.clone();
                (Some(Scope { permission, project, trusted: *is_trusted }), Some(*is_approved))
            }
            (How::Decided(..), _) => return Err("approval_outdated"),
            (How::Alone, Some(_)) => return Err("project_required"),
            (How::Alone, None) | (How::Looking(_), None) => (None, None),
            (How::Looking(_), Some(_)) => return Err("web_sealed"),
            (How::In(scope), Some(workspace)) if workspace.project != scope.project => return Err("project_changed"),
            (How::In(_), None) => return Err("no_workspace"),
            (How::In(scope), _) => (Some(scope.clone()), None),
        };
        scope.as_ref().map_or(Ok(()), |scope| self.admits(scope))?;
        let is_served = |name: String| workspace::spec(&name).is_none_or(|spec| spec.is_among(&self.capabilities));
        if !begun.is_none_or(is_served) {
            // This host could not say what has become of it, and before that nothing goes on.
            return Err("capability_missing");
        }
        if store.unfinished(&saved)?.first().is_some_and(|first| first.id != found.id) {
            // The question before it comes first.
            return Err("run_open");
        }
        let party = (self.host.party)()?;
        if party.payer != found.payer {
            return Err("payer_changed");
        }
        let connection = self.connect(&party, Some(&saved.party), None, saved.effort.as_deref())?;
        connection.allows(&found.limits)?;
        // Whoever goes on says again whether this may still look around.
        let web = if let How::Looking(web) = how { *web } else { Web::Off };
        if web.is_on() && !self.can("web") {
            return Err("invalid_request");
        }
        let limits = Limits { cost: more.cost.or(found.limits.cost), ..found.limits };
        self.searches(&connection, web, &limits, store.is_sealed(&saved)?)?;
        let (receipt, state) = (receipt("active"), Status::Active.word());
        let watch = Watch { saved: saved.clone(), run: found.clone(), after: found.seq, hello: None };
        let job = if found.status == Status::Paused {
            let reopened = store.extend(&found, &saved, connection.tools(), connection.effort, Some(&receipt), more)?;
            let Reopened { owned, conversation, work, limits, amendments, consent } = reopened;
            let mut run = found.clone();
            run.limits = limits;
            if let (Some(workspace), Some(scope)) = (&work.workspace, &scope) {
                workspace.get().reopen(scope.permission, decision);
            }
            let hands = work.workspace.clone().map(|workspace| self.hands(&run.id, &connection, workspace));
            Job { saved, held, connection, conversation, run, owned, work, amendments, consent, hands, web }
        } else {
            let consent = store.consented(&found)?;
            let mut conversation = store.history(&saved, connection.tools())?;
            let before = scope.as_ref().map(|scope| self.known(&store, &saved, scope)).transpose()?.flatten();
            let workspace = scope.as_ref().map(|scope| Workspace::after(scope, before));
            let work = self.begin(
                &mut conversation,
                &found.prompt,
                found.persist,
                &connection,
                workspace,
                (&party.payer, web),
            );
            let hands = work.workspace.clone().map(|workspace| self.hands(&found.id, &connection, workspace));
            let owned = store.begin(&found, connection.effort, &conversation, &work, Some(&receipt))?;
            conversation.keep();
            let amendments = Vec::new();
            let run = found.clone();
            Job { saved, held, connection, conversation, run, owned, work, amendments, consent, hands, web }
        };
        drop(store);
        self.launch(job);
        self.acknowledge(id, run, state, None);
        self.watch(watch);
        Ok(())
    }

    /// The run that this submission has led to, if the host has sent it before.
    fn submitted(&self, id: &str, request: &str, prompt: &str) -> Result<Option<Run>, Refusal> {
        let mut store = lock(&self.store);
        let Some(run) = store.submitted(id)? else { return Ok(None) };
        self.find(&store, &run.conversation)?;
        if run.request != request || run.prompt != prompt {
            return Err("conflict");
        }
        self.look(&mut store, &run.id).map(|(_, run)| Some(run))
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
        lock(&self.state).ended.push(Watch { saved, run, after, hello: None });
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
    fn connect(
        &self,
        party: &Party,
        saved: Option<&Party>,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<Connection, Refusal> {
        let connection = (self.host.open)(&Pick { auth: None, saved, model, effort })?;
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
        control.set_web(job.web);
        let active = Active {
            run: job.run.id.clone(),
            conversation: job.saved.id.clone(),
            control: Arc::new(control),
            recorder: Arc::new(recorder),
            hands: job.hands.clone(),
        };
        let mut state = lock(&self.state);
        active.control.leave_alone(state.is_absent);
        if state.closing {
            active.control.interrupt();
            if let Some(hands) = &active.hands {
                hands.leave();
            }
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
                let Job { connection, conversation, work, hands, .. } = &mut job;
                let own = connection.checker.map(|checker| checker as &dyn Tools);
                let checker = hands.as_deref().map(|hands| hands as &dyn Tools).or(own);
                let (answerer, work) = ((&mut *connection.provider as _, checker), std::mem::take(work));
                let outcome = active.recorder.work(conversation, work, answerer, &active.control, &mut |_| {});
                let is_answer = matches!(outcome.reason, Reason::Answered | Reason::Supported | Reason::Unverified);
                is_answer && !outcome.is_lost
            }));
            let mut store = lock(&self.store);
            // Whoever stops or pauses this run holds what was to follow, up to this moment.
            let grant = active.control.grant();
            let goes_on = is_answered.unwrap_or(false) && !grant.stopped && !grant.paused;
            // Whoever has taken back the web means what follows as well. Nobody searches if this cannot be read.
            job.conversation.mood.sealed |= !grant.web.is_on() || store.is_sealed(&job.saved).unwrap_or(true);
            if goes_on && !lock(&self.state).closing && self.follow_up(&mut store, &mut job) {
                active = self.activate(&job);
                drop(store);
                self.bell.ring();
                self.changed.notify_all();
                continue;
            }
            // What was to follow is held. If the end of the run is not in the store, what was kept before decides. A stop
            // can come after a pause. The command that brings it is still to be carried out, and the host hears of that.
            let run = store.run(&job.run.id);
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
        let mood = job.conversation.mood;
        let consent = store.consented(&run).unwrap_or_default();
        // It goes on where the last one was, with what was allowed there.
        let mut workspace = job.hands.as_ref().map(|hands| hands.workspace.get().next());
        if !self.can("changes") {
            workspace.iter_mut().for_each(Workspace::doubt);
        }
        let (history, connection) = (&mut job.conversation, &job.connection);
        let is_able = |web: &Web| {
            workspace.is_none() && self.searches(connection, *web, &run.limits, history.mood.sealed).is_ok()
        };
        let web = Some(wanted(&run)).filter(is_able).unwrap_or_default();
        let work = self.begin(history, &run.prompt, run.persist, connection, workspace, (&run.payer, web));
        match store.begin(&run, job.connection.effort, &job.conversation, &work, None) {
            Ok(owned) => {
                job.conversation.keep();
                job.hands = work.workspace.clone().map(|workspace| self.hands(&run.id, &job.connection, workspace));
                (job.run, job.owned, job.work, job.consent, job.web) = (run, owned, work, consent, web);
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
                (watch.after, watch.hello) = (new.after, new.hello);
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
}

fn consent(act: &Act) -> (&'static str, Option<Duration>) {
    match act {
        Act::Allow(time) => ("allowed", Some(*time)),
        _ => ("revoked", None),
    }
}
