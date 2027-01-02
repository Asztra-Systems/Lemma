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
use zeroize::Zeroizing;

use super::bench::{Bench, Crew, Programs, Progress, Standing, Terms, What};
use super::errands::{self, Given};
use super::hands::Hands;
use super::{Body, Bounds, Host, Outbox, limits, line, retryable};
use crate::cancel::{Cancel, lock};
use crate::compute::{Kit, Step};
use crate::connect::{Auth, Connection, Pick};
use crate::engine::{Control, Conversation, Limits, Mode, Tools, Work};
use crate::helper::{Delegation, Lead, Sight, Team};
use crate::price;
use crate::provider::{EFFORTS, Vendor};
use crate::record::{Bell, Recorder};
use crate::store::helpers::REVIEW_IT;
use crate::store::{
    self, Count, Drafted, Held, More, Owned, Party, Place, Question, Receipt, Refusal, Reopened, Run, Saved, Shown,
    Spent, Status, Store,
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

/// What a host gets only if it asks for it and there is everything that it takes.
pub(super) const MORE: [&str; 12] = [
    "services",
    "binding",
    "computation",
    "evidence",
    "tools",
    "delegation",
    "deletion",
    "accounts",
    "unlimited_requests",
    "acquisition",
    "plots",
    "timing",
];

pub(super) fn offered(host: &Host, wants: impl Fn(&str) -> bool) -> Vec<&'static str> {
    let place = std::cell::OnceCell::new();
    let has_programs = || {
        let place = place.get_or_init(|| (host.place)());
        place.as_ref().and_then(|place| place.install.as_ref()).is_some_and(|install| is_whole(install))
    };
    let is_there = |capability: &&str| match *capability {
        "computation" | "evidence" | "tools" => has_programs(),
        "acquisition" | "plots" => wants("computation") && has_programs(),
        // The demo has no second model.
        "delegation" => host.vendor.is_some(),
        "accounts" => host.accounts.is_some(),
        _ => true,
    };
    MORE.into_iter().filter(|capability| wants(capability)).filter(is_there).collect()
}

#[cfg(windows)]
fn is_whole(install: &crate::compute::Install) -> bool {
    install.missing().is_none()
}

#[cfg(not(windows))]
fn is_whole(_: &crate::compute::Install) -> bool {
    false
}

/// As much of a text as fits.
pub(super) fn clipped(text: &str, most: usize) -> &str {
    &text[..text.floor_char_boundary(most.min(text.len()))]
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
pub(super) const PAGE_BYTES: usize = 256 * 1024;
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
        wish: Wish,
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
        again: Again,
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
        again: Again,
    },
    /// From now on this holds for programs or helpers of this question, and what is not allowed any more ends.
    SetTerms {
        run: String,
        terms: Terms,
    },
    /// Whoever helps right now stops, and the question goes on.
    StopHelper {
        run: String,
    },
    SetKey {
        key: Zeroizing<String>,
        workspace: Option<String>,
    },
    Errand(String, Given),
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
        /// What the user has selected by now.
        selection: Option<String>,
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
    computation: Option<Programs>,
    delegation: Option<Delegation>,
    review: Option<bool>,
    expects: Option<Vec<Expected>>,
    selection: Option<String>,
}

/// A document as it was when the user asked.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    document: String,
    revision: String,
}

/// The most documents that one question can name.
const EXPECTED: usize = 64;
const NAME: usize = 200;

/// What a host says anew when a question goes on.
#[derive(Debug, Default, PartialEq, Serialize)]
struct Again {
    #[serde(flatten)]
    terms: Terms,
    #[serde(skip_serializing_if = "Option::is_none")]
    expects: Option<Vec<Expected>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<String>,
}

/// What else a host can ask for with a question. Whatever is missing leaves that open.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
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
    #[serde(flatten)]
    terms: Terms,
    /// The first request only leaves if these are still what they were.
    #[serde(skip_serializing_if = "Option::is_none")]
    expects: Option<Vec<Expected>>,
    /// The host's own name for what the user had selected.
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<String>,
}

impl Fields {
    fn terms(&mut self) -> Terms {
        let review = self.review.take().unwrap_or_default();
        Terms { computation: self.computation.take(), delegation: self.delegation.take(), review }
    }

    fn again(&mut self) -> Again {
        Again { terms: self.terms(), expects: self.expects.take(), selection: self.selection.take() }
    }

    fn wish(&mut self) -> Wish {
        Wish {
            model: self.model.take(),
            effort: self.effort.take(),
            workspace: self.workspace.take(),
            payer: self.payer.take(),
            web: self.web.take().filter(|web| web.is_on()),
            terms: self.terms(),
            expects: self.expects.take(),
            selection: self.selection.take(),
        }
    }

    fn before<'a, T: Deserialize<'a>>(before: Option<&'a RawValue>) -> Result<Option<T>, Refusal> {
        before.map(|before| serde_json::from_str(before.get())).transpose().map_err(|_| "invalid_request")
    }
}

impl Command {
    /// The run that this stops.
    fn stops(&self) -> Option<&str> {
        if let Self::Stop { run } = self { Some(run) } else { None }
    }

    /// Whether this is to lift the limit on requests, or to begin without one.
    fn is_uncounted(&self) -> bool {
        let (Self::Start { limits, .. } | Self::Queue { limits, .. } | Self::Resume { limits, .. }) = self else {
            return false;
        };
        limits.is_some_and(|limits| limits.requests == Some(Count::Unlimited))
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
                wish: fields.wish(),
            },
            // A question of its own, with limits of its own. Somebody else looks at the last answer, and the model corrects it.
            "review" => {
                let (conversation, persist) = (Some(conversation.take().ok_or(NEEDED)?), false);
                let (auth, limits) = (auth.take(), limits.take());
                let mut wish = fields.wish();
                wish.terms.review = true;
                Self::Start { prompt: REVIEW_IT.into(), persist, auth, limits, conversation, wish }
            }
            "queue" => Self::Queue {
                conversation: conversation.take().ok_or(NEEDED)?,
                prompt: prompt.take().ok_or(NEEDED)?,
                persist: persist.take().unwrap_or_default(),
                limits: limits.take(),
                wish: fields.wish(),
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
                again: fields.again(),
            },
            "set_computation" => Self::SetTerms {
                run: run.take().ok_or(NEEDED)?,
                terms: Terms { computation: Some(fields.computation.take().ok_or(NEEDED)?), ..Terms::default() },
            },
            "set_delegation" => Self::SetTerms {
                run: run.take().ok_or(NEEDED)?,
                terms: Terms { delegation: Some(fields.delegation.take().ok_or(NEEDED)?), ..Terms::default() },
            },
            "stop_helper" => Self::StopHelper { run: run.take().ok_or(NEEDED)? },
            "revoke_web" => Self::RevokeWeb { run: run.take().ok_or(NEEDED)? },
            "sources" => Self::Sources { conversation: conversation.take().ok_or(NEEDED)? },
            op @ ("approve" | "reject") => Self::Decide {
                run: run.take().ok_or(NEEDED)?,
                approval: fields.approval.take().ok_or(NEEDED)?,
                is_approved: op == "approve",
                is_trusted: fields.trusted.take().unwrap_or_default(),
                again: fields.again(),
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
            "steer" => Self::Steer {
                run: run.take().ok_or(NEEDED)?,
                prompt: prompt.take().ok_or(NEEDED)?,
                selection: fields.selection.take(),
            },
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
            computation: None,
            delegation: None,
            review: None,
            expects: None,
            selection: None,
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
    (requests != Some(Count::Of(0)) && seconds != Some(0)).then_some(more)
}

/// What somebody does with a run that is there already.
#[derive(Debug, PartialEq)]
enum Act {
    Stop,
    Pause,
    Resume(More, How, Again),
    /// The last word is whether the user trusts the project.
    SetPermission(Permission, bool),
    Steer(String, Option<String>),
    SetTerms(Terms),
    StopHelper,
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
            Self::Resume(_, How::Decided(approval, is_approved, is_trusted), again) => {
                let word = if *is_approved { "approve" } else { "reject" };
                let mut request = vec![json!(word), json!(run), json!(approval)];
                request.extend(is_trusted.then(|| json!("trusted")));
                request.extend((*again != Again::default()).then(|| json!(again)));
                Value::Array(request)
            }
            Self::Resume(more, How::Alone, again) if *more == More::default() && *again == Again::default() => {
                json!(["resume", run])
            }
            Self::Resume(More { requests, time, cost }, how, again) => {
                let mut request = json!(["resume", run, requests, time.map(|time| time.as_secs()), cost]);
                if let Value::Array(request) = &mut request {
                    match how {
                        How::In(scope) => request.push(json!(scope)),
                        How::Looking(web) => request.push(json!({"web": web})),
                        How::Alone | How::Decided(..) => {}
                    }
                    request.extend((*again != Again::default()).then(|| json!({"again": again})));
                }
                request
            }
            Self::SetPermission(permission, false) => json!(["set_permission", run, permission]),
            Self::SetPermission(permission, true) => json!(["set_permission", run, permission, "trusted"]),
            Self::Steer(text, None) => json!(["steer", run, text]),
            Self::Steer(text, selection) => json!(["steer", run, text, selection]),
            Self::SetTerms(terms) => json!(["set_terms", run, terms]),
            Self::StopHelper => json!(["stop_helper", run]),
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
        #[serde(skip_serializing_if = "Option::is_none")]
        settings: Option<Value>,
        /// What somebody has to decide about before it goes on. Missing if that has to be asked again.
        #[serde(skip_serializing_if = "Option::is_none")]
        approval: Option<String>,
        /// Why it does not follow although it was to.
        #[serde(skip_serializing_if = "Option::is_none")]
        held: Option<&'a str>,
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
    let mut request = vec![
        json!(op),
        json!(conversation),
        json!(persist),
        json!(auth),
        json!(Count::from(limits.requests)),
        json!(time),
    ];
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
    pub(super) host: Arc<Host>,
    pub(super) outbox: Arc<Outbox>,
    /// What programs and helpers can do here.
    pub(super) bench: Bench,
    #[cfg(windows)]
    pub(super) transfers: super::kept::Transfers,
    /// Whose models answer here. A conversation with another one is nothing for this host.
    provider: &'static str,
    /// Never waited for by anybody who also has to notice a Stop. Whoever holds this may take `state`, not the other way
    /// around, and `watches` comes before both.
    pub(super) store: Arc<Mutex<Store>>,
    state: Mutex<State>,
    changed: Condvar,
    watches: Mutex<Vec<Watch>>,
    bell: Arc<Bell>,
    clerk: Mutex<Option<SyncSender<(String, Command)>>>,
    /// The host knows what to do with a question that has come to a stop by itself.
    recovers: bool,
    /// The clock for a host that wants to know when something has happened.
    wall: Option<store::Wall>,
    pub(super) capabilities: Arc<[&'static str]>,
    /// How many requests without effects the host has got.
    numbers: Arc<AtomicU64>,
}

#[derive(Default)]
struct State {
    active: Option<Active>,
    /// The command that has begun it, and what ends it.
    chore: Option<(String, Cancel)>,
    /// The host is about to hear how it has ended.
    has_done_chore: bool,
    /// The conversation that this writes something down for.
    chore_for: Option<String>,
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
    crew: Option<Arc<Crew>>,
}

impl State {
    fn is_busy(&self) -> bool {
        self.active.is_some() || self.chore.is_some()
    }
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
    crew: Option<Arc<Crew>>,
    /// What has to be as it was before its first request leaves.
    expects: Vec<(String, String)>,
}

/// What a question that was saved earlier has asked for. One that says nothing about it does not get it.
fn wanted(run: &Run) -> Web {
    wish_of(run).web.unwrap_or_default()
}

fn wish_of(run: &Run) -> Wish {
    let request = serde_json::from_str::<Vec<Value>>(&run.request).unwrap_or_default();
    let wish = request.into_iter().last().filter(Value::is_object);
    wish.and_then(|wish| serde_json::from_value(wish).ok()).unwrap_or_default()
}

fn pairs(expects: Option<Vec<Expected>>) -> Vec<(String, String)> {
    expects.unwrap_or_default().into_iter().map(|one| (one.document, one.revision)).collect()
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
            wall: store.tells_times().then(|| store.wall().clone()),
            provider: host.vendor.map_or("demo", |vendor| vendor.facts().word),
            bench: Bench::new(|| (host.place)(), capabilities.clone()),
            #[cfg(windows)]
            transfers: Mutex::default(),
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
        std::thread::Builder::new().spawn(move || follower.send())?;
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
            Some("set_computation") => Some("computation"),
            Some("set_delegation" | "stop_helper" | "review") => Some("delegation"),
            Some("set_key") => Some("accounts"),
            Some("cancel") => {
                ["evidence", "tools", "accounts"].into_iter().find(|one| self.can(one)).or(Some("evidence"))
            }
            Some(op) => errands::needs(op),
            None => None,
        };
        if needed.is_some_and(|needed| !self.can(needed)) {
            return Err("unsupported_operation");
        }
        let command = match op {
            Some("set_key") => {
                let mut given = Given::read(text)?;
                let (key, workspace) = (Zeroizing::new(given.text("key")?), given.maybe("workspace")?);
                given.end()?;
                Command::SetKey { key, workspace }
            }
            Some(op) if op == "cancel" || errands::needs(op).is_some() => {
                Command::Errand(op.to_owned(), Given::read(text)?)
            }
            op => Command::read(op, text)?,
        };
        if command.is_uncounted() && !self.can("unlimited_requests") {
            return Err("invalid_request");
        }
        if let Command::Result { run, operation, outcome, code, result } = &command {
            // The clerk may be waiting for the work that waits for this.
            let hands = self.active(run).and_then(|active| active.hands).ok_or("unknown_operation")?;
            hands.answer(operation, outcome, code.as_deref(), result.as_deref())?;
            self.reply(line(Body::Ack { id, run: Some(run), state: "received", reason: None, settings: None }));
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
        if let Some((_, cancel)) = &state.chore {
            cancel.trip();
        }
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
        let is_working = |state: &mut State| state.is_busy();
        drop(self.changed.wait_timeout_while(lock(&self.state), time, is_working));
    }

    fn active(&self, run: &str) -> Option<Active> {
        lock(&self.state).active.clone().filter(|active| active.run == run)
    }

    pub(super) fn takes_chore(&self, id: &str, cancel: &Cancel) -> Result<(), Refusal> {
        // Whoever hears that one is done can begin with the next one at once.
        let is_leaving = |state: &mut State| state.chore.is_some() && state.has_done_chore;
        let waited = self.changed.wait_while(lock(&self.state), is_leaving);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner);
        match state.chore {
            _ if state.closing => Err("closing"),
            Some(_) => Err("busy"),
            None => {
                state.chore = Some((id.to_owned(), cancel.clone()));
                (state.has_done_chore, state.chore_for) = (false, None);
                Ok(())
            }
        }
    }

    /// Keeps somebody from deleting this conversation before the chore is over.
    pub(super) fn chore_is_for(&self, conversation: Option<String>) {
        lock(&self.state).chore_for = conversation;
    }

    pub(super) fn has_chore_for(&self, conversation: &str) -> bool {
        let state = lock(&self.state);
        state.chore.is_some() && !state.has_done_chore && state.chore_for.as_deref() == Some(conversation)
    }

    pub(super) fn has_done_chore(&self) {
        lock(&self.state).has_done_chore = true;
    }

    pub(super) fn ends_chore(&self) {
        lock(&self.state).chore = None;
        self.changed.notify_all();
    }

    pub(super) fn cancels_chore(&self, id: &str) -> bool {
        let state = lock(&self.state);
        let chore = state.chore.as_ref().filter(|(chore, _)| chore == id);
        chore.iter().for_each(|(_, cancel)| cancel.trip());
        chore.is_some()
    }

    pub(super) fn reply(&self, line: String) {
        if !self.outbox.reply(line) {
            (self.host.give_up)();
        }
    }

    fn acknowledge(&self, id: &str, run: &str, state: &str, reason: Option<&str>) {
        self.reply(line(Body::Ack { id, run: Some(run), state, reason, settings: None }));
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
        let is_working = |state: &mut State| state.is_busy();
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
            Command::Queue { conversation, prompt, persist, limits: bounds, wish } => {
                let limits = limits(persist, bounds).ok_or("invalid_request")?;
                self.queue(id, &conversation, &prompt, persist, limits, &wish)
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
            Command::Resume { run, limits, workspace, web, again } => {
                let how = match (workspace, web) {
                    (Some(_), Some(_)) => return Err("web_sealed"),
                    (Some(scope), None) => How::In(scope),
                    (None, Some(web)) => How::Looking(web),
                    (None, None) => How::Alone,
                };
                self.control(id, &run, &Act::Resume(more(limits).ok_or("invalid_request")?, how, again))
            }
            Command::Decide { run, approval, is_approved, is_trusted, again } => {
                let how = How::Decided(approval, is_approved, is_trusted);
                self.control(id, &run, &Act::Resume(More::default(), how, again))
            }
            Command::SetTerms { run, terms } => self.control(id, &run, &Act::SetTerms(terms)),
            Command::StopHelper { run } => self.control(id, &run, &Act::StopHelper),
            Command::SetKey { key, workspace } => self.set_key(id, &key, workspace.as_deref()),
            Command::Errand(op, given) => self.errand(id, &op, given),
            Command::SetPermission { run, permission, is_trusted } => {
                self.control(id, &run, &Act::SetPermission(permission, is_trusted))
            }
            // The reader has done that.
            Command::Result { .. } => Err("internal"),
            Command::Models => self.models(id),
            Command::Provisional { run } => self.provisional(id, &run),
            Command::Steer { prompt, .. } if prompt.trim().is_empty() => Err("invalid_request"),
            Command::Steer { run, prompt, selection } => self.control(id, &run, &Act::Steer(prompt, selection)),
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
                self.reply(line(Body::Ack { id, run: None, state, reason: None, settings: None }));
                Ok(())
            }
        }
    }

    /// Finds a conversation of this host. Whoever may use its profile may read all of them, whichever key has paid.
    pub(super) fn find(&self, store: &Store, conversation: &str) -> Result<Saved, Refusal> {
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

    pub(super) fn can(&self, capability: &str) -> bool {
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

    /// Whether this host can say what it wants to bind to a question. Nobody gets less without hearing of it.
    fn binds(
        &self,
        expects: Option<&Vec<Expected>>,
        selection: Option<&str>,
        has_project: bool,
    ) -> Result<(), Refusal> {
        let is_name = |name: &str| (1..=NAME).contains(&name.len()) && !name.chars().any(char::is_control);
        let is_right = |one: &Expected| is_name(&one.document) && is_name(&one.revision);
        if expects.is_none() && selection.is_none() {
            return Ok(());
        }
        let can_compare = expects.is_none_or(Vec::is_empty) || self.can("changes") && has_project;
        let can_select = selection.is_none() || self.can("selection") && has_project;
        let is_sound = expects.is_none_or(|all| all.len() <= EXPECTED && all.iter().all(is_right))
            && selection.is_none_or(is_name);
        if self.can("binding") && can_compare && can_select && is_sound { Ok(()) } else { Err("invalid_request") }
    }

    /// What holds for a question, for a host that wants to know that exactly.
    fn settings(
        &self,
        (party, effort): (&Party, Option<&str>),
        (persist, limits): (bool, &Limits),
        web: Web,
        scope: Option<(&str, Permission)>,
        terms: &Terms,
    ) -> Option<Value> {
        let Party { payer, auth, provider, model, .. } = party;
        let mut settings = self.can("binding").then(|| self.bench.told(terms))?;
        let more = json!({"payer": payer, "auth": auth, "provider": provider, "model": model, "effort": effort,
            "persist": persist, "limits": store::bounds(limits), "web": web.word(),
            "workspace": scope.map(|(project, permission)| json!({"project": project, "permission": permission}))});
        if let (Value::Object(settings), Value::Object(more)) = (&mut settings, more) {
            settings.extend(more);
        }
        Some(settings)
    }

    fn settings_of(&self, job: &Job) -> Option<Value> {
        let workspace = job.hands.as_ref().map(|hands| {
            let workspace = hands.workspace.get();
            (workspace.project.clone(), workspace.permission())
        });
        let scope = workspace.as_ref().map(|(project, permission)| (&**project, *permission));
        let terms = job.crew.as_ref().map(|crew| lock(&crew.terms).clone()).unwrap_or_default();
        // The store has the effort of the last question, and this one can have another.
        self.settings(
            (&job.saved.party, job.connection.effort),
            (job.run.persist, &job.run.limits),
            job.web,
            scope,
            &terms,
        )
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
        (prompt, persist): (&str, bool),
        connection: &Connection,
        workspace: Option<Workspace>,
        crew: Option<&Crew>,
        (payer, web): (&str, Web),
    ) -> Work {
        let capabilities = self.capabilities_for(connection);
        let served = workspace.as_ref().map(|workspace| workspace.tools(&capabilities)).unwrap_or_default();
        let more = crew.map(Crew::tools).unwrap_or_default();
        let tools = connection.tools().into_iter().chain(more).chain(served);
        let mut work = Work::begin(history, prompt.to_owned(), tools, persist);
        work.workspace = workspace.map(Shared::new);
        history.mood.sealed |= !web.is_on();
        work.payer = Some(payer.to_owned());
        work.auth = connection.party.as_ref().and_then(|party| party.auth.clone());
        work
    }

    /// What a question with this model can use. Nobody gets a picture who cannot see.
    fn capabilities_for(&self, connection: &Connection) -> Arc<[&'static str]> {
        if connection.traits.images == Some(true) || !self.can("page_images") {
            return self.capabilities.clone();
        }
        self.capabilities.iter().copied().filter(|capability| *capability != "page_images").collect()
    }

    fn hands(&self, run: &str, connection: &Connection, work: &Work, selection: Option<String>) -> Option<Arc<Hands>> {
        let own = connection.checker.map(|checker| checker as &dyn Tools);
        let kept = self.bench.compute.clone().filter(|_| self.can("figures"));
        let (capabilities, workspace) = (self.capabilities_for(connection), work.workspace.clone()?);
        let with = (selection, kept);
        Some(Hands::new(run, capabilities, own, workspace, with, self.outbox.clone(), self.numbers.clone()))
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
                if self.can("page_images") {
                    model["images"] = (traits.images == Some(true)).into();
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
        let (is_named, method) = (auth.is_some(), self.method(auth));
        let request = request("start", conversation, persist, method.unwrap_or(auth), limits, wish);
        if let Some(run) = self.submitted(id, &request, prompt)? {
            let (conversation, state) = (Some(&*run.conversation), Some(run.status.word()));
            let (auth, reason) = (run.auth.as_deref(), run.reason.as_deref());
            self.reply(line(Body::Accepted {
                id,
                run: &run.id,
                conversation,
                seq: 1,
                auth,
                state,
                reason,
                settings: None,
            }));
            return Ok(());
        }
        // Whoever has lost the answer hears of it above, even in a session that offers less by now.
        let auth = method?;
        // Without a word about it, whoever has paid so far goes on paying.
        let before = |conversation: &str| {
            let store = lock(&self.store);
            let saved = self.find(&store, conversation).ok()?;
            self.host.auth_methods.iter().copied().find(|method| saved.party.auth.as_deref() == Some(method))
        };
        let auth = conversation.filter(|_| !is_named).and_then(before).or(auth);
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
        self.binds(wish.expects.as_ref(), wish.selection.as_deref(), wish.workspace.is_some())?;
        let party = (self.host.party)(auth)?;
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
        self.bench.admits(&wish.terms, connection.traits.tools, web)?;
        let before = match (&saved, &wish.workspace) {
            (Some(saved), Some(scope)) => self.known(&store, saved, scope)?,
            _ => None,
        };
        // What the model has read somewhere else is still in the conversation, and nobody looks there now.
        let last = saved.as_ref().map(|saved| store.workspace(saved, None)).transpose()?.flatten();
        let is_here = |last: &Workspace| wish.workspace.as_ref().is_some_and(|scope| scope.project == last.project);
        let has_left = last.is_some_and(|last| last.has_read() && !is_here(&last));
        let workspace = wish.workspace.as_ref().map(|scope| Workspace::after(scope, before));
        let (id_of, has_tools) =
            (|saved: &Option<Saved>| saved.as_ref().map(|saved| saved.id.clone()), connection.traits.tools);
        let crew = self.bench.crew(&id_of(&saved).unwrap_or_default(), wish.terms.clone(), has_tools);
        let paying = (&*party.payer, web);
        let work = self.begin(&mut history, (prompt, persist), &connection, workspace, crew.as_deref(), paying);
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
        // Only now it has a name that what its programs leave can belong to.
        let crew = crew.and_then(|_| self.bench.crew(&saved.id, wish.terms.clone(), has_tools));
        let amendments = Vec::new();
        let hands = self.hands(&run.id, &connection, &work, wish.selection.clone());
        let job = Job {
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
            crew,
            expects: pairs(wish.expects.clone()),
        };
        let settings = self.settings_of(&job);
        self.launch(job);
        let (run, conversation, settings) = (&*watch.run.id, Some(&*watch.saved.id), settings.as_ref());
        self.reply(line(Body::Accepted { id, run, conversation, seq: 1, auth, state: None, reason: None, settings }));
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
        wish: &Wish,
    ) -> Result<(), Refusal> {
        if prompt.trim().is_empty() || wish.model.is_some() {
            return Err("invalid_request");
        }
        let web = wish.web;
        let request = request("queue", Some(conversation), persist, None, limits, wish);
        if let Some(run) = self.submitted(id, &request, prompt)? {
            self.acknowledge(id, &run.id, run.status.word(), run.reason.as_deref());
            return Ok(());
        }
        if web.is_some() && !self.can("web") {
            return Err("invalid_request");
        }
        let Wish { effort, workspace, payer, terms, expects, selection, .. } = wish;
        if (effort.is_some() || workspace.is_some() || payer.is_some()) && !self.can("binding") {
            return Err("invalid_request");
        }
        workspace.as_ref().map_or(Ok(()), |scope| self.admits(scope))?;
        if web.is_some() && workspace.is_some() {
            return Err("web_sealed");
        }
        // Where it works has to be said here. By then it could be somewhere else.
        self.binds(expects.as_ref(), selection.as_deref(), workspace.is_some())?;
        let auth = self.find(&lock(&self.store), conversation)?.party.auth;
        let party = (self.host.party)(auth.as_deref())?;
        let question = Question { submission: id, request: &request, prompt, persist, limits };
        let mut store = lock(&self.store);
        let saved = self.find(&store, conversation)?;
        if saved.party.payer != party.payer || payer.as_ref().is_some_and(|payer| *payer != party.payer) {
            return Err("payer_changed");
        }
        if limits.cost.is_some() {
            // The first request would only find out later that nobody can keep to this.
            let vendor = Vendor::named(&saved.party.provider).ok_or("cost_unsupported")?;
            let auth = if is_plan(&saved.party) { plan_cost()? } else { Auth::ApiKey(vendor) };
            auth.tariff(&saved.party.model)?;
        }
        let traits = Vendor::named(&saved.party.provider).map(|vendor| (vendor.facts().traits)(&saved.party.model));
        self.bench.admits(terms, traits.as_ref().is_none_or(|traits| traits.tools), web.unwrap_or_default())?;
        if let (Some(effort), Some(traits)) = (effort, &traits)
            && !traits.accepts(effort)
        {
            return Err("effort_unsupported");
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
        // Without a word about it, it goes on where the one before it was.
        let before = |run: &Run| self.bench.standing(&run.id, |standing| standing.scope.clone()).flatten();
        let now = |run: &Run| {
            let hands = self.active(&run.id)?.hands?;
            let workspace = hands.workspace.get();
            Some(Scope { project: workspace.project.clone(), permission: workspace.permission(), trusted: true })
        };
        let inherited = || runs.iter().rev().find_map(|run| before(run).or_else(|| now(run)));
        let place = workspace.clone().or_else(|| inherited().filter(|_| follows));
        let run = store.queue(&saved, &question, status)?;
        let run = store.run(&run)?;
        // What it may do holds as long as this process remembers that somebody has said so.
        let (conversation, web) = (saved.id.clone(), web.unwrap_or_default());
        let (effort, scope) = (effort.clone().or(saved.effort.clone()), workspace.clone());
        let standing = Standing { conversation, terms: terms.clone(), scope, web, effort: effort.clone() };
        self.bench.stand(&run.id, standing);
        drop((held, store));
        let (scope, effort) = (place.as_ref().map(|scope| (&*scope.project, scope.permission)), effort.as_deref());
        let settings = self.settings((&saved.party, effort), (persist, &limits), web, scope, terms);
        let (name, state) = (Some(&*run.id), status.word());
        self.reply(line(Body::Ack { id, run: name, state, reason: None, settings: settings.as_ref() }));
        self.watch(Watch { saved, run, after: 0, hello: None });
        Ok(())
    }

    fn list(&self, id: &str, before: Option<&str>, limit: Option<u32>) -> Result<(), Refusal> {
        let limit = limit.unwrap_or(LISTED);
        if !(1..=MOST_LISTED).contains(&limit) {
            return Err("invalid_request");
        }
        // Nobody needs a key to look.
        let payer = (self.host.party)(None).ok().map(|party| party.payer);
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
    pub(super) fn look(&self, store: &mut Store, run: &str) -> Result<(Saved, Run), Refusal> {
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
        let (saved, run) = self.look(&mut store, run)?;
        let background_until = store.consented(&run)?;
        let document = store.standing(&run)?.0.and_then(|workspace| workspace.waiting().map(str::to_owned));
        drop(store);
        let is_asking = run.code.as_deref() == Some("approval_required") && run.status == Status::Paused;
        let approval = self.bench.waits_for(&run.id, None).or(document).filter(|_| is_asking && self.can("binding"));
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
            settings: self.settings_now(&saved, &run),
            approval,
            held: self.bench.why_held(&run.id).filter(|_| run.status == Status::Held),
        }));
        Ok(())
    }

    /// What holds for a run, whether or not anybody works on it. After a pause nothing is allowed before somebody says so.
    fn settings_now(&self, saved: &Saved, run: &Run) -> Option<Value> {
        let active = self.active(&run.id);
        let workspace = active.as_ref().and_then(|active| active.hands.as_ref()).map(|hands| {
            let workspace = hands.workspace.get();
            (workspace.project.clone(), workspace.permission())
        });
        let terms = active.as_ref().and_then(|active| active.crew.as_ref()).map(|crew| lock(&crew.terms).clone());
        let standing = self.bench.standing(&run.id, |standing| {
            let scope = standing.scope.as_ref().map(|scope| (scope.project.clone(), scope.permission));
            (standing.terms.clone(), scope, standing.web, standing.effort.clone())
        });
        let (old_terms, old_scope, old_web, old_effort) = standing.unwrap_or_default();
        let workspace = workspace.or(old_scope);
        let scope = workspace.as_ref().map(|(project, permission)| (&**project, *permission));
        let web = active.as_ref().map_or(old_web, |active| active.control.grant().web);
        let effort = wish_of(run).effort.or(old_effort).filter(|_| active.is_none()).or(saved.effort.clone());
        let party = Party { payer: run.payer.clone(), auth: run.auth.clone(), ..saved.party.clone() };
        self.settings((&party, effort.as_deref()), (run.persist, &run.limits), web, scope, &terms.unwrap_or(old_terms))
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
            auth: run.as_ref().map_or(saved.party.auth.as_deref(), |run| run.auth.as_deref()),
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
                Act::Stop | Act::Pause | Act::Revoke | Act::RevokeWeb | Act::StopHelper => true,
                // Programs cost nothing, and whoever takes somebody away does not have to pay for anything.
                Act::SetTerms(terms) => terms.delegation.is_none_or(|delegation| delegation == Delegation::Off),
                Act::SetPermission(permission, _) => {
                    let hands = active.as_ref().and_then(|active| active.hands.as_ref());
                    hands.is_none_or(|hands| *permission >= hands.workspace.get().permission())
                }
                _ => false,
            };
            let auth = (!is_free).then(|| self.auth_of(run)).transpose()?.flatten();
            let party = (!is_free).then(|| (self.host.party)(auth.as_deref()));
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
                Act::Resume(more, ..) if *more != More::default() && !self.recovers => return Err("invalid_request"),
                Act::SetTerms(terms) => {
                    let now = active.as_ref().map(|active| active.control.grant().web);
                    let web = now.or_else(|| self.bench.standing(run, |standing| standing.web)).unwrap_or_default();
                    self.bench.admits(terms, true, web)?;
                }
                Act::Steer(_, Some(selection)) => {
                    let has_project = active.as_ref().is_some_and(|active| active.hands.is_some());
                    self.binds(None, Some(selection), has_project)?;
                }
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
                if matches!(act, Act::Resume(_, How::Decided(..), _)) {
                    return Err("approval_outdated");
                }
                let is_plain = |more: &More, how: &How, again: &Again| {
                    *more == More::default() && *how == How::Alone && *again == Again::default()
                };
                if matches!(act, Act::Resume(more, how, again) if !is_plain(more, how, again)) {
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
                    self.bench.lower(&saved.id, |standing| standing.web = Web::Off);
                    store.set_sealed(&saved, true)?;
                }
                if let Act::SetTerms(terms) = act {
                    // As long as this has the store, its worker cannot begin with the next question, and that has terms of its own.
                    let crew = active.crew.as_ref().ok_or("tools_unsupported")?;
                    self.bench.change(&active.conversation, crew, terms);
                }
                drop(store);
                let outcome = match act {
                    Act::SetPermission(permission, is_trusted) => {
                        let hands = active.hands.as_ref().ok_or("no_workspace")?;
                        if *permission < hands.workspace.get().permission() && !is_trusted {
                            return Err("trust_required");
                        }
                        hands.allow(*permission);
                        self.bench.lower(&active.conversation, |standing| {
                            standing
                                .scope
                                .iter_mut()
                                .for_each(|scope| scope.permission = scope.permission.max(*permission));
                        });
                        "active"
                    }
                    Act::SetTerms(terms) => {
                        if let Some(crew) = active.crew.as_ref().filter(|_| terms.delegation == Some(Delegation::Off)) {
                            crew.stop_helper();
                        }
                        "active"
                    }
                    Act::StopHelper => {
                        let is_stopped = active.crew.as_ref().is_some_and(|crew| crew.stop_helper());
                        if is_stopped { "stopping" } else { "active" }
                    }
                    Act::Stop => {
                        active.recorder.stop(&active.control);
                        active.look_again();
                        "stopping"
                    }
                    Act::RevokeWeb => "revoked",
                    Act::Pause => {
                        active.control.pause();
                        active.crew.iter().for_each(|crew| crew.make_way());
                        active.look_again();
                        "pausing"
                    }
                    Act::Steer(text, _) if !active.recorder.amend(&active.control, text, Some(receipt("amended"))) => {
                        // It has ended in the meantime.
                        self.left(run);
                        continue;
                    }
                    Act::Steer(_, selection) => {
                        if let (Some(hands), Some(selection)) = (&active.hands, selection) {
                            *lock(&hands.selection) = Some(selection.clone());
                        }
                        active.crew.iter().for_each(|crew| crew.make_way());
                        active.look_again();
                        "amended"
                    }
                    Act::SetPersist(on) => {
                        active.recorder.set_persist(&active.control, *on, &Limits::standard(true));
                        // It can have a deadline now.
                        active.crew.iter().for_each(|crew| crew.shorten(active.control.grant().deadline));
                        active.look_again();
                        "active"
                    }
                    Act::Resume(..) | Act::Allow(_) | Act::Revoke => "active",
                };
                if !matches!(act, Act::Steer(..)) {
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

            if let Act::Resume(more, how, again) = act {
                drop(store);
                return self.resume(id, run, (more, how, again), &receipt);
            }
            if let Act::SetTerms(terms) = act {
                // It waits, and this process still knows on what terms it is to go on.
                if found.status == Status::Finished || !self.bench.change_waiting(run, terms) {
                    return Err("not_active");
                }
                store.receive(&found, &receipt(found.status.word()))?;
                drop(store);
                self.acknowledge(id, run, found.status.word(), None);
                return Ok(());
            }
            if *act == Act::StopHelper {
                return Err("not_active");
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
                (Act::Steer(text, _), Status::Paused) => {
                    store.amend(&found, text, Some(&receipt("amended")))?;
                    "amended"
                }
                (Act::Steer(..), _) => return Err("not_active"),
                (Act::Stop, status) if status != Status::Finished => {
                    if let Some(held) = held.as_ref().filter(|_| status == Status::Paused) {
                        // If the store is busy, that still counts.
                        held.stop(found.key);
                    }
                    store.end(&found, &saved, Some(&receipt("finished")))?;
                    self.bench.forget(&found.id);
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
                    self.bench.lower(&saved.id, |standing| standing.web = Web::Off);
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
        (more, how, again): (&More, &How, &Again),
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
            let is_plain = *more == More::default() && *how == How::Alone && *again == Again::default();
            if !is_plain && found.status != Status::Finished {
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
        let wish = wish_of(&found);
        // One that waits for its turn can have a project of its own, wherever the one before it was.
        let own = wish.workspace.as_ref().filter(|_| found.status == Status::Held).map(|scope| scope.project.clone());
        // This process still knows what that was about, and what was allowed then.
        let standing =
            self.bench.standing(run, |standing| (standing.terms.clone(), standing.scope.clone(), standing.web));
        let effort = self.bench.standing(run, |standing| standing.effort.clone()).flatten();
        // A review that was taken back does not come back. Nobody who begins anew and wants no helpers wants one either.
        let has_review = match &standing {
            Some((terms, ..)) => terms.review,
            None => wish.terms.review && again.terms.delegation != Some(Delegation::Off),
        };
        let standing = standing.filter(|_| matches!(how, How::Decided(..)));
        let is_ours = matches!(how, How::Decided(approval, ..) if self.bench.waits_for(run, Some(approval)).is_some());
        let (scope, decision) = match (how, &workspace) {
            (How::Decided(..), _) if is_ours => {
                if found.code.as_deref() != Some("approval_required") || is_amended {
                    return Err("approval_outdated");
                }
                let (_, scope, _) = standing.as_ref().ok_or("approval_outdated")?;
                if matches!(how, How::Decided(_, true, _))
                    && again.terms.is_any()
                    && !self.bench.was_shown_with(run, &again.terms)
                {
                    // They have said yes to something else.
                    return Err("approval_outdated");
                }
                if workspace.is_some() && scope.is_none() {
                    return Err("project_required");
                }
                (scope.clone(), None)
            }
            // Once anything else has come of it, somebody has to look again.
            (How::Decided(approval, is_approved, is_trusted), Some(workspace))
                if found.code.as_deref() == Some("approval_required")
                    && workspace.waits_for(approval)
                    && !is_amended =>
            {
                // That is a word about exactly these calls. Whatever else the model wants to do needs another one. A no
                // is always possible, but it lets nothing begin that somebody has not allowed.
                let is_open = *is_approved || *is_trusted;
                // Whoever has allowed more for this question still does.
                let before = standing.as_ref().and_then(|(_, scope, _)| scope.as_ref()).filter(|_| self.can("binding"));
                let usual = if is_open { Permission::Ask } else { Permission::ReadOnly };
                let permission = before.map_or(usual, |scope| scope.permission);
                let project = workspace.project.clone();
                let is_trusted = &(*is_trusted || before.is_some_and(|scope| scope.trusted));
                (Some(Scope { permission, project, trusted: *is_trusted }), Some(*is_approved))
            }
            (How::Decided(..), _) => return Err("approval_outdated"),
            (How::Alone, _) if own.is_some() => return Err("grants_required"),
            (How::Looking(_), _) if own.is_some() => return Err("web_sealed"),
            (How::In(scope), _) if own.as_ref().is_some_and(|own| *own != scope.project) => {
                return Err("project_changed");
            }
            (How::In(scope), _) if own.is_some() => (Some(scope.clone()), None),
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
        let terms = match &standing {
            _ if again.terms.is_any() => again.terms.clone(),
            Some((terms, ..)) => terms.clone(),
            // Nobody gets less without hearing of it.
            None if wish.terms.is_any() && (self.can("computation") || self.can("delegation")) => {
                return Err("grants_required");
            }
            None => Terms::default(),
        };
        let terms = Terms { review: again.terms.review || has_review && self.can("delegation"), ..terms };
        self.binds(again.expects.as_ref(), again.selection.as_deref(), scope.is_some())?;
        // Once anything has left, the model itself can have changed them. Before that, nobody has looked at them yet.
        let is_waiting = store.spent(&saved, Some(&found))?.requests == 0;
        let expects = pairs(again.expects.clone().or(wish.expects.filter(|_| is_waiting && scope.is_some())));
        let selection = again.selection.clone().or(wish.selection);
        let party = (self.host.party)(found.auth.as_deref())?;
        if party.payer != found.payer {
            return Err("payer_changed");
        }
        let effort = wish.effort.or(effort).filter(|_| found.status == Status::Held).or(saved.effort.clone());
        let connection = self.connect(&party, Some(&saved.party), None, effort.as_deref())?;
        connection.allows(&found.limits)?;
        // Whoever goes on says again whether this may still look around.
        let web = match how {
            How::Looking(web) => *web,
            // Somebody has only looked at what the model wants to do.
            How::Decided(..) if scope.is_none() => standing.as_ref().map_or(Web::Off, |(.., web)| *web),
            _ => Web::Off,
        };
        if web.is_on() && !self.can("web") {
            return Err("invalid_request");
        }
        self.bench.admits(&terms, connection.traits.tools, web)?;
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
            let hands = self.hands(&run.id, &connection, &work, selection);
            let crew = self.bench.crew(&saved.id, terms, connection.traits.tools);
            let pending = self.bench.take(&run.id).filter(|_| is_ours);
            if let (Some(crew), Some(what), How::Decided(_, is_approved, _)) = (&crew, pending, how) {
                match (what, &crew.compute) {
                    (What::Program(waiting), Some(compute)) => compute.decide(*waiting, *is_approved),
                    (What::Program(_), None) => {}
                    (What::Helper(proposal), _) => crew.consent.decide(proposal, *is_approved),
                }
            }
            Job {
                saved,
                held,
                connection,
                conversation,
                run,
                owned,
                work,
                amendments,
                consent,
                hands,
                web,
                crew,
                expects,
            }
        } else {
            let consent = store.consented(&found)?;
            let mut conversation = store.history(&saved, connection.tools())?;
            let before = scope.as_ref().map(|scope| self.known(&store, &saved, scope)).transpose()?.flatten();
            let workspace = scope.as_ref().map(|scope| Workspace::after(scope, before));
            let crew = self.bench.crew(&saved.id, terms, connection.traits.tools);
            let work = self.begin(
                &mut conversation,
                (&found.prompt, found.persist),
                &connection,
                workspace,
                crew.as_deref(),
                (&party.payer, web),
            );
            let hands = self.hands(&found.id, &connection, &work, selection);
            let owned = store.begin(&found, connection.effort, &conversation, &work, Some(&receipt))?;
            conversation.keep();
            let amendments = Vec::new();
            let run = found.clone();
            Job {
                saved,
                held,
                connection,
                conversation,
                run,
                owned,
                work,
                amendments,
                consent,
                hands,
                web,
                crew,
                expects,
            }
        };
        drop(store);
        self.bench.forget(run);
        let settings = self.settings_of(&job);
        self.launch(job);
        self.reply(line(Body::Ack { id, run: Some(run), state, reason: None, settings: settings.as_ref() }));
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
    pub(super) fn finished(&self) {
        let is_leaving = |state: &mut State| state.active.as_ref().is_some_and(|active| active.control.is_over());
        drop(self.changed.wait_while(lock(&self.state), is_leaving));
    }

    /// Waits for the worker to leave this run, which is about to happen.
    fn left(&self, run: &str) {
        let is_there = |state: &mut State| state.active.as_ref().is_some_and(|active| active.run == run);
        drop(self.changed.wait_while(lock(&self.state), is_there));
    }

    /// How a run is paid for.
    fn auth_of(&self, run: &str) -> Result<Option<String>, Refusal> {
        let store = lock(&self.store);
        let run = store.run(run)?;
        self.find(&store, &run.conversation)?;
        Ok(run.auth)
    }

    /// Keeps every other process from working on this conversation, and clears up if one has died over it. Nothing has to
    /// be kept if this process works on it anyway.
    pub(super) fn own(&self, store: &mut Store, saved: &Saved) -> Result<Option<Arc<Held>>, Refusal> {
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
        // Where there is nothing to choose, nobody names a method.
        let auth = party.auth.as_deref().filter(|auth| self.host.auth_methods.contains(auth));
        let connection = (self.host.open)(&Pick { auth, saved, model, effort })?;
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
            Recorder::new(self.store.clone(), job.owned, &job.held, self.host.clock.clone(), self.bell.clone())
                .telling(self.wall.clone());
        let control = recorder.control(job.run.persist, &job.run.limits, job.amendments.clone());
        control.consent(job.consent.and_then(|until| recorder.moment(until)));
        control.set_web(job.web);
        let active = Active {
            run: job.run.id.clone(),
            conversation: job.saved.id.clone(),
            control: Arc::new(control),
            recorder: Arc::new(recorder),
            hands: job.hands.clone(),
            crew: job.crew.clone(),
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
    fn work(self: &Arc<Self>, mut job: Job, mut active: Active) {
        loop {
            let team = catch_unwind(AssertUnwindSafe(|| self.prepare(&job, &active))).unwrap_or(Err("internal"));
            let is_answered = catch_unwind(AssertUnwindSafe(|| {
                // Nobody could tell what is left without knowing what everybody has used.
                let Ok(team) = team else { return false };
                let Job { connection, conversation, work, hands, .. } = &mut job;
                let own = connection.checker.map(|checker| checker as &dyn Tools);
                let own = hands.as_deref().map(|hands| hands as &dyn Tools).or(own);
                let crew = active.crew.as_deref();
                let asks = || crew.and_then(|crew| self.bench.asks(&active.run, crew));
                let kit = Kit {
                    own,
                    compute: crew.and_then(|crew| crew.compute.as_deref()),
                    team: team.as_deref().map(|team| team as _),
                    files: None,
                    asks: Some(&asks),
                };
                let checker = if crew.is_some() { Some(&kit as &dyn Tools) } else { own };
                let (answerer, work) = ((&mut *connection.provider as _, checker), std::mem::take(work));
                let outcome = active.recorder.work(conversation, work, answerer, &active.control, &mut |_| {});
                // Whatever has happened, nobody works on alone.
                team.iter().for_each(|team| team.end());
                if let Some(compute) = kit.compute {
                    compute.on_begin(None);
                    if !outcome.is_open {
                        compute.clear();
                    }
                }
                let is_answer = matches!(outcome.reason, Reason::Answered | Reason::Supported | Reason::Unverified);
                is_answer && !outcome.is_lost
            }));
            // That can have ended in the middle. Whoever still helps needs the store to leave.
            let team = active.crew.as_ref().and_then(|crew| lock(&crew.team).take());
            team.iter().for_each(|team| team.end());
            drop(team);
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
                Ok(run) if run.status == Status::Paused => {
                    let scope = active.hands.as_ref().map(|hands| {
                        let (workspace, trusted) = (hands.workspace.get(), true);
                        let (project, permission) = (workspace.project.clone(), workspace.permission());
                        Scope { project, permission, trusted }
                    });
                    let terms = active.crew.as_ref().map(|crew| lock(&crew.terms).clone()).unwrap_or_default();
                    let (conversation, web) = (job.saved.id.clone(), grant.web);
                    self.bench.stand(&run.id, Standing { conversation, terms, scope, web, effort: None });
                    store.hold_queue(&job.saved)
                }
                _ => store.recover(&job.saved, &job.held).map(drop),
            };
            // Whoever comes next must find the conversation free.
            drop(job);
            drop(active.crew.take());
            lock(&self.state).active = None;
            drop(store);
            self.changed.notify_all();
            self.bell.ring();
            return;
        }
    }

    /// Looks at what the user had before them, and brings together whoever helps. This can already ask the host for something.
    fn prepare(self: &Arc<Self>, job: &Job, active: &Active) -> Result<Option<Arc<Team>>, Refusal> {
        if let Some(hands) = job.hands.as_ref().filter(|_| !job.expects.is_empty()) {
            match hands.changed(&job.expects, &active.control) {
                Some(changed) if changed.is_empty() => {}
                changed => {
                    let event = json!({"event": "progress", "run": job.run.id, "changed": changed});
                    self.outbox.hint(line(event));
                    active.control.hold_for("input_changed");
                }
            }
        }
        let Some(crew) = &active.crew else { return Ok(None) };
        let progress = Arc::new(Progress::new(self.outbox.clone(), json!({"run": job.run.id})));
        if let Some(compute) = &crew.compute {
            let progress = progress.clone();
            let has_heard = self.can("acquisition");
            compute.on_begin(Some(Arc::new(move |step| {
                // Whoever has not asked for this has never heard of waiting.
                if has_heard || step != Step::Waiting {
                    progress.step(&step);
                }
            })));
        }
        let owned = active.recorder.owned();
        if !self.can("delegation") || !crew.consent.is_on() && lock(&self.store).helpers(owned.run)?.is_empty() {
            return Ok(None);
        }
        let (desk, saved, effort) = (self.clone(), job.saved.clone(), job.connection.effort);
        let payer = job.connection.party.as_ref().map(|party| party.payer.clone());
        let party = job.connection.party.clone();
        let connect = move || {
            let auth = party.as_ref().and_then(|party| party.auth.clone());
            let party = (desk.host.party)(auth.as_deref()).ok().filter(|party| Some(&party.payer) == payer.as_ref())?;
            desk.connect(&party, Some(&saved.party), None, effort).ok()
        };
        let lead = Lead {
            consent: crew.consent.clone(),
            store: self.store.clone(),
            owned,
            held: job.held.clone(),
            recorder: active.recorder.clone(),
            control: active.control.clone(),
            clock: self.host.clock.clone(),
            connect: Arc::new(connect),
            compute: crew.compute.clone(),
            is_attended: self.can("approvals"),
            tell: Arc::new(move |sight: Option<&Sight>| progress.helper(sight)),
        };
        let team = Arc::new(Team::new(lead)?);
        *lock(&crew.team) = Some(team.clone());
        Ok(Some(team))
    }

    /// Begins with the next question in this conversation, if one was queued.
    fn follow_up(&self, store: &mut Store, job: &mut Job) -> bool {
        let runs = store.unfinished(&job.saved).unwrap_or_default();
        let Some(run) = runs.into_iter().next().filter(|run| run.status == Status::Queued) else { return false };
        match self.follow(store, job, &run) {
            Ok(is_begun) => is_begun,
            Err(why) => {
                self.bench.hold(&run.id, why);
                self.outbox.hint(line(json!({"event": "held", "run": run.id, "code": why})));
                false
            }
        }
    }

    fn follow(&self, store: &mut Store, job: &mut Job, run: &Run) -> Result<bool, Refusal> {
        let (wish, run) = (wish_of(run), run.clone());
        // Whoever has said on what terms can have taken them back since, and then these are the ones that count.
        let standing = self.bench.standing(&run.id, |one| (one.terms.clone(), one.scope.clone()));
        let effort = self.bench.standing(&run.id, |one| one.effort.clone()).filter(|_| self.can("binding"));
        let effort = effort.or(wish.effort.clone().map(Some));
        if standing.is_none() && (wish.terms != Terms::default() || wish.workspace.is_some()) {
            return Err("grants_required");
        }
        let (terms, scope) = standing.unwrap_or_default();
        // The question before it can have had another one.
        if let Some(effort) = effort.filter(|effort| effort.as_deref() != job.connection.effort) {
            let party = job.connection.party.clone().ok_or("payer_changed")?;
            job.connection = self.connect(&party, Some(&job.saved.party), None, effort.as_deref())?;
        }
        self.bench.admits(&terms, job.connection.traits.tools, Web::Off)?;
        let is_private = terms.is_private();
        let crew = self.bench.crew(&job.saved.id, terms, job.connection.traits.tools);
        let mood = job.conversation.mood;
        let consent = store.consented(&run).unwrap_or_default();
        // It goes on where the last one was, with what was allowed there.
        let next = || job.hands.as_ref().map(|hands| hands.workspace.get().next());
        let mut workspace = match &scope {
            Some(scope) => {
                let before = next().filter(|before| before.project == scope.project);
                let before =
                    before.map_or_else(|| store.workspace(&job.saved, Some(&scope.project)), |one| Ok(Some(one)))?;
                Some(Workspace::after(scope, before))
            }
            None => next(),
        };
        if !self.can("changes") {
            workspace.iter_mut().for_each(Workspace::doubt);
        }
        let (history, connection) = (&mut job.conversation, &job.connection);
        let is_able = |web: &Web| {
            let is_public = workspace.is_none() && !is_private;
            is_public && self.searches(connection, *web, &run.limits, history.mood.sealed).is_ok()
        };
        let web = Some(wanted(&run)).filter(is_able).unwrap_or_default();
        let paying = (&*run.payer, web);
        let work = self.begin(history, (&run.prompt, run.persist), connection, workspace, crew.as_deref(), paying);
        match store.begin(&run, job.connection.effort, &job.conversation, &work, None) {
            Ok(owned) => {
                job.conversation.keep();
                self.bench.forget(&run.id);
                job.hands = self.hands(&run.id, &job.connection, &work, wish.selection);
                (job.crew, job.expects) = (crew, pairs(wish.expects));
                (job.run, job.owned, job.work, job.consent, job.web) = (run, owned, work, consent, web);
                job.amendments.clear();
                Ok(true)
            }
            Err(_) => {
                job.conversation.revert(mood);
                Ok(false)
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
    fn send(&self) {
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

fn is_plan(party: &Party) -> bool {
    party.auth.as_deref() == Some("chatgpt")
}

/// Nobody knows what a question costs somebody who pays for a plan.
fn plan_cost() -> Result<Auth, Refusal> {
    Err("cost_of_plan")
}

fn consent(act: &Act) -> (&'static str, Option<Duration>) {
    match act {
        Act::Allow(time) => ("allowed", Some(*time)),
        _ => ("revoked", None),
    }
}
