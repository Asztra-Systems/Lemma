//! Keeps a run in the [store](crate::store) while it goes on.
//!
//! Text comes in small pieces and is kept in larger ones: a thread takes whatever has gathered a few times a second.
//! Everything that decides what happens next is kept at once, together with all the text before it.

use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::cancel::{Cancel, lock};
use crate::engine::{
    self, Clock, Control, Conversation, Entry, Event, Failure, Item, Job, Journal, Limits, Origin, Outcome, Provider,
    Tools, Work,
};
use crate::price;
use crate::store::{self, Change, End, Held, Owned, Question, Receipt, Refusal, STOPPING, Status, Store, Wall, word};
use crate::turn::{Grant, Reason};
use crate::vault::opaque;
use crate::web::Stage;

/// How long text may gather before it is kept, and how much of it. The first piece never waits.
const GATHER: Duration = Duration::from_millis(25);
const PIECE_BYTES: usize = 16 * 1024;
/// If the disk is this far behind, the run waits for it.
const WAITING_BYTES: usize = 256 * 1024;

/// What a run shows, as it is kept.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Body<'a> {
    Text {
        delta: &'a str,
        /// When the answer begins here, if anybody wants to know.
        #[serde(skip_serializing_if = "Option::is_none")]
        at: Option<i64>,
    },
    Check {
        call: &'a str,
        name: &'a str,
        accepted: bool,
        summary: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        evidence: Option<&'a str>,
    },
    Attempt {
        attempt: u32,
    },
    Amended {
        text: &'a str,
    },
    /// How the model says it has dealt with an addition.
    Addressed {
        item: u64,
        how: &'a str,
    },
    /// The model reads a record from here on, and no longer everything up to this item.
    Condensed {
        item: u64,
    },
    /// The provider has looked around in public.
    Research {
        act: &'a str,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        queries: &'a [String],
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pattern: Option<&'a str>,
        /// How many places it has brought, if the provider says so.
        #[serde(skip_serializing_if = "Option::is_none")]
        found: Option<u32>,
    },
    /// The last replies brought nothing new, so the next one has to do without tools.
    Withheld,
    /// The run can go on, but only if somebody asks for it.
    Paused {
        /// Only if this is not about the account and nobody has paused it.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'a str>,
        #[serde(flatten)]
        end: Tally<'a>,
    },
    Finished {
        reason: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        evidence: Option<&'a str>,
        #[serde(flatten)]
        end: Tally<'a>,
    },
}

#[derive(Serialize)]
struct Tally<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    requests: u32,
    checks: u32,
    attempts: u32,
    /// How long it was worked on, in milliseconds. What it has waited for somebody is not in there.
    #[serde(skip_serializing_if = "Option::is_none")]
    worked_ms: Option<i64>,
    /// Only if there was a limit to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    dollars: Option<String>,
    /// How many additions nobody has dealt with, if there are any.
    #[serde(skip_serializing_if = "Option::is_none")]
    unaddressed: Option<u32>,
    /// Work that can be used although there is no answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    provisional: Option<Value>,
}

fn written(body: &Body<'_>) -> String {
    serde_json::to_string(body).expect("plain data")
}

/// Rings when a run has something new to show.
#[derive(Default)]
pub struct Bell {
    rung: Mutex<u64>,
    changed: Condvar,
}

impl Bell {
    pub fn ring(&self) {
        *lock(&self.rung) += 1;
        self.changed.notify_all();
    }

    /// Waits until this has rung again since `heard`, but not for longer than this.
    pub fn wait(&self, heard: u64, time: Duration) -> u64 {
        let wait = self.changed.wait_timeout_while(lock(&self.rung), time, |rung| *rung == heard);
        *wait.unwrap_or_else(PoisonError::into_inner).0
    }
}

/// A question under the name that it keeps, however often somebody tries to submit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub submission: String,
    pub text: String,
}

impl Message {
    pub fn new(text: String) -> std::io::Result<Self> {
        Ok(Self { submission: opaque()?, text })
    }

    pub fn question(&self, persist: bool, limits: Limits) -> Question<'_> {
        Question { submission: &self.submission, request: "{}", prompt: &self.text, persist, limits }
    }
}

pub struct Recorder {
    store: Arc<Mutex<Store>>,
    owned: Owned,
    /// Whoever works on the conversation has this for as long as that takes.
    held: Weak<Held>,
    clock: Clock,
    begun: Instant,
    deadline: Option<Instant>,
    pending: Mutex<Pending>,
    changed: Condvar,
    bell: Arc<Bell>,
    /// Says what time it is, for a store that wants to know when an answer has begun.
    wall: Option<Wall>,
}

/// Nobody holds this while the disk is busy, because Stop would have to wait for that as well.
#[derive(Default)]
struct Pending {
    news: News,
    /// Comes after the events.
    text: String,
    /// When that has begun, until somebody has been told.
    at: Option<i64>,
    /// This attempt has said something.
    has_said: bool,
    is_over: bool,
    /// Whatever could not be saved has gone back to whoever wanted it.
    is_settled: bool,
    /// Runs of helpers whose result is in what is kept next.
    told: Vec<i64>,
}

#[derive(Default)]
struct News {
    events: Vec<String>,
    amendments: Vec<String>,
    questions: Vec<Message>,
    /// The names of queued questions that nobody wants any more.
    dropped: Vec<String>,
    persist: Option<bool>,
    /// What Persist may use, if it has been on.
    limits: Option<Limits>,
    is_stopping: bool,
    receipts: Vec<Receipt>,
}

impl News {
    fn is_empty(&self) -> bool {
        self.events.is_empty() && !self.has_more()
    }

    /// Whether there is something besides events.
    fn has_more(&self) -> bool {
        let is_quiet = self.amendments.is_empty() && self.questions.is_empty() && self.receipts.is_empty();
        !is_quiet || !self.dropped.is_empty() || self.persist.is_some() || self.is_stopping
    }
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.news.is_empty() && self.text.is_empty()
    }

    fn take(&mut self) -> News {
        self.settle();
        std::mem::take(&mut self.news)
    }

    /// Puts back what could not be kept, before everything that has come since.
    fn restore(&mut self, news: News) {
        self.news.events.splice(0..0, news.events);
        self.news.amendments.splice(0..0, news.amendments);
        self.news.questions.splice(0..0, news.questions);
        self.news.dropped.splice(0..0, news.dropped);
        self.news.receipts.splice(0..0, news.receipts);
        self.news.persist = self.news.persist.or(news.persist);
        self.news.limits = news.limits.or(self.news.limits);
        self.news.is_stopping |= news.is_stopping;
    }

    /// Turns the text into events. It is never split inside a character.
    fn settle(&mut self) {
        let mut rest = self.text.as_str();
        while !rest.is_empty() {
            let (delta, others) = rest.split_at(rest.floor_char_boundary(PIECE_BYTES));
            self.news.events.push(written(&Body::Text { delta, at: self.at.take() }));
            rest = others;
        }
        self.text.clear();
        self.text.shrink_to(PIECE_BYTES);
    }
}

impl Recorder {
    pub fn owned(&self) -> Owned {
        self.owned
    }

    /// Keeps what this owner does. The clock says how much time passes, and the store knows when that began.
    /// It does not look into the store, which whoever begins the next question may be holding.
    pub fn new(store: Arc<Mutex<Store>>, owned: Owned, held: &Arc<Held>, clock: Clock, bell: Arc<Bell>) -> Self {
        let (begun, pending, changed) = (clock(), Mutex::default(), Condvar::new());
        let held = Arc::downgrade(held);
        let mut new = Self { store, owned, held, clock, begun, deadline: None, pending, changed, bell, wall: None };
        new.deadline = owned.deadline.and_then(|deadline| new.moment(deadline));
        new
    }

    /// From here on it says when an answer has begun, by this clock.
    pub fn telling(self, wall: Option<Wall>) -> Self {
        Self { wall, ..self }
    }

    /// What the user can change. The time that was set at the beginning is all there is, however often a run goes on.
    pub fn control(&self, persist: bool, limits: &Limits, amendments: Vec<String>) -> Control {
        let grant = Grant { cost: limits.cost, ..Grant::new(persist, limits.requests, self.deadline) };
        Control::with(grant, amendments, self.clock.clone(), (self.begun, self.owned.since))
    }

    /// Does what is left of a run, and keeps it all the while.
    pub fn work(
        self: &Arc<Self>,
        conversation: &mut Conversation,
        work: Work,
        (provider, checker): (&mut dyn Provider, Option<&dyn Tools>),
        control: &Control,
        emit: &mut dyn FnMut(Event<'_>),
    ) -> Outcome {
        /// Whatever happens, nobody goes on waiting for more.
        struct Over<'a>(&'a Recorder);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                self.0.close();
            }
        }
        let over = Over(self);
        let gathering = self.gather();
        if gathering.is_err() {
            // Then text is kept with whatever comes next, and nobody waits for a thread that is not there.
            self.close();
        }
        let job = Job { provider, checker, control, journal: Some(&**self) };
        let outcome = engine::go_on(conversation, work, job, &mut |event| {
            self.show(&event, control.cancel());
            emit(event);
        });
        drop(over);
        let _ = gathering.map(JoinHandle::join);
        outcome
    }

    /// Keeps text while the run waits for more. This ends with [`Recorder::close`].
    fn gather(self: &Arc<Self>) -> std::io::Result<JoinHandle<()>> {
        let recorder = self.clone();
        std::thread::Builder::new().spawn(move || {
            loop {
                let pending = lock(&recorder.pending);
                let is_idle = |pending: &mut Pending| !pending.is_over && pending.is_empty();
                let pending = recorder.changed.wait_while(pending, is_idle).unwrap_or_else(PoisonError::into_inner);
                if pending.is_over {
                    return;
                }
                drop(pending);
                // If this does not work, the next step that matters tries again, and says so if that fails as well.
                let _ = recorder.flush();
                let is_little = |pending: &mut Pending| !pending.is_over && pending.text.len() < PIECE_BYTES;
                drop(recorder.changed.wait_timeout_while(lock(&recorder.pending), GATHER, is_little));
            }
        })
    }

    fn close(&self) {
        lock(&self.pending).is_over = true;
        self.changed.notify_all();
    }

    /// Keeps what has gathered. Once this returns, it is on the disk.
    pub fn flush(&self) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let mut pending = lock(&self.pending);
        if pending.is_settled {
            return Err("superseded");
        }
        let news = pending.take();
        drop(pending);
        self.changed.notify_all();
        if news.is_empty() {
            return Ok(());
        }
        let result = self.publish(&mut store, &news);
        if result.is_err() {
            self.put_back(news);
        }
        drop(store);
        self.bell.ring();
        result
    }

    /// Tries again later. If the process does not live that long, at least a stop is not lost.
    fn put_back(&self, news: News) {
        if news.is_stopping
            && let Some(held) = self.held.upgrade()
        {
            held.sync();
        }
        lock(&self.pending).restore(news);
    }

    fn publish(&self, store: &mut Store, news: &News) -> Result<(), Refusal> {
        let questions: Vec<_> =
            news.questions.iter().map(|message| message.question(false, Limits::standard(false))).collect();
        let News { events, amendments, dropped, persist, limits, is_stopping, receipts, .. } = news;
        let (persist, limits, is_stopping, questions) = (*persist, *limits, *is_stopping, &questions);
        let news = store::News { events, amendments, questions, dropped, persist, limits, is_stopping, receipts };
        store.publish(&self.owned, &news).map(drop)
    }

    /// Takes in what the run shows.
    pub fn show(&self, event: &Event<'_>, cancel: &Cancel) {
        let mut pending = lock(&self.pending);
        let body = match event {
            Event::Text(text) => {
                while pending.text.len() > WAITING_BYTES && !cancel.tripped() && !pending.is_over {
                    let wait = self.changed.wait_timeout(pending, GATHER);
                    pending = wait.unwrap_or_else(PoisonError::into_inner).0;
                }
                let was_empty = pending.is_empty();
                if !pending.has_said && !text.trim().is_empty() {
                    pending.has_said = true;
                    pending.at = self.wall.as_ref().map(|wall| wall());
                }
                pending.text.push_str(text);
                if was_empty || pending.text.len() >= PIECE_BYTES {
                    self.changed.notify_all();
                }
                return;
            }
            Event::Check { call, name, result } => Body::Check {
                call,
                name,
                accepted: result.accepted,
                summary: &result.summary,
                evidence: result.evidence.as_deref(),
            },
            Event::Attempt(attempt) => Body::Attempt { attempt: *attempt },
            Event::Amended(text) | Event::Left(text) => Body::Amended { text },
            Event::Addressed { item, how } => Body::Addressed { item: *item, how },
            Event::Rolled(item) => Body::Condensed { item: *item },
            Event::Withheld => Body::Withheld,
            // What has only begun is of interest while it lasts.
            Event::Web(act) if act.stage == Stage::Begun => return,
            Event::Web(act) => Body::Research {
                act: act.what.word(),
                failed: act.stage == Stage::Failed,
                queries: &act.queries,
                url: act.url.as_deref(),
                pattern: act.pattern.as_deref(),
                found: act.found,
            },
            Event::Hosted(event) => {
                pending.settle();
                pending.news.events.push((*event).to_owned());
                return;
            }
            // What a request has used is kept with the request, and where a draft is with the work.
            Event::Drafted(_) | Event::Settled(..) => return,
        };
        // What is kept next takes this along.
        pending.settle();
        pending.has_said &= !matches!(event, Event::Attempt(_));
        pending.news.events.push(written(&body));
    }

    /// Saves a question that is to follow this one.
    pub fn queue(&self, message: Message) {
        lock(&self.pending).news.questions.push(message);
        self.changed.notify_all();
    }

    /// Takes back a question that was to follow this one.
    pub fn drop_queued(&self, submission: String) {
        lock(&self.pending).news.dropped.push(submission);
        self.changed.notify_all();
    }

    /// Adds a queued question to this one instead of asking it later. Both happen or neither does. Returns false if the
    /// run cannot take it any more. Then it stays in the queue.
    pub fn promote(&self, control: &Control, message: &Message) -> bool {
        let mut pending = lock(&self.pending);
        let is_taken = control.amend(&message.text);
        if is_taken {
            pending.news.amendments.push(message.text.clone());
            pending.news.dropped.push(message.submission.clone());
            self.changed.notify_all();
        }
        is_taken
    }

    /// Takes back an addition that has not been saved. No request contains it then. Returns false if there is none left.
    pub fn retract(&self, text: &str) -> bool {
        let mut pending = lock(&self.pending);
        let found = pending.news.amendments.iter().position(|amendment| amendment == text);
        found.map(|index| pending.news.amendments.remove(index)).is_some()
    }

    /// Takes everything that this could not save before the run was over: what was added, and the names of what was to
    /// leave the queue. Nobody else tries that again.
    pub fn unsaved(&self) -> (Vec<String>, Vec<String>) {
        // Whoever is saving something right now either succeeds or puts it back first.
        let _store = lock(&self.store);
        let mut pending = lock(&self.pending);
        pending.is_settled = true;
        let news = &mut pending.news;
        (std::mem::take(&mut news.amendments), std::mem::take(&mut news.dropped))
    }

    /// Adds to the question, both here and in the store. Returns false if the run cannot take it any more.
    pub fn amend(&self, control: &Control, text: &str, receipt: Option<Receipt>) -> bool {
        let mut pending = lock(&self.pending);
        // No request can contain it before this lets go, because that has to be kept first.
        let is_taken = control.amend(text);
        if is_taken {
            pending.news.amendments.push(text.to_owned());
            pending.news.receipts.extend(receipt);
            self.changed.notify_all();
        }
        is_taken
    }

    /// Stops the run at once, and keeps that somebody wanted this. The store can take long, or never get to it, so this
    /// does not depend on it.
    pub fn stop(&self, control: &Control) {
        control.stop();
        if let Some(held) = self.held.upgrade() {
            held.stop(self.owned.run);
        }
        lock(&self.pending).news.is_stopping = true;
        self.changed.notify_all();
    }

    /// Turns Persist on or off, both here and in the store.
    pub fn set_persist(&self, control: &Control, on: bool, limits: &Limits) {
        let mut pending = lock(&self.pending);
        control.set_persist(on, limits);
        pending.news.persist = Some(on);
        pending.news.limits = pending.news.limits.or(on.then_some(*limits));
        self.changed.notify_all();
    }

    /// Keeps that the web is off from now on. A run that cannot save this now does so with its next step.
    pub fn seal(&self) -> Result<(), Refusal> {
        lock(&self.store).seal(&self.owned)
    }

    pub fn receive(&self, receipt: Receipt) {
        lock(&self.pending).news.receipts.push(receipt);
        self.changed.notify_all();
    }

    /// Keeps what somebody has changed. Once this returns, nothing begins any more in spite of it, and it outlives this
    /// process.
    pub fn confirm(&self, control: &Control) -> Result<(), Refusal> {
        control.admitted();
        self.flush()
    }

    /// Says that what is kept next has the result of this helper in it. Then nobody tells it a second time.
    pub fn told(&self, helper: i64) {
        lock(&self.pending).told.push(helper);
    }

    /// Whether this command has been carried out and only has to be kept. This is certain only for whoever has the store.
    pub fn is_pending(&self, command: &str) -> bool {
        lock(&self.pending).news.receipts.iter().any(|receipt| receipt.id == command)
    }

    /// The moment here that the store calls by this number.
    pub fn moment(&self, time: i64) -> Option<Instant> {
        self.begun.checked_add(Duration::from_millis((time - self.owned.since).max(0).unsigned_abs()))
    }

    fn time(&self, at: Instant) -> i64 {
        self.owned.since + at.saturating_duration_since(self.begun).as_millis() as i64
    }

    fn write(&self, entry: &Entry<'_>) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let mut pending = lock(&self.pending);
        let (mut news, told) = (pending.take(), std::mem::take(&mut pending.told));
        drop(pending);
        self.changed.notify_all();
        if news.has_more() {
            if let Err(refusal) = self.publish(&mut store, &news) {
                self.put_back(news);
                lock(&self.pending).told = told;
                return Err(refusal);
            }
            news = News::default();
        }
        let shown = news.events.len();
        let now = self.time((self.clock)());
        let active = self.owned.active + now - self.owned.since;
        let worked = Some(active).filter(|_| store.tells_times());
        let has_limit = entry.grant.cost.is_some();
        news.events.extend(entry.ends.map(|outcome| ending(outcome, has_limit, store.recovers(), worked)));
        // An end that had passed before this began must not move.
        let deadline = match entry.grant.deadline {
            deadline if deadline == self.deadline => self.owned.deadline,
            deadline => deadline.map(|deadline| self.time(deadline)),
        };
        let change = Change {
            items: entry.items,
            mood: entry.mood,
            frame: entry.frame,
            work: entry.work,
            deadline,
            now,
            active,
            settled: entry.settled,
            sends: entry.sends,
            told: &told,
            ends: entry.ends.map(|outcome| End {
                status: if outcome.is_open { Status::Paused } else { Status::Finished },
                reason: word(outcome.reason),
                code: outcome.code.as_deref(),
                detail: outcome.detail.as_deref(),
                evidence: outcome.evidence.as_deref(),
            }),
        };
        let result = store.keep(&self.owned, &change, &news.events);
        if let Err(refusal) = result {
            news.events.truncate(shown);
            let mut pending = lock(&self.pending);
            pending.restore(news);
            pending.told = told;
            drop(pending);
            if entry.sends.is_some() && !lock(&self.pending).news.is_stopping {
                // Nothing leaves. If this can still be written down, nobody has to wonder about it later. A run that
                // somebody has stopped does not wait for anything.
                let _ = store.pause(&self.owned, refusal);
            }
        }
        result.map(drop)
    }
}

impl Journal for Recorder {
    fn keep(&self, entry: &Entry<'_>) -> Result<(), Failure> {
        let result = self.write(entry);
        self.bell.ring();
        result.map_err(|refusal| {
            // Whoever has stopped a run has been told that it does not wait for anything.
            Failure::new(if refusal == STOPPING { Reason::Stopped } else { Reason::Paused }, refusal)
        })
    }

    fn read(&self, first: u64, last: u64) -> Result<Vec<(u64, Item)>, Failure> {
        let items = lock(&self.store).items(&self.owned, first, last);
        items.map_err(|refusal| Failure::new(Reason::Paused, refusal))
    }

    fn origin(&self) -> Option<Origin> {
        lock(&self.store).origin(&self.owned)
    }

    fn recovers(&self) -> bool {
        lock(&self.store).recovers()
    }
}

fn ending(outcome: &Outcome, has_limit: bool, recovers: bool, worked: Option<i64>) -> String {
    let Outcome { reason, code, detail, evidence, requests, checks, attempts, .. } = outcome;
    let (requests, checks, attempts) = (*requests, *checks, *attempts);
    let dollars = outcome.cost.filter(|_| has_limit).map(price::bare);
    let unaddressed = Some(outcome.unaddressed).filter(|left| *left > 0);
    let (code, detail) = (code.as_deref(), detail.as_deref());
    let provisional = outcome.draft.filter(|_| recovers).map(store::provisional);
    let worked_ms = worked.filter(|_| !outcome.is_open);
    let end = Tally { code, detail, requests, checks, attempts, worked_ms, dollars, unaddressed, provisional };
    written(&if outcome.is_open {
        Body::Paused { reason: Some(word(*reason)).filter(|_| recovers && *reason != Reason::Paused), end }
    } else {
        Body::Finished { reason: word(*reason), evidence: evidence.as_deref(), end }
    })
}
