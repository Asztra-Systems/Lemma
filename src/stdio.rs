//! `lemma serve --stdio`: version 1 of the line protocol for host programs.
//!
//! Three threads share a [`Session`]. The reader handles every command itself. A run waits whenever its text would
//! exceed the queue, and the reader only when a host sends commands and leaves all the replies unread. The calling
//! thread only writes.
//!
//! The events of all runs come in order. Replies to commands overtake them, so an acknowledgement can arrive before
//! the last events of its run. Only `finished` ends a run and tells how. A stop that comes after the last decision is
//! acknowledged like any other, but the answer stands. A host that is done closes the input. If it closes nothing but
//! the output, that is noticed when the next line is due.
//!
//! All of that ends with the session. A host that asks for more gets conversations that are saved, and then
//! [`durable`] takes the commands.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize;

use crate::cancel::{Cancel, lock};
use crate::connect::{Accounts, Connection, Pick};
use crate::engine::{self, Clock, Control, Conversation, Event, Job, Limits, Outcome};
use crate::price;
use crate::provider::Vendor;
use crate::store::{Count, Party, Refusal, Store, word};
use crate::turn::{Idle, Reason};
use crate::workspace;

mod bench;
mod durable;
mod errands;
mod hands;
#[cfg(windows)]
mod kept;

pub use bench::Place;

const VERSION: u64 = 1;
/// The longest accepted line, without its ending.
const FRAME_BYTES: usize = 1024 * 1024;
/// Run output waiting for the host. A run pauses above this.
const TEXT_BYTES: usize = 256 * 1024;
/// Replies to commands waiting for the host. The reader pauses above this.
const REPLY_BYTES: usize = 64 * 1024;
const DELTA_BYTES: usize = 16 * 1024;
const ID_BYTES: usize = 128;
/// Starts remembered by one process. None is ever forgotten, because a repeated start must not run twice.
const RUNS: usize = 10_000;
/// How long a host may take nothing at all, either while its commands go on or at the end of the session.
const GRACE: Duration = Duration::from_secs(5);

/// Finds the connection for what a host asks for and what a saved conversation was held with, or the code that explains
/// why there is none.
pub type Open = dyn Fn(&Pick<'_>) -> Result<Connection, Refusal> + Send + Sync;

/// Finds out who pays if this is the method, or says why nobody does.
pub type Pays = dyn Fn(Option<&str>) -> Result<Party, Refusal> + Send + Sync;

pub struct Host {
    pub demo: bool,
    pub auth_methods: &'static [&'static str],
    /// Whose models answer, if whoever started this has chosen. The others may not expect to be told.
    pub provider: Option<&'static str>,
    /// The same, for whoever asks. The demo has none.
    pub vendor: Option<Vendor>,
    /// Whether the host may run what a model has written. Only called if it offers that.
    pub executes: Box<dyn Fn() -> bool + Send + Sync>,
    /// Only called while no run is active.
    pub open: Box<Open>,
    /// Finds out who pays for the saved conversations of this host.
    /// The method is one of `auth_methods`, or the usual one if there is none.
    pub party: Box<Pays>,
    /// Opens them. Only called if the host asks for them.
    pub store: Box<dyn Fn() -> Result<Store, Refusal> + Send + Sync>,
    /// Where everything else of this host is. Only called if it asks for something that needs that.
    pub place: Box<dyn Fn() -> Option<Place> + Send + Sync>,
    /// What the host can do about who pays. Nothing in the demo.
    pub accounts: Option<Arc<Accounts>>,
    pub clock: Clock,
    /// Ends the process when the host no longer takes output.
    pub give_up: fn(),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    #[serde(rename = "v")]
    _v: u64,
    #[serde(rename = "op")]
    _op: String,
    id: String,
    prompt: String,
    #[serde(default)]
    persist: bool,
    auth: Option<String>,
    limits: Option<Bounds>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bounds {
    requests: Option<Count>,
    seconds: Option<u64>,
    #[serde(default, deserialize_with = "amount")]
    dollars: Option<i64>,
}

/// An amount as text, because a number could lose something on its way.
fn amount<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Option<i64>, D::Error> {
    let text = Option::<String>::deserialize(source)?;
    let amount = |text: String| price::amount(&text).ok_or_else(|| serde::de::Error::custom("no amount"));
    text.map(amount).transpose()
}

/// The limits of a run, unless these make no sense.
fn limits(persist: bool, bounds: Option<Bounds>) -> Option<Limits> {
    let mut limits = Limits::standard(persist);
    if let Some(Bounds { requests, seconds, dollars }) = bounds {
        limits.requests = requests.map_or(limits.requests, Count::most);
        limits.time = seconds.map(Duration::from_secs).or(limits.time);
        limits.cost = dollars;
    }
    (limits.requests != Some(0) && limits.time != Some(Duration::ZERO)).then_some(limits)
}

/// Whether the same command can work a little later.
fn retryable(code: &str) -> bool {
    matches!(code, "busy" | "conversation_busy" | "history_busy")
}

#[derive(Serialize)]
struct Line<T> {
    v: u64,
    #[serde(flatten)]
    body: T,
}

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Body<'a> {
    Ready {
        id: &'a str,
        demo: bool,
        durable: bool,
        auth_methods: &'a [&'a str],
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<&'a str>,
        capabilities: &'a [&'a str],
        /// Why conversations cannot be saved, if the host has asked for that.
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<&'a str>,
    },
    Accepted {
        id: &'a str,
        run: &'a str,
        /// Only if it is saved.
        #[serde(skip_serializing_if = "Option::is_none")]
        conversation: Option<&'a str>,
        seq: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        auth: Option<&'a str>,
        /// Only on a repeated start.
        #[serde(skip_serializing_if = "Option::is_none")]
        state: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        /// What holds for it, for a host that binds that to each question.
        #[serde(skip_serializing_if = "Option::is_none")]
        settings: Option<&'a Value>,
    },
    Text {
        run: &'a str,
        seq: u64,
        delta: &'a str,
    },
    Check {
        run: &'a str,
        seq: u64,
        call: &'a str,
        name: &'a str,
        accepted: bool,
        summary: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        evidence: Option<&'a str>,
    },
    Attempt {
        run: &'a str,
        seq: u64,
        attempt: u32,
    },
    /// The usual counts are left out: one request, one attempt and no check.
    Finished {
        run: &'a str,
        seq: u64,
        reason: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<&'a str>,
        /// For whoever looks into a failure.
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        evidence: Option<&'a str>,
        #[serde(skip_serializing_if = "one")]
        requests: u32,
        #[serde(skip_serializing_if = "none")]
        checks: u32,
        #[serde(skip_serializing_if = "at_most_one")]
        attempts: u32,
        /// Only if there was a limit to it.
        #[serde(skip_serializing_if = "Option::is_none")]
        dollars: Option<String>,
    },
    Ack {
        id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        run: Option<&'a str>,
        state: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        settings: Option<&'a Value>,
    },
    Error {
        id: Option<&'a str>,
        code: &'a str,
        retryable: bool,
    },
}

fn one(count: &u32) -> bool {
    *count == 1
}

fn at_most_one(count: &u32) -> bool {
    *count <= 1
}

fn none(count: &u32) -> bool {
    *count == 0
}

fn line(body: impl Serialize) -> String {
    let mut line = serde_json::to_string(&Line { v: VERSION, body }).expect("plain data");
    line.push('\n');
    line
}

/// Serves one host until it closes the session, and returns the exit status.
pub fn serve(input: impl BufRead + Send + 'static, output: impl Write, host: Host) -> i32 {
    Arc::new(Session::new(host)).serve(input, output)
}
/// Lines on their way to the host.
#[derive(Default)]
struct Outbox {
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    replies: VecDeque<String>,
    reply_bytes: usize,
    text: VecDeque<String>,
    text_bytes: usize,
    /// How many of those there were before the first one that is here.
    taken: u64,
    closed: bool,
    drained: bool,
    #[cfg(test)]
    most_text_bytes: usize,
}

impl Outbox {
    /// Queues a reply to a command, ahead of everything that belongs to a run. Returns false if the host has made no
    /// room for it in time.
    fn reply(&self, line: String) -> bool {
        let is_full =
            |queue: &mut Queue| !queue.closed && queue.reply_bytes > 0 && queue.reply_bytes + line.len() > REPLY_BYTES;
        let waited = self.changed.wait_timeout_while(lock(&self.queue), GRACE, is_full);
        let (mut queue, waited) = waited.unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            return false;
        }
        queue.reply_bytes += line.len();
        queue.replies.push_back(line);
        self.changed.notify_all();
        true
    }

    /// Queues output of a run. Waits for room, unless the run is stopped or nobody reads any more. Returns whether it was
    /// queued.
    fn text(&self, line: String, cancel: &Cancel) -> bool {
        self.offer(line, || !cancel.tripped(), |_| ())
    }

    /// The same for something that waits for room only as long as it is due. Between the last look at that and its place
    /// in the queue, which `leaves` gets to know, nobody else can queue anything or take it back.
    fn offer(&self, line: String, is_due: impl Fn() -> bool, leaves: impl FnOnce(u64)) -> bool {
        let mut queue = lock(&self.queue);
        loop {
            if queue.closed || !is_due() {
                return false;
            }
            if queue.text_bytes == 0 || queue.text_bytes + line.len() <= TEXT_BYTES {
                break;
            }
            queue = self.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
        leaves(queue.taken + queue.text.len() as u64 + 1);
        self.push(queue, line);
        true
    }

    /// Takes back what is still at this place in the queue. Returns whether it was. Its place stays empty, so that all
    /// the others keep theirs.
    fn take_back(&self, place: &AtomicU64) -> bool {
        let mut queue = lock(&self.queue);
        let index = place.load(Ordering::SeqCst).checked_sub(queue.taken + 1);
        let Some(line) = index.and_then(|index| queue.text.get_mut(index as usize)).map(std::mem::take) else {
            return false;
        };
        queue.text_bytes -= line.len();
        place.store(0, Ordering::SeqCst);
        self.changed.notify_all();
        true
    }

    /// Queues something that nobody misses, if there is room right now.
    fn hint(&self, line: String) {
        let queue = lock(&self.queue);
        if !queue.closed && queue.text_bytes + line.len() <= TEXT_BYTES / 4 {
            self.push(queue, line);
        }
    }

    /// Queues the first or the last event of a run, or that a request is not wanted any more. There is one of each, so they
    /// need no room.
    fn boundary(&self, line: String) {
        self.push(lock(&self.queue), line);
    }

    fn push(&self, mut queue: std::sync::MutexGuard<'_, Queue>, line: String) {
        queue.text_bytes += line.len();
        #[cfg(test)]
        {
            queue.most_text_bytes = queue.most_text_bytes.max(queue.text_bytes);
        }
        queue.text.push_back(line);
        self.changed.notify_all();
    }

    fn wake(&self) {
        let _queue = lock(&self.queue);
        self.changed.notify_all();
    }

    fn close(&self) {
        lock(&self.queue).closed = true;
        self.changed.notify_all();
    }

    fn next(&self) -> Option<String> {
        let mut queue = lock(&self.queue);
        loop {
            if let Some(line) = queue.replies.pop_front() {
                queue.reply_bytes -= line.len();
                self.changed.notify_all();
                return Some(line);
            }
            if let Some(line) = queue.text.pop_front() {
                queue.taken += 1;
                queue.text_bytes -= line.len();
                self.changed.notify_all();
                if line.is_empty() {
                    continue;
                }
                return Some(line);
            }
            if queue.closed {
                queue.drained = true;
                self.changed.notify_all();
                return None;
            }
            queue = self.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn drained_within(&self, time: Duration) -> bool {
        let queue = lock(&self.queue);
        let wait = self.changed.wait_timeout_while(queue, time, |queue| !queue.drained);
        wait.unwrap_or_else(PoisonError::into_inner).0.drained
    }
}

struct Session {
    host: Arc<Host>,
    outbox: Arc<Outbox>,
    /// Set by a host that asked for saved conversations. If there can be none, this says why, and then nothing begins.
    desk: OnceLock<Result<Arc<durable::Desk>, Refusal>>,
    state: Mutex<State>,
    hasher: RandomState,
}

#[derive(Default)]
struct State {
    open: bool,
    closing: bool,
    /// The reader could not go on.
    failed: bool,
    starts: HashMap<String, usize>,
    runs: Vec<Run>,
    active: Option<Arc<Control>>,
}

struct Run {
    request: u64,
    auth: Option<&'static str>,
    ended: Option<Reason>,
}

#[derive(Deserialize)]
struct Head {
    v: Option<Value>,
    op: Option<Value>,
    id: Option<Value>,
    /// What a host wants to use, on `hello`.
    capabilities: Option<Value>,
    /// What it cannot do without.
    requires: Option<Value>,
}

impl Head {
    fn wants(&self, capability: &str) -> bool {
        let lists = [&self.capabilities, &self.requires].into_iter().flatten().filter_map(Value::as_array);
        lists.flatten().any(|wanted| wanted == capability)
    }

    /// Whether the host gets everything that it cannot do without.
    fn is_content(&self, capabilities: &[&str]) -> bool {
        match &self.requires {
            None | Some(Value::Null) => true,
            Some(Value::Array(all)) => {
                all.iter().all(|one| one.as_str().is_some_and(|one| capabilities.contains(&one)))
            }
            Some(_) => false,
        }
    }
}

#[derive(Deserialize)]
struct Stop {
    run: String,
}

enum Frame {
    Complete,
    TooLarge,
    End,
}

/// Reads one line into `frame` without ever holding more than the limit.
fn read_frame(input: &mut impl BufRead, frame: &mut Vec<u8>) -> io::Result<Frame> {
    frame.clear();
    let mut too_large = false;
    loop {
        let available = match input.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            available => available?,
        };
        if available.is_empty() {
            return Ok(Frame::End);
        }
        let end = available.iter().position(|byte| *byte == b'\n');
        let piece = &available[..end.unwrap_or(available.len())];
        // One more byte is allowed for the carriage return of a CRLF ending.
        if too_large || frame.len() + piece.len() > FRAME_BYTES + 1 {
            too_large = true;
            *frame = Vec::new();
        } else {
            frame.extend_from_slice(piece);
        }
        let used = piece.len() + usize::from(end.is_some());
        input.consume(used);
        if end.is_some() {
            if frame.last() == Some(&b'\r') {
                frame.pop();
            }
            return Ok(if too_large || frame.len() > FRAME_BYTES { Frame::TooLarge } else { Frame::Complete });
        }
    }
}

impl Session {
    fn new(host: Host) -> Self {
        let (host, outbox, hasher) = (Arc::new(host), Arc::default(), RandomState::new());
        Self { host, outbox, desk: OnceLock::new(), state: Mutex::default(), hasher }
    }

    fn serve(self: Arc<Self>, input: impl BufRead + Send + 'static, mut output: impl Write) -> i32 {
        let reader = self.clone();
        std::thread::spawn(move || reader.read(input));
        while let Some(line) = self.outbox.next() {
            if output.write_all(line.as_bytes()).and_then(|()| output.flush()).is_err() {
                self.outbox.close();
                self.close();
                if let Some(Ok(desk)) = self.desk.get() {
                    desk.settled_within(GRACE);
                }
                return 1;
            }
        }
        i32::from(lock(&self.state).failed)
    }

    /// Reads until the session ends. If this fails, nobody could stop a run any more, so the session ends too.
    fn read(self: Arc<Self>, input: impl BufRead) {
        let result = catch_unwind(AssertUnwindSafe(|| self.follow(input)));
        lock(&self.state).failed = result.is_err();
        self.close();
        if !self.outbox.drained_within(GRACE) {
            (self.host.give_up)();
        }
    }

    fn follow(self: &Arc<Self>, mut input: impl BufRead) {
        let mut frame = Vec::new();
        loop {
            match read_frame(&mut input, &mut frame) {
                Ok(Frame::Complete) => {
                    if !self.command(&frame) {
                        break;
                    }
                }
                Ok(Frame::TooLarge) => self.refuse(None, "frame_too_large"),
                Ok(Frame::End) | Err(_) => break,
            }
            if frame.windows(9).any(|part| part == b"\"set_key\"") {
                // Nobody needs that here any more.
                frame.zeroize();
            }
            // Do not keep the memory of one large frame.
            frame.shrink_to(64 * 1024);
        }
    }

    /// Stops the active run and lets the output end after its last event.
    fn close(&self) {
        if let Some(Ok(desk)) = self.desk.get() {
            // It closes the output once everything has been said.
            return desk.close();
        }
        let mut state = lock(&self.state);
        state.closing = true;
        match &state.active {
            Some(control) => control.stop(),
            None => self.outbox.close(),
        }
    }

    fn reply(&self, body: Body<'_>) {
        if !self.outbox.reply(line(body)) {
            (self.host.give_up)();
        }
    }

    fn refuse(&self, id: Option<&str>, code: &str) {
        self.reply(Body::Error { id, code, retryable: retryable(code) });
    }

    /// Handles one command. Returns false once the session should end.
    fn command(self: &Arc<Self>, frame: &[u8]) -> bool {
        // An array would also deserialize into a struct.
        let text = std::str::from_utf8(frame).ok().filter(|text| text.trim_start().starts_with('{'));
        let Some((text, head)) = text.and_then(|text| Some((text, serde_json::from_str::<Head>(text).ok()?))) else {
            self.refuse(None, "malformed");
            return true;
        };
        let id = head.id.as_ref().and_then(Value::as_str).filter(|id| (1..=ID_BYTES).contains(&id.len()));
        if head.v.as_ref().and_then(Value::as_u64) != Some(VERSION) {
            self.refuse(id, "unsupported_version");
            return true;
        }
        let Some(id) = id else {
            self.refuse(None, "invalid_request");
            return true;
        };
        let open = lock(&self.state).open;
        match head.op.as_ref().and_then(Value::as_str) {
            Some("hello") if open => self.refuse(Some(id), "already_open"),
            Some("hello") => {
                let capabilities = self.capabilities(&head);
                if !head.is_content(&capabilities) {
                    // It can still ask for less.
                    self.refuse(Some(id), "unsupported_capability");
                    return true;
                }
                lock(&self.state).open = true;
                let desk = head.wants("durable").then(|| self.desk.get_or_init(|| self.save(&capabilities)));
                let (durable, capabilities, code): (_, &[_], _) = match desk {
                    Some(Ok(_)) => (true, &capabilities, None),
                    None => (false, &capabilities, None),
                    Some(Err(code)) => (false, &["shutdown"], Some(*code)),
                };
                let Host { demo, auth_methods, provider, .. } = *self.host;
                self.reply(Body::Ready { id, demo, durable, auth_methods, provider, capabilities, code });
            }
            _ if !open => self.refuse(Some(id), "hello_required"),
            Some("shutdown") => {
                self.reply(Body::Ack { id, run: None, state: "closing", reason: None, settings: None });
                return false;
            }
            op if let Some(desk) = self.desk.get() => {
                if let Err(code) = desk.as_ref().map_err(|code| *code).and_then(|desk| desk.command(id, op, text)) {
                    self.refuse(Some(id), code);
                }
            }
            Some("start") => match serde_json::from_str::<Start>(text) {
                Ok(start) if !start.prompt.trim().is_empty() => self.start(start),
                _ => self.refuse(Some(id), "invalid_request"),
            },
            Some("stop") => match serde_json::from_str::<Stop>(text) {
                Ok(stop) => self.stop(id, &stop.run),
                Err(_) => self.refuse(Some(id), "invalid_request"),
            },
            _ => self.refuse(Some(id), "unsupported_operation"),
        }
        true
    }

    /// What the host can use of what it has asked for. Whatever a model does for it takes a conversation that is saved
    /// and that can wait for somebody.
    fn capabilities(&self, head: &Head) -> Vec<&'static str> {
        if !head.wants("durable") {
            return vec!["start", "stop", "shutdown", "cost_limit"];
        }
        let recovers = head.wants("recovery");
        let mut all = durable::capabilities(recovers).to_vec();
        if recovers {
            let is_there = head.wants("workspace");
            let executes = is_there && head.wants(workspace::EXECUTION) && (self.host.executes)();
            all.extend(head.wants("web").then_some("web"));
            let wants = |name: &str| {
                let is_for_all = match name {
                    "approvals" => head.wants("computation") || head.wants("delegation"),
                    _ => name == "models" || durable::MORE.contains(&name),
                };
                head.wants(name) && (is_there || is_for_all)
            };
            all.extend(durable::offered(&self.host, wants));
            let can = |name: &str| wants(name) && (!durable::MORE.contains(&name) || all.contains(&name));
            let documents = workspace::capabilities(can, executes);
            all.extend(documents.into_iter().filter(|one| is_there || matches!(*one, "models" | "approvals")));
        }
        all
    }

    /// Opens the saved conversations of this host. One that does not know that a question can stay open after a failure
    /// never sees that happen.
    fn save(&self, capabilities: &[&'static str]) -> Result<Arc<durable::Desk>, Refusal> {
        let store = (self.host.store)()?;
        let store = if capabilities.contains(&"recovery") { store.recovering() } else { store };
        let store = if capabilities.contains(&"timing") { store.telling_times() } else { store };
        durable::Desk::open(self.host.clone(), self.outbox.clone(), store, capabilities.into()).map_err(|_| "internal")
    }

    fn start(self: &Arc<Self>, start: Start) {
        let id = start.id.clone();
        let limits = limits(start.persist, start.limits);
        // Nothing here is saved, and only a saved question can go on after a limit.
        let Some(limits) = limits.filter(|limits| limits.requests.is_some()) else {
            return self.refuse(Some(&id), "invalid_request");
        };
        let auth = start.auth.as_deref().or(self.host.auth_methods.first().copied());
        let request = (&start.prompt, start.persist, auth, limits.requests, limits.time, limits.cost);
        let request = self.hasher.hash_one(request);

        let mut state = lock(&self.state);
        if let Some(&number) = state.starts.get(&id) {
            let run = &state.runs[number];
            if run.request != request {
                return self.refuse(Some(&id), "conflict");
            }
            return self.reply(Body::Accepted {
                id: &id,
                run: &name(number),
                conversation: None,
                seq: 1,
                auth: run.auth,
                state: Some(if run.ended.is_some() { "finished" } else { "active" }),
                reason: run.ended.map(word),
                settings: None,
            });
        }
        if state.active.is_some() {
            return self.refuse(Some(&id), "busy");
        }
        if state.runs.len() >= RUNS {
            return self.refuse(Some(&id), "session_full");
        }
        // Nothing is running, so there is nothing a slow lookup could keep from being stopped.
        let connection = match (self.host.open)(&Pick { auth: start.auth.as_deref(), ..Pick::default() }) {
            Ok(connection) => connection,
            Err(code) => return self.refuse(Some(&id), code),
        };
        if start.persist && !connection.traits.tools {
            return self.refuse(Some(&id), "persist_unsupported");
        }
        if let Err(code) = connection.allows(&limits) {
            return self.refuse(Some(&id), code);
        }
        let number = state.runs.len();
        let auth = self.host.auth_methods.iter().copied().find(|method| Some(*method) == auth);
        let control = Arc::new(Control::with_clock(start.persist, limits, self.host.clock.clone()));
        let (session, shared) = (self.clone(), control.clone());
        let work = move || session.run(number, start.prompt, connection, &shared);
        if std::thread::Builder::new().spawn(work).is_err() {
            return self.refuse(Some(&id), "internal");
        }
        state.runs.push(Run { request, auth, ended: None });
        state.starts.insert(id.clone(), number);
        state.active = Some(control);
        let (run, conversation, state, reason) = (&name(number), None, None, None);
        self.outbox.boundary(line(Body::Accepted {
            id: &id,
            run,
            conversation,
            seq: 1,
            auth,
            state,
            reason,
            settings: None,
        }));
    }

    fn stop(&self, id: &str, run: &str) {
        let state = lock(&self.state);
        let known = state.runs.iter().enumerate().rev().find(|(number, _)| name(*number) == run);
        let Some((_, Run { ended, .. })) = known else {
            return self.refuse(Some(id), "unknown_run");
        };
        // The flag changes first. The acknowledgement may have to wait for the host to read.
        if ended.is_none()
            && let Some(control) = &state.active
        {
            control.stop();
        }
        self.reply(Body::Ack {
            id,
            run: Some(run),
            state: if ended.is_some() { "finished" } else { "stopping" },
            reason: ended.map(word),
            settings: None,
        });
    }

    fn run(&self, number: usize, prompt: String, mut connection: Connection, control: &Control) {
        // Whoever started this thread keeps the lock until the run has been announced.
        drop(lock(&self.state));
        let run = &name(number);
        let mut seq = 1;
        let outbox = self.outbox.clone();
        let _wake = control.cancel().on_trip(move || outbox.wake());
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let job = Job { provider: &mut *connection.provider, checker: connection.checker, control, journal: None };
            engine::run(&mut Conversation::default(), prompt, job, &mut |event| {
                let mut send = |body: &dyn Fn(u64) -> String| {
                    if self.outbox.text(body(seq + 1), control.cancel()) {
                        seq += 1;
                    }
                };
                match event {
                    Event::Text(text) => {
                        for delta in pieces(text, DELTA_BYTES) {
                            send(&|seq| line(Body::Text { run, seq, delta }));
                        }
                    }
                    Event::Check { call, name, result } => send(&|seq| {
                        line(Body::Check {
                            run,
                            seq,
                            call,
                            name,
                            accepted: result.accepted,
                            summary: &result.summary,
                            evidence: result.evidence.as_deref(),
                        })
                    }),
                    Event::Attempt(attempt) => send(&|seq| line(Body::Attempt { run, seq, attempt })),
                    // Only a saved run can be amended, and only its host can read what a record leaves out.
                    Event::Amended(_) | Event::Left(_) | Event::Addressed { .. } => {}
                    // Nobody has allowed a search here.
                    Event::Hosted(_) | Event::Rolled(_) | Event::Withheld | Event::Web(_) => {}
                    Event::Drafted(_) | Event::Settled(..) => {}
                }
            })
        }));
        let outcome = outcome.unwrap_or_else(|_| Outcome {
            reason: Reason::Failed,
            answer: String::new(),
            code: Some("internal".into()),
            detail: None,
            evidence: None,
            claims: None,
            unaddressed: 0,
            is_overrun: false,
            is_unresolved: false,
            helped: 0,
            cost: None,
            requests: control.requests(),
            checks: 0,
            attempts: 0,
            idle: Idle::default(),
            begins: 0,
            draft: None,
            is_open: false,
            is_lost: false,
        });
        // The run stops being active in the same step that makes its end visible.
        let mut state = lock(&self.state);
        state.runs[number].ended = Some(outcome.reason);
        state.active = None;
        self.outbox.boundary(line(Body::Finished {
            run,
            seq: seq + 1,
            reason: word(outcome.reason),
            code: outcome.code.as_deref(),
            detail: outcome.detail.as_deref(),
            evidence: outcome.evidence.as_deref(),
            requests: outcome.requests,
            checks: outcome.checks,
            attempts: outcome.attempts,
            dollars: outcome.cost.filter(|_| control.grant().cost.is_some()).map(price::bare),
        }));
        if state.closing {
            self.outbox.close();
        }
    }
}

fn name(number: usize) -> String {
    format!("r{}", number + 1)
}

/// Splits text into pieces of at most `limit` bytes, never inside a character.
fn pieces(mut text: &str, limit: usize) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let (piece, rest) = text.split_at(text.floor_char_boundary(limit));
        text = rest;
        Some(piece)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Failure, Provider, Request, Sample, Show};
    use std::io::{BufReader, Cursor, Read};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Instant;

    const PATIENCE: Duration = Duration::from_secs(30);

    /// Returns at most `step` bytes per read, whatever is asked for.
    struct Trickle<R>(R, usize);

    impl<R: Read> Read for Trickle<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let length = buffer.len().min(self.1);
            self.0.read(&mut buffer[..length])
        }
    }

    #[test]
    fn frames_do_not_depend_on_how_they_arrive() {
        let exact = vec![b'x'; FRAME_BYTES];
        let input =
            [&b"one\r\n\ntwo\n"[..], &exact, b"\r\n", &exact, b"y\n", &exact, &exact, &exact, b"\nend\nunfinished"];
        let input = input.concat();
        for step in [1, 2, 3, 4095, 8192, usize::MAX] {
            // A small buffer moves the pieces across every boundary.
            let mut reader = BufReader::with_capacity(8191, Trickle(Cursor::new(&input), step));
            let mut frame = Vec::new();
            let mut next = || match read_frame(&mut reader, &mut frame).unwrap() {
                Frame::Complete => format!("{} {}", frame.len(), String::from_utf8_lossy(&frame[..frame.len().min(3)])),
                Frame::TooLarge => {
                    assert!(frame.capacity() <= FRAME_BYTES * 2);
                    "too large".into()
                }
                Frame::End => "end".into(),
            };
            let seen: Vec<_> = std::iter::repeat_with(&mut next).take(8).collect();
            let expected = ["3 one", "0 ", "3 two", "1048576 xxx", "too large", "too large", "3 end", "end"];
            assert_eq!(seen, expected, "step {step}");
        }
    }

    #[test]
    fn long_text_is_split_between_characters() {
        let text = "aé🦀".repeat(10);
        for limit in 4..12 {
            let parts: Vec<_> = pieces(&text, limit).collect();
            assert!(parts.iter().all(|part| !part.is_empty() && part.len() <= limit));
            assert_eq!(parts.concat(), text);
        }
        assert_eq!(pieces("", 4).count(), 0);
    }

    /// Emits text until it is cancelled, and reports when it has offered more than the queue can hold.
    struct Flood(Sender<&'static str>);

    impl Provider for Flood {
        fn sample(
            &mut self,
            _: &Request<'_>,
            cancel: &Cancel,
            text: &mut dyn FnMut(Show<'_>),
        ) -> Result<Sample, Failure> {
            // Large pieces, so that the text alone fills the queue as soon as text and framing together do.
            let piece = "x".repeat(16_000);
            for number in 0.. {
                if cancel.tripped() {
                    break;
                }
                if number == TEXT_BYTES / piece.len() {
                    self.0.send("overflowing").unwrap();
                }
                text(Show::Text(&piece));
            }
            self.0.send("stopped").unwrap();
            Err(Failure::new(Reason::Stopped, "stopped"))
        }
    }

    /// An output that accepts nothing until its host starts to read.
    struct Stalled {
        reading: Receiver<()>,
        started: bool,
        bytes: Vec<u8>,
    }

    impl Write for Stalled {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if !self.started {
                self.reading.recv_timeout(PATIENCE).map_err(io::Error::other)?;
                self.started = true;
            }
            self.bytes.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Typed(Receiver<Vec<u8>>);

    impl Read for Typed {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let line = self.0.recv().unwrap_or_default();
            buffer[..line.len()].copy_from_slice(&line);
            Ok(line.len())
        }
    }

    fn connection(provider: Box<dyn Provider + Send>) -> Connection {
        let traits = crate::provider::Traits { tools: true, ..Default::default() };
        Connection {
            label: String::new(),
            native: Err("native_unavailable"),
            name: String::new(),
            auth: None,
            payer: None,
            party: None,
            effort: None,
            rejected_effort: None,
            traits,
            unpriced: Some("cost_unsupported"),
            suggestion: "",
            provider,
            checker: None,
        }
    }

    fn host(signal: Sender<&'static str>, give_up: fn()) -> Host {
        Host {
            demo: true,
            auth_methods: &[],
            provider: None,
            vendor: None,
            executes: Box::new(|| false),
            open: Box::new(move |_| {
                let provider = Box::new(Flood(signal.clone()));
                Ok(connection(provider))
            }),
            party: Box::new(|_| Err("internal")),
            place: Box::new(|| None),
            accounts: None,
            store: Box::new(|| Err("internal")),
            clock: Arc::new(Instant::now),
            give_up,
        }
    }

    /// Fills the queue while the host is not reading, ends the run with `end`, and returns the output.
    fn stall(end: Option<&str>) -> String {
        let ((signal, signals), (send, typed), (read, reading)) = (channel(), channel(), channel());
        let session = Arc::new(Session::new(host(signal, || panic!("gave up"))));
        let command = |line: &str| send.send(format!("{line}\n").into_bytes()).unwrap();
        let serving = std::thread::spawn({
            let session = session.clone();
            move || {
                let mut output = Stalled { reading, started: false, bytes: Vec::new() };
                assert_eq!(session.serve(BufReader::new(Typed(typed)), &mut output), 0);
                String::from_utf8(output.bytes).unwrap()
            }
        });
        command(r#"{"v":1,"op":"hello","id":"h1"}"#);
        command(r#"{"v":1,"op":"start","id":"s1","prompt":"go"}"#);
        assert_eq!(signals.recv_timeout(PATIENCE), Ok("overflowing"));
        // This only gives a missing limit time to show. The outcome does not depend on it.
        std::thread::sleep(Duration::from_millis(30));
        assert!(lock(&session.outbox.queue).most_text_bytes <= TEXT_BYTES, "the queue has no limit");
        match end {
            Some(line) => command(line),
            None => drop(send),
        }
        assert_eq!(signals.recv_timeout(PATIENCE), Ok("stopped"), "the run is still waiting for the host");
        read.send(()).unwrap();
        let output = serving.join().unwrap();
        // The host can be told that this closes before or after that.
        let last = output.lines().rfind(|line| !line.contains(r#""event":"ack""#)).unwrap();
        assert!(last.contains(r#""reason":"stopped""#), "{output}");
        output
    }

    #[test]
    fn stop_reaches_a_run_whose_host_is_not_reading() {
        let output = stall(Some(
            "{\"v\":1,\"op\":\"stop\",\"id\":\"c1\",\"run\":\"r1\"}\n{\"v\":1,\"op\":\"shutdown\",\"id\":\"q1\"}",
        ));
        assert!(output.contains(r#"{"v":1,"event":"ack","id":"c1","run":"r1","state":"stopping"}"#));
    }

    #[test]
    fn end_of_input_reaches_a_run_whose_host_is_not_reading() {
        stall(None);
    }

    /// Answers every request at once, and fails badly at the one with this number.
    struct Quick(u32);

    impl Provider for Quick {
        fn sample(&mut self, _: &Request<'_>, _: &Cancel, text: &mut dyn FnMut(Show<'_>)) -> Result<Sample, Failure> {
            self.0 = self.0.wrapping_sub(1);
            if self.0 == 0 {
                std::panic::resume_unwind(Box::new(()));
            }
            text(Show::Text("Hello!"));
            Ok(Sample { text: format!("Hello {}!", self.0), ..Sample::default() })
        }
    }

    fn quick(fails_at: u32) -> Host {
        let (signal, _) = channel();
        let open = move |_: &Pick<'_>| {
            let provider = Box::new(Quick(fails_at));
            Ok(connection(provider))
        };
        Host { open: Box::new(open), ..host(signal, || panic!("gave up")) }
    }

    /// Waits for something that another thread is about to do.
    fn until(what: &str, is_true: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_true() {
            assert!(start.elapsed() < PATIENCE, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_host_that_reads_can_send_as_many_commands_as_it_likes() {
        const COMMANDS: usize = 3 * REPLY_BYTES / 60;
        let (read, reading) = channel();
        let session = Arc::new(Session::new(quick(0)));
        let serving = std::thread::spawn({
            let session = session.clone();
            move || {
                let mut output = Stalled { reading, started: false, bytes: Vec::new() };
                assert_eq!(session.serve(Cursor::new(b"{}\n".repeat(COMMANDS)), &mut output), 0);
                String::from_utf8(output.bytes).unwrap()
            }
        });
        // It is only a little slower than whoever answers.
        until("the replies never fill the queue", || lock(&session.outbox.queue).reply_bytes > REPLY_BYTES - 100);
        std::thread::sleep(Duration::from_millis(30));
        read.send(()).unwrap();
        assert_eq!(serving.join().unwrap().lines().count(), COMMANDS);
    }

    #[test]
    fn a_run_is_announced_after_the_end_of_the_one_before() {
        let ((send, typed), (read, reading)) = (channel(), channel());
        let session = Arc::new(Session::new(quick(0)));
        let serving = std::thread::spawn({
            let session = session.clone();
            move || {
                let mut output = Stalled { reading, started: false, bytes: Vec::new() };
                assert_eq!(session.serve(BufReader::new(Typed(typed)), &mut output), 0);
                String::from_utf8(output.bytes).unwrap()
            }
        });
        let command = |line: &str| send.send(format!("{line}\n").into_bytes()).unwrap();
        command(r#"{"v":1,"op":"hello","id":"h1"}"#);
        for number in 1..=2 {
            command(&format!(r#"{{"v":1,"op":"start","id":"s{number}","prompt":"go"}}"#));
            until("the run never ends", || {
                let state = lock(&session.state);
                state.runs.len() == number && state.active.is_none()
            });
        }
        drop(send);
        read.send(()).unwrap();
        let output = serving.join().unwrap();
        let order: Vec<String> = output
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .map(|event| format!("{} {}", event["event"].as_str().unwrap(), event["run"].as_str().unwrap_or("-")))
            .collect();
        let expected = ["ready -", "accepted r1", "text r1", "finished r1", "accepted r2", "text r2", "finished r2"];
        assert_eq!(order, expected);
    }

    #[test]
    fn a_reader_that_fails_ends_the_session() {
        let open = |_: &Pick<'_>| -> Result<Connection, &'static str> { std::panic::resume_unwind(Box::new(())) };
        let host = Host { open: Box::new(open), ..quick(0) };
        let ((done, status), (_send, typed)) = (channel(), channel());
        _send.send(b"{\"v\":1,\"op\":\"hello\",\"id\":\"h1\"}\n".to_vec()).unwrap();
        _send.send(b"{\"v\":1,\"op\":\"start\",\"id\":\"s1\",\"prompt\":\"go\"}\n".to_vec()).unwrap();
        std::thread::spawn(move || done.send(serve(BufReader::new(Typed(typed)), io::sink(), host)));
        // The host has not closed its side. Nobody would answer it any more.
        assert_eq!(status.recv_timeout(PATIENCE / 3), Ok(1));
    }

    #[test]
    fn a_host_learns_how_many_requests_a_run_has_sent() {
        let end = |requests, checks, attempts| {
            let (code, detail, evidence) = (None, None, None);
            let (run, reason, dollars) = ("r1", "x", None);
            line(Body::Finished { run, seq: 2, reason, code, detail, evidence, requests, checks, attempts, dollars })
        };
        let plain = "{\"v\":1,\"event\":\"finished\",\"run\":\"r1\",\"seq\":2,\"reason\":\"x\"";
        assert_eq!(end(1, 0, 1), format!("{plain}}}\n"));
        assert_eq!(end(0, 0, 0), format!("{plain},\"requests\":0}}\n"));
        assert_eq!(end(2, 1, 2), format!("{plain},\"requests\":2,\"checks\":1,\"attempts\":2}}\n"));

        // Even if the run fails in a way that nobody has thought of.
        let input = concat!(
            "{\"v\":1,\"op\":\"hello\",\"id\":\"h1\"}\n",
            "{\"v\":1,\"op\":\"start\",\"id\":\"s1\",\"prompt\":\"go\",\"persist\":true}\n",
        );
        let ((send, typed), mut output) = (channel(), Vec::new());
        send.send(input.into()).unwrap();
        let session = Arc::new(Session::new(quick(3)));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                until("the run never ends", || {
                    let state = lock(&session.state);
                    state.runs.len() == 1 && state.active.is_none()
                });
                drop(send);
            });
            assert_eq!(session.clone().serve(BufReader::new(Typed(typed)), &mut output), 0);
        });
        let output = String::from_utf8(output).unwrap();
        let end = r#""reason":"failed","code":"internal","requests":3}"#;
        assert!(output.trim_end().ends_with(end), "{output}");
    }

    #[test]
    fn a_host_that_only_writes_is_given_up() {
        static GAVE_UP: AtomicBool = AtomicBool::new(false);
        let ((signal, _signals), (send, typed), (read, reading)) = (channel(), channel(), channel());
        let host = host(signal, || GAVE_UP.store(true, Ordering::SeqCst));
        let serving = std::thread::spawn(move || {
            serve(BufReader::new(Typed(typed)), Stalled { reading, started: false, bytes: Vec::new() }, host)
        });
        for _ in 0..2 * REPLY_BYTES / 60 {
            send.send(b"{}\n".to_vec()).unwrap();
        }
        let start = Instant::now();
        while !GAVE_UP.load(Ordering::SeqCst) {
            assert!(start.elapsed() < PATIENCE, "replies pile up without a limit");
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(send);
        read.send(()).unwrap();
        serving.join().unwrap();
    }
}
