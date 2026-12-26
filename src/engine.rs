//! Carries out what [`crate::turn`] decides: sends requests, runs checks and keeps the history.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::cancel::{Cancel, lock};
use crate::turn::{Bound, Grant, Next, Reason, Report, Step, Turn};

pub const CUT_SHORT: &str = "Lemma note: work on the previous message ended early. \
    A reply that was cut short is not part of this conversation.";
pub const PERSIST_ON: &str = "Lemma note: Persist is on for the next message. Keep working on it across attempts until \
    it is settled. An attempt ends when you reply without calling a tool. Once the question is settled, call report \
    with complete and then give the answer. Otherwise end the attempt with what you established, what is still open \
    and the most useful next step. When a check accepts something, cite its evidence ID.";
pub const PERSIST_OFF: &str = "Lemma note: Persist is off again. Earlier notes about further attempts and reports no \
    longer apply. Answer the next message normally.";
pub const NOT_RUN: &str = "Not run. The user's request ended first.";
const UNKNOWN_TOOL: &str = "There is no such tool.";

/// How a model says where a question stands. It is offered with Persist and never counts as evidence.
pub const REPORT: Tool = Tool {
    name: "report",
    about: "Say that the user's question is settled (complete), or that nothing but the user can remove what stands in \
        the way (blocked). Do not call it while there is something left to try.",
    schema: r#"{"type":"object","properties":{"status":{"type":"string","enum":["complete","blocked"]}},"required":["status"],"additionalProperties":false}"#,
};
const RECORDED: &str = "Recorded.";
/// Only what follows counts as the answer, so a reference to earlier words would not do.
const ANSWER_NOW: &str = "Recorded. Now write your complete reply to the user without calling a tool, even if you \
    have already written it.";
const TOO_EARLY: &str = "Not recorded. Report again once the other calls have results.";
const NOT_RECORDED: &str = "Not recorded. The status is either complete or blocked.";

/// Where a run reads the time. Tests supply their own.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// One entry of the history. Entries are appended and never rewritten.
#[derive(Debug)]
pub enum Item {
    User(String),
    /// Written by the runtime. Never presented as the user's words.
    Guidance(String),
    /// From here on the model may call this tool.
    Offer(Tool),
    /// A complete provider response, exactly as that provider needs it back.
    Model(Vec<Box<RawValue>>),
    Result {
        call: String,
        output: String,
    },
}

#[derive(Default)]
pub struct Conversation {
    pub items: Vec<Item>,
    /// Work on the last message has not come to its own end yet.
    unanswered: bool,
    /// The history contains guidance about further attempts.
    persisting: bool,
}

impl Conversation {
    fn submit(&mut self, prompt: String, persist: bool) {
        // Somebody tries again after a failure. Nothing has happened since, so the history stays as it is.
        let is_repeated = matches!(self.items.last(), Some(Item::User(last)) if *last == prompt);
        if is_repeated && self.persisting == persist {
            return;
        }
        if std::mem::replace(&mut self.unanswered, true) {
            self.note(CUT_SHORT);
        }
        if persist {
            self.offer(REPORT);
            self.note(PERSIST_ON);
        } else if self.persisting {
            self.note(PERSIST_OFF);
        }
        self.persisting = persist;
        self.items.push(Item::User(prompt));
    }

    /// Tools stay in the history once offered. Taking one back would change what earlier requests contained.
    fn offer(&mut self, tool: Tool) {
        if !self.items.iter().any(|item| matches!(item, Item::Offer(offered) if offered.name == tool.name)) {
            self.items.push(Item::Offer(tool));
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        self.items.push(Item::Guidance(text.into()));
    }

    fn result(&mut self, call: String, output: impl Into<String>) {
        self.items.push(Item::Result { call, output: output.into() });
    }
}

/// A complete request for one check. Fragments never become a `Call`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// One completed provider response.
#[derive(Debug, Default)]
pub struct Sample {
    /// The answer, if this response contains one. Remarks that only accompany a call are not an answer.
    pub text: String,
    /// The model declined, and the text is how it said so.
    pub refused: bool,
    pub calls: Vec<Call>,
    pub replay: Vec<Box<RawValue>>,
}

/// Why a provider could not complete a response.
#[derive(Debug, PartialEq, Eq)]
pub struct Failure {
    pub reason: Reason,
    pub code: Cow<'static, str>,
    /// Helps to trace the failure, such as an HTTP status. Contains nothing private.
    pub detail: Option<String>,
}

impl Failure {
    pub fn new(reason: Reason, code: impl Into<Cow<'static, str>>) -> Self {
        Self { reason, code: code.into(), detail: None }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tool {
    pub name: &'static str,
    pub about: &'static str,
    /// JSON Schema for the arguments.
    pub schema: &'static str,
}

pub struct Request<'a> {
    pub items: &'a [Item],
    pub deadline: Option<Instant>,
}

pub trait Provider {
    /// Sends one request and blocks until its response is complete. Must return promptly once `cancel` trips.
    fn sample(&mut self, request: &Request<'_>, cancel: &Cancel, text: &mut dyn FnMut(&str))
    -> Result<Sample, Failure>;
}

/// The recorded outcome of one check.
pub struct Checked {
    pub accepted: bool,
    /// Identifies what was accepted. Present only when it was.
    pub evidence: Option<String>,
    /// For people.
    pub summary: String,
    /// For the model.
    pub output: String,
}

/// A local, side-effect-free check that a model can ask for.
pub trait Checker: Send + Sync {
    fn tool(&self) -> Tool;
    fn check(&self, arguments: &str) -> Checked;
}

pub enum Event<'a> {
    Text(&'a str),
    Check {
        call: &'a str,
        name: &'a str,
        result: &'a Checked,
    },
    /// Another attempt was admitted. Text before this was not the final answer.
    Attempt(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub reason: Reason,
    /// What the last completed response answered.
    pub answer: String,
    pub code: Option<Cow<'static, str>>,
    pub detail: Option<String>,
    pub evidence: Option<String>,
    pub requests: u32,
    pub checks: u32,
    pub attempts: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub requests: u32,
    pub time: Option<Duration>,
}

impl Limits {
    pub const PERSIST_TIME: Duration = Duration::from_secs(15 * 60);

    pub fn standard(persist: bool) -> Self {
        Self { requests: 24, time: persist.then_some(Self::PERSIST_TIME) }
    }
}

/// What the user can change while a run is active. Shared with whoever reads their input.
pub struct Control {
    cancel: Cancel,
    grant: Mutex<Grant>,
    clock: Clock,
    requests: AtomicU32,
}

impl Control {
    pub fn new(persist: bool, limits: Limits) -> Self {
        Self::with_clock(persist, limits, Arc::new(Instant::now))
    }

    pub fn with_clock(persist: bool, limits: Limits, clock: Clock) -> Self {
        let deadline = limits.time.and_then(|time| clock().checked_add(time));
        let grant = Grant { stopped: false, persist, requests: limits.requests, deadline };
        Self { cancel: Cancel::default(), grant: Mutex::new(grant), clock, requests: AtomicU32::new(0) }
    }

    pub fn stop(&self) {
        lock(&self.grant).stopped = true;
        self.cancel.trip();
    }

    pub fn set_persist(&self, on: bool) {
        let mut grant = lock(&self.grant);
        grant.persist = on;
        if on && grant.deadline.is_none() {
            grant.deadline = (self.clock)().checked_add(Limits::PERSIST_TIME);
        }
    }

    pub fn grant(&self) -> Grant {
        lock(&self.grant).clone()
    }

    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }

    /// How many requests the run has been allowed to send so far.
    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::SeqCst)
    }

    /// Admission happens under the same lock as Stop and every other control.
    fn decide(&self, turn: &mut Turn, step: Step<'_>) -> Next {
        let grant = lock(&self.grant);
        let next = turn.next(step, &grant, (self.clock)());
        self.requests.store(turn.requests, Ordering::SeqCst);
        next
    }
}

pub struct Job<'a> {
    pub provider: &'a mut dyn Provider,
    pub checker: Option<&'a dyn Checker>,
    pub control: &'a Control,
}

/// Answers one user message. Blocks until the run ends.
pub fn run(conversation: &mut Conversation, prompt: String, job: Job<'_>, emit: &mut dyn FnMut(Event<'_>)) -> Outcome {
    let Job { provider, checker, control } = job;
    let tool = checker.map(Checker::tool);
    let mut turn = Turn::default();
    let mut waiting: VecDeque<Call> = VecDeque::new();
    let mut handled: Vec<Call> = Vec::new();
    let mut last_check = None;
    let mut spoken = false;
    let mut answer = String::new();

    if let Some(tool) = tool {
        conversation.offer(tool);
    }
    conversation.submit(prompt, control.grant().persist);
    let mut next = control.decide(&mut turn, Step::Submitted);
    let mut detail = None;
    let (reason, code) = loop {
        next = match next {
            Next::Finish(reason) => break (reason, None),

            Next::Sample | Next::Attempt => {
                if next == Next::Attempt {
                    conversation.persisting = true;
                    conversation.offer(REPORT);
                    conversation.note(another_attempt(
                        &turn,
                        &control.grant(),
                        (control.clock)(),
                        last_check.as_deref(),
                    ));
                    emit(Event::Attempt(turn.attempts));
                    spoken = false;
                }
                let request = Request { items: &conversation.items, deadline: control.grant().deadline };
                let mut fresh = true;
                let reply = provider.sample(&request, &control.cancel, &mut |text| {
                    if text.is_empty() || control.cancel.tripped() {
                        return;
                    }
                    if fresh && spoken {
                        emit(Event::Text("\n\n"));
                    }
                    (fresh, spoken) = (false, true);
                    emit(Event::Text(text));
                });
                let sample = match reply {
                    _ if control.grant().stopped => break (Reason::Stopped, None),
                    Ok(sample) => sample,
                    Err(failure) => {
                        detail = failure.detail;
                        break (failure.reason, Some(failure.code));
                    }
                };
                if sample.refused {
                    conversation.items.push(Item::Model(sample.replay));
                    conversation.unanswered = false;
                    waiting.extend(sample.calls);
                    answer = sample.text;
                    break (Reason::Refused, Some("refusal".into()));
                }
                let (reports, calls): (Vec<_>, Vec<_>) =
                    sample.calls.into_iter().partition(|call| call.name == REPORT.name);
                let report = reports.iter().find_map(reported);
                let step = Step::Sampled { text: &sample.text, calls: !calls.is_empty(), report };
                let decision = control.decide(&mut turn, step);
                if decision == Next::Finish(Reason::Stopped) {
                    break (Reason::Stopped, None);
                }
                conversation.items.push(Item::Model(sample.replay));
                for call in reports {
                    let output = match reported(&call) {
                        None => NOT_RECORDED,
                        Some(_) if !calls.is_empty() => TOO_EARLY,
                        Some(_) if decision == Next::Sample => ANSWER_NOW,
                        Some(_) => RECORDED,
                    };
                    conversation.result(call.id, output);
                }
                let has_ended = matches!(decision, Next::Finish(_));
                conversation.unanswered = !has_ended || !calls.is_empty() || sample.text.is_empty();
                waiting.extend(calls);
                answer = sample.text;
                decision
            }

            // One check per decision, so Stop and the deadline also apply between checks.
            Next::Check => {
                if let Some(call) = waiting.pop_front() {
                    match handled.iter().find(|earlier| earlier.id == call.id) {
                        Some(earlier) if *earlier == call => {}
                        Some(_) => break (Reason::Failed, Some("conflicting_call".into())),
                        None => {
                            handled.push(call.clone());
                            match checker.filter(|_| tool.as_ref().is_some_and(|tool| tool.name == call.name)) {
                                None => conversation.result(call.id, UNKNOWN_TOOL),
                                Some(checker) => {
                                    let result = checker.check(&call.arguments);
                                    turn.record(result.accepted, result.evidence.as_deref());
                                    emit(Event::Check { call: &call.id, name: &call.name, result: &result });
                                    conversation.result(call.id, result.output);
                                    last_check = Some(result.summary);
                                }
                            }
                        }
                    }
                }
                let step = if waiting.is_empty() {
                    Step::Checked
                } else {
                    Step::Sampled { text: "", calls: true, report: None }
                };
                control.decide(&mut turn, step)
            }
        };
    };
    // Every recorded call keeps a result, or the next request would be malformed.
    for call in waiting {
        if !handled.contains(&call) {
            conversation.result(call.id, NOT_RUN);
        }
    }
    let code = code.or(match reason {
        Reason::Limit(Bound::Time) => Some("time".into()),
        Reason::Limit(Bound::Requests) => Some("requests".into()),
        Reason::Incomplete => Some("empty_response".into()),
        _ => None,
    });
    let Turn { requests, attempts, checks, cited, .. } = turn;
    Outcome { reason, answer, code, detail, evidence: cited, requests, checks, attempts }
}

fn reported(call: &Call) -> Option<Report> {
    #[derive(Deserialize)]
    struct Arguments {
        status: Report,
    }
    serde_json::from_str(&call.arguments).ok().map(|Arguments { status }| status)
}

fn another_attempt(turn: &Turn, grant: &Grant, now: Instant, last_check: Option<&str>) -> String {
    let left = grant.requests.saturating_sub(turn.requests) + 1;
    let mut note = format!("Lemma note: the user's message is still open after attempt {}. ", turn.attempts - 1);
    match last_check {
        Some(summary) => note.push_str(&format!("The most recent check found: {summary}. ")),
        None => note.push_str("Nothing has been checked. "),
    }
    note.push_str(&format!("Requests left, including this one: {left}. "));
    if let Some(deadline) = grant.deadline {
        let minutes = deadline.saturating_duration_since(now).as_secs().div_ceil(60);
        note.push_str(&format!("Minutes left: {minutes}. "));
    }
    note.push_str(
        "Start another attempt. Change something that matters instead of repeating a step that failed. Once the \
        question is settled, call report with complete and then give the answer.",
    );
    note
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    type Reply = Box<dyn FnOnce(&Cancel, &mut dyn FnMut(&str)) -> Result<Sample, Failure> + Send>;

    /// Replays fixed responses and records what each request contained.
    #[derive(Default)]
    struct Replay {
        replies: VecDeque<Reply>,
        seen: Vec<Vec<String>>,
        deadlines: Vec<Option<Instant>>,
    }

    impl Replay {
        fn then(
            mut self,
            reply: impl FnOnce(&Cancel, &mut dyn FnMut(&str)) -> Result<Sample, Failure> + Send + 'static,
        ) -> Self {
            self.replies.push_back(Box::new(reply));
            self
        }

        fn say(self, words: &'static str) -> Self {
            self.then(move |_, text| {
                text(words);
                Ok(Sample { text: words.into(), ..Sample::default() })
            })
        }

        fn call(self, id: &'static str, arguments: &'static str) -> Self {
            self.then(move |_, _| Ok(asking(id, arguments)))
        }
    }

    fn asking(id: &str, arguments: &str) -> Sample {
        let call = Call { id: id.into(), name: "check".into(), arguments: arguments.into() };
        Sample { calls: vec![call], ..Sample::default() }
    }

    impl Provider for Replay {
        fn sample(
            &mut self,
            request: &Request<'_>,
            cancel: &Cancel,
            text: &mut dyn FnMut(&str),
        ) -> Result<Sample, Failure> {
            self.seen.push(request.items.iter().map(|item| format!("{item:?}")).collect());
            self.deadlines.push(request.deadline);
            self.replies.pop_front().expect("one request too many")(cancel, text)
        }
    }

    /// Accepts the argument "good" and counts how often it runs.
    #[derive(Default)]
    struct Good(AtomicU32);

    impl Checker for Good {
        fn tool(&self) -> Tool {
            Tool { name: "check", about: "", schema: "{}" }
        }

        fn check(&self, arguments: &str) -> Checked {
            self.0.fetch_add(1, Ordering::SeqCst);
            let accepted = arguments == "good";
            let evidence = accepted.then(|| "ev(good)".to_owned());
            Checked { accepted, evidence, summary: arguments.into(), output: format!("accepted={accepted}") }
        }
    }

    struct Ran {
        outcome: Outcome,
        events: Vec<String>,
        checks: u32,
    }

    impl Ran {
        fn text(&self) -> String {
            self.events.iter().filter_map(|event| event.strip_prefix("text ")).collect()
        }
    }

    fn drive(conversation: &mut Conversation, provider: &mut Replay, control: &Control) -> Ran {
        ask(conversation, "question", provider, control)
    }

    fn ask(conversation: &mut Conversation, prompt: &str, provider: &mut Replay, control: &Control) -> Ran {
        let checker = Good::default();
        let mut events = Vec::new();
        let job = Job { provider, checker: Some(&checker), control };
        let outcome = run(conversation, prompt.into(), job, &mut |event| {
            events.push(match event {
                Event::Text(text) => format!("text {text}"),
                Event::Check { call, result, .. } => format!("check {call} {}", result.accepted),
                Event::Attempt(number) => format!("attempt {number}"),
            })
        });
        Ran { outcome, events, checks: checker.0.load(Ordering::SeqCst) }
    }

    fn control(persist: bool) -> Control {
        Control::new(persist, Limits::standard(persist))
    }

    #[test]
    fn evidence_travels_into_the_next_request_once() {
        let mut provider = Replay::default().call("c1", "good").say("See ev(good).");
        let mut conversation = Conversation::default();
        let ran = drive(&mut conversation, &mut provider, &control(false));
        assert_eq!(ran.outcome.reason, Reason::Supported);
        assert_eq!(ran.outcome.evidence.as_deref(), Some("ev(good)"));
        assert_eq!((ran.outcome.requests, ran.outcome.checks, ran.checks), (2, 1, 1));
        assert_eq!(ran.events, ["check c1 true", "text See ev(good)."]);
        let results = provider.seen[1].iter().filter(|item| item.contains("accepted=true")).count();
        assert_eq!(results, 1, "{:?}", provider.seen[1]);
    }

    #[test]
    fn a_repeated_call_is_neither_run_nor_counted_again() {
        let mut provider = Replay::default().call("c1", "bad").call("c1", "bad").say("No.");
        let ran = drive(&mut Conversation::default(), &mut provider, &control(false));
        assert_eq!((ran.outcome.checks, ran.checks), (1, 1));
        let results = provider.seen[2].iter().filter(|item| item.contains("accepted=false")).count();
        assert_eq!(results, 1);
    }

    #[test]
    fn a_reused_call_id_with_other_arguments_fails_the_run() {
        let mut provider = Replay::default().call("c1", "bad").call("c1", "good");
        let ran = drive(&mut Conversation::default(), &mut provider, &control(false));
        assert_eq!((ran.outcome.reason, ran.outcome.code.as_deref()), (Reason::Failed, Some("conflicting_call")));
        assert_eq!(ran.checks, 1);
    }

    #[test]
    fn results_that_arrive_after_stop_are_discarded() {
        let control = Arc::new(control(true));
        let stopper = control.clone();
        let mut provider = Replay::default().then(move |_, text| {
            text("before");
            stopper.stop();
            text("after");
            Ok(asking("c1", "good"))
        });
        let mut conversation = Conversation::default();
        let ran = drive(&mut conversation, &mut provider, &control);
        assert_eq!(ran.outcome.reason, Reason::Stopped);
        assert_eq!((ran.text().as_str(), ran.checks), ("before", 0));
        assert!(!conversation.items.iter().any(|item| matches!(item, Item::Model(_))));
    }

    #[test]
    fn stop_between_two_checks_prevents_the_second_and_keeps_the_history_complete() {
        struct Stopping(Arc<Control>);
        impl Checker for Stopping {
            fn tool(&self) -> Tool {
                Tool { name: "check", about: "", schema: "{}" }
            }
            fn check(&self, _: &str) -> Checked {
                self.0.stop();
                Checked { accepted: false, evidence: None, summary: String::new(), output: "ran".into() }
            }
        }
        let control = Arc::new(control(false));
        let mut provider = Replay::default().then(|_, _| {
            let mut sample = asking("c1", "bad");
            sample.calls.extend(asking("c2", "bad").calls);
            Ok(sample)
        });
        let mut conversation = Conversation::default();
        let checker = Stopping(control.clone());
        let job = Job { provider: &mut provider, checker: Some(&checker), control: &control };
        let outcome = run(&mut conversation, "question".into(), job, &mut |_| {});
        assert_eq!((outcome.reason, outcome.checks), (Reason::Stopped, 1));
        let results: Vec<_> = conversation
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Result { call, output } => Some((call.as_str(), output.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(results, [("c1", "ran"), ("c2", NOT_RUN)]);
    }

    #[test]
    fn an_interrupted_reply_never_joins_the_history() {
        let mut provider = Replay::default()
            .then(|_, text| {
                text("half an ans");
                let detail = Some("HTTP 200, request req_1".into());
                Err(Failure { detail, ..Failure::new(Reason::Interrupted, "connection_lost") })
            })
            .say("Hello again.");
        let mut conversation = Conversation::default();
        let first = drive(&mut conversation, &mut provider, &control(false));
        assert_eq!((first.outcome.reason, first.text().as_str()), (Reason::Interrupted, "half an ans"));
        assert_eq!(first.outcome.code.as_deref(), Some("connection_lost"));
        assert_eq!(first.outcome.detail.as_deref(), Some("HTTP 200, request req_1"));
        ask(&mut conversation, "another question", &mut provider, &control(false));
        let second = provider.seen[1].join("\n");
        assert!(!second.contains("half an ans"), "{second}");
        assert!(second.contains(CUT_SHORT), "{second}");
        assert_eq!(second.matches("User(").count(), 2, "{second}");
    }

    #[test]
    fn a_message_that_is_sent_again_after_a_failure_counts_once() {
        let fail = |_: &Cancel, _: &mut dyn FnMut(&str)| Err(Failure::new(Reason::Paused, "server_error"));
        let count = |items: &[String], start| items.iter().filter(|item| item.starts_with(start)).count();
        for persist in [false, true] {
            let mut provider = Replay::default().then(fail).then(fail).then(fail);
            let mut conversation = Conversation::default();
            for persist in [persist, persist, !persist] {
                drive(&mut conversation, &mut provider, &control(persist));
            }
            assert_eq!(provider.seen[0], provider.seen[1]);
            // What Lemma says about a message has to come before it.
            assert_eq!(count(&provider.seen[2], "User("), 2, "{:?}", provider.seen[2]);
        }
        // Once there is an answer, the same words are another question.
        let mut provider = Replay::default().say("Yes.").say("Still yes.");
        let mut conversation = Conversation::default();
        for _ in 0..2 {
            drive(&mut conversation, &mut provider, &control(false));
        }
        assert_eq!(count(&provider.seen[1], "User("), 2);
    }

    #[test]
    fn persist_guidance_exists_only_while_persist_does() {
        let mut provider = Replay::default().say("a").say("b").say("b").say("c").say("d");
        let mut conversation = Conversation::default();
        drive(&mut conversation, &mut provider, &control(false));
        let first = provider.seen[0].join("\n");
        assert!(!first.contains("Guidance") && !first.contains(REPORT.name), "{first}");
        drive(&mut conversation, &mut provider, &control(true));
        assert!(provider.seen[1].iter().any(|item| item.contains(PERSIST_ON)));
        drive(&mut conversation, &mut provider, &control(false));
        drive(&mut conversation, &mut provider, &control(false));
        let last = provider.seen[4].join("\n");
        assert_eq!(last.matches(PERSIST_OFF).count(), 1, "{last}");
        assert!(last.find(PERSIST_ON).unwrap() < last.find(PERSIST_OFF).unwrap());
    }

    #[test]
    fn a_tool_is_offered_once_and_the_report_only_with_persist() {
        let mut provider = Replay::default().say("a").say("b").say("b").say("c").say("c").say("d");
        let mut conversation = Conversation::default();
        for persist in [false, true, true, false] {
            drive(&mut conversation, &mut provider, &control(persist));
        }
        let offers = |request: usize, name: &str| {
            let offer = format!("Offer(Tool {{ name: {name:?}");
            provider.seen[request].iter().filter(|item| item.starts_with(&offer)).count()
        };
        assert_eq!((offers(0, "check"), offers(0, REPORT.name)), (1, 0));
        assert_eq!((offers(1, "check"), offers(1, REPORT.name)), (1, 1));
        assert_eq!((offers(5, "check"), offers(5, REPORT.name)), (1, 1));
        let position = |text: &str| provider.seen[1].iter().position(|item| item.contains(text)).unwrap();
        assert!(position(REPORT.about) < position(PERSIST_ON), "the note mentions a tool that is not there yet");
    }

    /// A reply that also calls the report tool.
    fn reporting(id: &str, status: &str, text: &str) -> Sample {
        let arguments = format!(r#"{{"status":"{status}"}}"#);
        let call = Call { id: id.into(), name: REPORT.name.into(), arguments };
        Sample { text: text.into(), calls: vec![call], ..Sample::default() }
    }

    fn results(conversation: &Conversation) -> Vec<(&str, &str)> {
        let results = conversation.items.iter().filter_map(|item| match item {
            Item::Result { call, output } => Some((call.as_str(), output.as_str())),
            _ => None,
        });
        results.collect()
    }

    #[test]
    fn a_report_settles_the_question_without_counting_as_a_check() {
        for (status, reason) in [("complete", Reason::Answered), ("blocked", Reason::Blocked)] {
            let mut provider = Replay::default().then(move |_, _| Ok(reporting("r1", status, "Here it is.")));
            let mut conversation = Conversation::default();
            let ran = drive(&mut conversation, &mut provider, &control(true));
            assert_eq!((ran.outcome.reason, ran.outcome.requests, ran.outcome.checks), (reason, 1, 0));
            assert_eq!(ran.outcome.answer, "Here it is.");
            assert_eq!(ran.checks, 0);
            assert_eq!(results(&conversation), [("r1", RECORDED)], "the call has no result");
        }
    }

    #[test]
    fn a_report_alone_is_followed_by_the_answer_in_the_same_attempt() {
        for persist in [false, true] {
            let mut provider =
                Replay::default().then(|_, _| Ok(reporting("r1", "complete", ""))).say("The answer is 3.");
            let ran = drive(&mut Conversation::default(), &mut provider, &control(persist));
            assert_eq!((ran.outcome.reason, ran.outcome.requests), (Reason::Answered, 2), "persist {persist}");
            assert_eq!((ran.outcome.attempts, ran.outcome.answer.as_str()), (1, "The answer is 3."));
            assert!(provider.seen[1].iter().any(|item| item.contains(ANSWER_NOW)));
        }
    }

    #[test]
    fn a_report_that_cannot_be_read_settles_nothing() {
        let mut provider = Replay::default().then(|_, _| Ok(reporting("r1", "perhaps", "Maybe."))).say("Maybe.");
        let mut conversation = Conversation::default();
        let ran = drive(&mut conversation, &mut provider, &control(true));
        assert_eq!((ran.outcome.reason, ran.outcome.attempts), (Reason::Blocked, 2));
        assert_eq!(results(&conversation), [("r1", NOT_RECORDED)]);
    }

    #[test]
    fn a_report_cannot_run_ahead_of_a_check() {
        let mut provider = Replay::default()
            .then(|_, _| {
                let mut sample = reporting("r1", "complete", "");
                sample.calls.extend(asking("c1", "bad").calls);
                Ok(sample)
            })
            .say("It failed.");
        let mut conversation = Conversation::default();
        let control = Control::new(true, Limits { requests: 2, time: None });
        let ran = drive(&mut conversation, &mut provider, &control);
        assert_eq!((ran.outcome.reason, ran.outcome.checks), (Reason::Limit(Bound::Requests), 1));
        assert_eq!(results(&conversation), [("r1", TOO_EARLY), ("c1", "accepted=false")]);
    }

    #[test]
    fn a_model_that_reports_without_ever_answering_has_not_answered() {
        for persist in [false, true] {
            let mut provider = Replay::default()
                .then(|_, _| Ok(reporting("r1", "complete", "")))
                .then(|_, _| Ok(reporting("r2", "complete", "")))
                .say("It is 3.");
            let mut conversation = Conversation::default();
            let ran = drive(&mut conversation, &mut provider, &control(persist));
            assert_eq!((ran.outcome.reason, ran.outcome.requests), (Reason::Incomplete, 2), "persist {persist}");
            assert_eq!(ran.outcome.code.as_deref(), Some("empty_response"));
            drive(&mut conversation, &mut provider, &control(false));
            assert!(provider.seen[2].iter().any(|item| item.contains(CUT_SHORT)));
        }
    }

    #[test]
    fn a_refusal_ends_the_run_and_stays_in_the_history() {
        for persist in [false, true] {
            let mut provider = Replay::default()
                .then(|_, text| {
                    text("I can't help with that.");
                    let mut sample = reporting("r1", "complete", "I can't help with that.");
                    sample.calls.extend(asking("c1", "good").calls);
                    Ok(Sample { refused: true, ..sample })
                })
                .say("Because it is private.");
            let mut conversation = Conversation::default();
            let ran = drive(&mut conversation, &mut provider, &control(persist));
            assert_eq!((ran.outcome.reason, ran.outcome.requests, ran.checks), (Reason::Refused, 1, 0));
            assert_eq!(ran.outcome.code.as_deref(), Some("refusal"));
            assert_eq!(results(&conversation), [("r1", NOT_RUN), ("c1", NOT_RUN)], "every call needs a result");
            // The model has to know what it refused, or it cannot say why.
            drive(&mut conversation, &mut provider, &control(false));
            assert_eq!(provider.seen[1].iter().filter(|item| item.starts_with("Model(")).count(), 1);
            assert!(!provider.seen[1].iter().any(|item| item.contains(CUT_SHORT)));
        }
    }

    #[test]
    fn stop_also_wins_over_a_refusal() {
        let control = Arc::new(control(false));
        let stopper = control.clone();
        let mut provider = Replay::default().then(move |_, _| {
            stopper.stop();
            Ok(Sample { refused: true, text: "No.".into(), ..Sample::default() })
        });
        let ran = drive(&mut Conversation::default(), &mut provider, &control);
        assert_eq!((ran.outcome.reason, ran.outcome.code), (Reason::Stopped, None));
    }

    #[test]
    fn earlier_items_are_never_rewritten() {
        let mut provider = Replay::default().say("a").call("c1", "bad").say("b").say("c").say("c");
        let mut conversation = Conversation::default();
        for persist in [false, true] {
            drive(&mut conversation, &mut provider, &control(persist));
        }
        assert_eq!(provider.seen.len(), 5);
        for pair in provider.seen.windows(2) {
            assert_eq!(pair[0][..], pair[1][..pair[0].len()], "a later request changed an earlier item");
        }
    }

    #[test]
    fn texts_of_one_attempt_are_separated_and_a_new_attempt_starts_clean() {
        let mut provider = Replay::default()
            .then(|_, text| {
                text("Checking.");
                let mut sample = asking("c1", "bad");
                sample.text = "Checking.".into();
                Ok(sample)
            })
            .say("It failed.")
            .say("Now it works.")
            .say("Now it works.");
        let ran = drive(&mut Conversation::default(), &mut provider, &control(true));
        assert_eq!(
            ran.events,
            [
                "text Checking.",
                "check c1 false",
                "text \n\n",
                "text It failed.",
                "attempt 2",
                "text Now it works.",
                "attempt 3",
                "text Now it works."
            ]
        );
        assert_eq!(ran.outcome.reason, Reason::Blocked);
    }

    #[test]
    fn persist_can_be_withdrawn_between_a_failed_attempt_and_the_next() {
        let control = Arc::new(control(true));
        let other = control.clone();
        let mut provider = Replay::default().call("c1", "bad").then(move |_, text| {
            text("It failed.");
            other.set_persist(false);
            Ok(Sample { text: "It failed.".into(), ..Sample::default() })
        });
        let ran = drive(&mut Conversation::default(), &mut provider, &control);
        assert_eq!((ran.outcome.reason, ran.outcome.requests), (Reason::Unverified, 2));
    }

    #[test]
    fn a_deadline_that_passes_during_an_attempt_prevents_the_next() {
        let start = Instant::now();
        let clock = Arc::new(Mutex::new(start));
        let reader = clock.clone();
        let limits = Limits { requests: 24, time: Some(Duration::from_secs(60)) };
        let control = Control::with_clock(true, limits, Arc::new(move || *lock(&reader)));
        let mut provider = Replay::default().call("c1", "bad").then(move |_, text| {
            text("It failed.");
            *lock(&clock) = start + Duration::from_secs(60);
            Ok(Sample { text: "It failed.".into(), ..Sample::default() })
        });
        let ran = drive(&mut Conversation::default(), &mut provider, &control);
        assert_eq!((ran.outcome.reason, ran.outcome.requests), (Reason::Limit(Bound::Time), 2));
        assert_eq!(ran.outcome.code.as_deref(), Some("time"));
    }

    /// Somebody who asks for more must not lose the answer that is already on its way.
    #[test]
    fn persist_turned_on_during_a_request_limits_only_what_comes_after() {
        for is_slow in [false, true] {
            let start = Instant::now();
            let clock = Arc::new(Mutex::new(start));
            let reader = clock.clone();
            let limits = Limits::standard(false);
            let control = Arc::new(Control::with_clock(false, limits, Arc::new(move || *lock(&reader))));
            let other = control.clone();
            let mut provider = Replay::default()
                .then(move |_, text| {
                    other.set_persist(true);
                    if is_slow {
                        *lock(&clock) = start + Limits::PERSIST_TIME;
                    }
                    text("It is so.");
                    Ok(Sample { text: "It is so.".into(), ..Sample::default() })
                })
                .say("It is so.");
            let ran = drive(&mut Conversation::default(), &mut provider, &control);
            assert_eq!(ran.outcome.answer, "It is so.");
            let end = Some(start + Limits::PERSIST_TIME);
            if is_slow {
                assert_eq!(ran.outcome.reason, Reason::Limit(Bound::Time));
                assert_eq!(provider.deadlines, [None]);
            } else {
                assert_eq!(ran.outcome.reason, Reason::Blocked);
                assert_eq!(provider.deadlines, [None, end]);
            }
        }
    }

    #[test]
    fn stop_is_final() {
        let control = control(false);
        control.stop();
        control.set_persist(true);
        assert!(control.grant().stopped && control.cancel().tripped());
    }
}
