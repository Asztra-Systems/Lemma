//! Lets the host do what a model asks for, and waits for what comes of it.
//!
//! A request without effects is only about this moment, so nobody asks it again. One with effects gets a name that is kept
//! before it leaves, and it leaves once. If its end gets lost, the next one to go on asks what has become of it.

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use super::{GRACE, Outbox, VERSION};
use crate::cancel::lock;
use crate::compute::Compute;
use crate::engine::{Ask, Call, Control, Done, Permit, Reply, Tool, Tools};
use crate::store::Refusal;
use crate::vault::opaque;
use crate::workspace::{self, CHANGES, Kind, PIECE, Permission, Shared, Spec};

/// So many names of requests are remembered after their answer, because it can come twice.
const ANSWERED: usize = 64;
/// So often two readings of one document are followed to the same moment while somebody is writing in it.
const LOOKS: u32 = 3;
/// Nobody looks at the time, but it can pass.
const LONG: Duration = Duration::from_secs(60 * 60);

pub(super) struct Hands {
    run: String,
    capabilities: Arc<[&'static str]>,
    /// What Lemma can do without the host.
    own: Option<&'static dyn Tools>,
    pub workspace: Shared,
    /// What the user had selected when they asked, if the host has a name for that.
    pub selection: Mutex<Option<String>>,
    /// Where the files are that programs have left.
    kept: Option<Arc<Compute>>,
    outbox: Arc<Outbox>,
    /// The requests of this session that have no effects.
    numbers: Arc<AtomicU64>,
    slot: Arc<Slot>,
}

#[derive(Default)]
struct Slot {
    state: Mutex<State>,
    changed: Condvar,
}

/// A model waits for each result, so there is never more than one request.
#[derive(Default)]
struct State {
    request: Option<Request>,
    /// Each with what has become of it.
    answered: VecDeque<(String, u64)>,
    /// The host has left.
    is_gone: bool,
}

struct Request {
    operation: String,
    spec: &'static Spec,
    arguments: Map<String, Value>,
    answer: Option<Answer>,
    /// Its place on the way to the host, from 1 on. 0 until it is on its way, and again if it was taken back in time.
    place: Arc<AtomicU64>,
    /// It asks what has become of a request that left before.
    is_question: bool,
    is_withdrawn: bool,
}

impl Request {
    fn has_left(&self) -> bool {
        self.place.load(Ordering::SeqCst) > 0
    }
}

enum Answer {
    Completed(Map<String, Value>),
    /// The host is sure that nothing has happened, and why.
    Refused(&'static str, String),
    /// Not even the host knows.
    Unknown,
}

enum Exchange {
    Answered(Answer),
    /// The host has not heard of it, or it does not matter any more.
    Never,
    Open,
}

/// Whether something may leave now. What the user has added since does not wait for a look, but nothing may change before
/// the model knows of it.
fn is_due(has_effects: bool, control: &Control) -> bool {
    let grant = control.grant();
    !control.cancel().tripped() && grant.still_admits(control.now()) && !(has_effects && grant.amended)
}

impl Hands {
    pub(super) fn new(
        run: &str,
        capabilities: Arc<[&'static str]>,
        own: Option<&'static dyn Tools>,
        workspace: Shared,
        (selection, kept): (Option<String>, Option<Arc<Compute>>),
        outbox: Arc<Outbox>,
        numbers: Arc<AtomicU64>,
    ) -> Arc<Self> {
        let (run, slot, selection) = (run.to_owned(), Arc::default(), Mutex::new(selection));
        Arc::new(Self { run, capabilities, own, workspace, selection, kept, outbox, numbers, slot })
    }

    /// Takes what the host says about a request. The first answer counts, however often one comes.
    pub(super) fn answer(
        &self,
        operation: &str,
        outcome: &str,
        code: Option<&str>,
        result: Option<&RawValue>,
    ) -> Result<(), Refusal> {
        let result = result.map(|result| serde_json::from_str::<Value>(result.get()));
        let result = result.transpose().map_err(|_| "invalid_request")?;
        let mut answered = DefaultHasher::new();
        (outcome, code, result.as_ref().map(Value::to_string)).hash(&mut answered);
        let answered = answered.finish();
        let mut state = lock(&self.slot.state);
        if let Some((_, first)) = state.answered.iter().find(|(name, _)| name == operation) {
            // The first answer has counted. Another one is a mistake that somebody should hear of.
            return if *first == answered { Ok(()) } else { Err("conflict") };
        }
        let is_asked =
            |request: &&mut Request| request.operation == operation && (request.is_question || request.has_left());
        let request = state.request.as_mut().filter(is_asked).ok_or("unknown_operation")?;
        let answer = match (outcome, code, &result) {
            ("completed", None, Some(result)) => {
                Answer::Completed(request.spec.accept(&request.arguments, result).ok_or("invalid_result")?)
            }
            ("refused", Some(code), place) => {
                let (code, text) = workspace::refusal(code).ok_or("invalid_request")?;
                let place = place.as_ref().and_then(workspace::place).map(|place| format!(" It is here now: {place}"));
                Answer::Refused(code, text.to_owned() + &place.unwrap_or_default())
            }
            // It is on it.
            ("pending", None, None) => return Ok(()),
            ("unknown", None, None) => Answer::Unknown,
            _ => return Err("invalid_request"),
        };
        request.answer = Some(answer);
        state.answered.push_back((operation.to_owned(), answered));
        if state.answered.len() > ANSWERED {
            state.answered.pop_front();
        }
        self.slot.changed.notify_all();
        Ok(())
    }

    /// From here on this is allowed. Whatever is not any more and has not left yet never does. What has left gets called
    /// off, if that is still possible.
    pub(super) fn allow(&self, permission: Permission) {
        if !self.workspace.get().allow(permission) {
            return;
        }
        self.call_off(|kind| match permission {
            Permission::Auto => false,
            Permission::Ask => kind.has_effects(),
            Permission::ReadOnly => kind != Kind::Look,
        });
    }

    /// Somebody has changed what holds for the run. What has not left yet stays here if it may not begin now. What has
    /// left comes to its end.
    pub(super) fn hold(&self, control: &Control) {
        self.keep_back(&lock(&self.slot.state), control);
        self.wake();
    }

    fn keep_back(&self, state: &State, control: &Control) {
        let is_late = |request: &&Request| !request.is_question && !is_due(request.spec.kind.has_effects(), control);
        if let Some(request) = state.request.as_ref().filter(is_late) {
            self.outbox.take_back(&request.place);
        }
    }

    fn call_off(&self, is_over: impl FnOnce(Kind) -> bool) {
        if let Some(request) = &mut lock(&self.slot.state).request
            && !request.is_question
            && is_over(request.spec.kind)
        {
            self.withdraw(request);
        }
        self.wake();
    }

    /// Has the work look again at what holds for it.
    fn wake(&self) {
        self.outbox.wake();
        drop(lock(&self.slot.state));
        self.slot.changed.notify_all();
    }

    /// Once is enough, however many reasons there are.
    fn withdraw(&self, request: &mut Request) {
        if !request.is_withdrawn && !self.outbox.take_back(&request.place) && request.has_left() {
            self.outbox.boundary(self.line("withdraw", &request.operation, json!({})));
            request.is_withdrawn = true;
        }
    }

    /// Nobody will answer any more. What is still here stays here.
    pub(super) fn leave(&self) {
        let mut state = lock(&self.slot.state);
        if let Some(request) = &state.request {
            self.outbox.take_back(&request.place);
        }
        state.is_gone = true;
        drop(state);
        self.slot.changed.notify_all();
    }

    fn line(&self, event: &str, operation: &str, more: Value) -> String {
        let mut line = json!({"v": VERSION, "event": event, "run": self.run, "operation": operation});
        if let (Value::Object(line), Value::Object(more)) = (&mut line, more) {
            line.extend(more);
        }
        format!("{line}\n")
    }

    fn exchange(
        &self,
        (spec, arguments): (&'static Spec, Map<String, Value>),
        operation: &str,
        line: String,
        is_question: bool,
        is_allowed: impl Fn() -> bool,
        control: &Control,
    ) -> Exchange {
        let has_effects = spec.kind.has_effects();
        let place = Arc::new(AtomicU64::new(0));
        let request = Request {
            operation: operation.to_owned(),
            spec,
            arguments,
            answer: None,
            place: place.clone(),
            is_question,
            is_withdrawn: false,
        };
        lock(&self.slot.state).request = Some(request);
        let (slot, outbox) = (self.slot.clone(), self.outbox.clone());
        let _wake = control.cancel().on_trip(move || {
            outbox.wake();
            drop(lock(&slot.state));
            slot.changed.notify_all();
        });
        // What has become of a change matters even if there is no time left for anything else.
        let least = is_question.then(|| control.now() + GRACE);
        let left = || {
            let deadline = control.grant().deadline.map(|deadline| least.map_or(deadline, |least| deadline.max(least)));
            deadline.map(|deadline| deadline.saturating_duration_since(control.now()))
        };
        // Without anybody there, it may only leave for so long.
        let alone = || {
            let grant = control.grant();
            let until = grant.consent.filter(|_| grant.alone)?;
            Some(until.saturating_duration_since(control.now())).filter(|left| !left.is_zero())
        };
        // Whoever forbids it from here on finds the request.
        self.outbox.offer(line, is_allowed, |at| place.store(at, Ordering::SeqCst));
        let mut state = lock(&self.slot.state);
        let mut until = None;
        let exchange = loop {
            let is_gone = state.is_gone;
            // If this time ends right after it was looked up, the request is found below, or this wait is over at once.
            let alone = alone();
            self.keep_back(&state, control);
            let Some(request) = state.request.as_mut().filter(|request| request.has_left()) else {
                break Exchange::Never;
            };
            if let Some(answer) = request.answer.take() {
                break Exchange::Answered(answer);
            }
            let left = left();
            let is_over = control.cancel().tripped() || left == Some(Duration::ZERO);
            let wait = match until {
                _ if is_gone => Duration::ZERO,
                None if is_over => {
                    // The host can still say whether it was in time. A question calls nothing off.
                    if is_question {
                        self.outbox.take_back(&request.place);
                    } else {
                        self.withdraw(request);
                    }
                    until = Some(Instant::now() + if has_effects { GRACE } else { Duration::ZERO });
                    continue;
                }
                None => left.unwrap_or(LONG).min(alone.unwrap_or(LONG)),
                Some(until) => until.saturating_duration_since(Instant::now()),
            };
            if wait.is_zero() {
                break if has_effects { Exchange::Open } else { Exchange::Never };
            }
            state = self.slot.changed.wait_timeout(state, wait).unwrap_or_else(PoisonError::into_inner).0;
        };
        state.request = None;
        exchange
    }

    /// Whether these documents are still what the user has seen when they asked. Returns those that are not, or nothing if
    /// nobody has said so.
    pub(super) fn changed<'a>(&self, expected: &'a [(String, String)], control: &Control) -> Option<Vec<&'a str>> {
        let mut changed = Vec::new();
        for (document, revision) in expected {
            let name = |name: &str, value: &str| (name.to_owned(), Value::from(value));
            let arguments = Map::from_iter([name("document", document), name("revision", revision)]);
            let is_same = match self.find_out(&CHANGES, arguments, control) {
                Exchange::Answered(Answer::Completed(now)) => {
                    let is_moved = now.get("changes").and_then(Value::as_array).is_none_or(|all| !all.is_empty());
                    let is_reset = now.get("reset").and_then(Value::as_bool).unwrap_or_default();
                    now.get("revision").and_then(Value::as_str) == Some(revision) || !is_reset && !is_moved
                }
                Exchange::Answered(_) => false,
                Exchange::Never | Exchange::Open => return None,
            };
            if !is_same {
                changed.push(&**document);
            }
        }
        Some(changed)
    }

    /// Asks for something that has no effects.
    fn find_out(&self, spec: &'static Spec, arguments: Map<String, Value>, control: &Control) -> Exchange {
        let (operation, project) = (self.number(), self.workspace.get().project.clone());
        let more = json!({"tool": spec.tool.name, "project": project, "arguments": arguments});
        let line = self.line("request", &operation, more);
        self.exchange((spec, arguments), &operation, line, false, || is_due(false, control), control)
    }

    /// What the answer means for the model, and for whoever looks on.
    fn served(&self, spec: &Spec, (base, written): (&str, u64), operation: &str, answer: Answer) -> Done {
        let mut event = json!({"event": "tool", "tool": spec.tool.name, "operation": operation});
        let (outcome, output, failed) = match answer {
            Answer::Unknown => return Done::Open,
            Answer::Refused(code, text) => (code, text, true),
            Answer::Completed(result) => {
                self.workspace.get().learn(spec, base, &result);
                if spec.tool.name == "create_document" {
                    let part = |name: &str| result.get(name).and_then(Value::as_str).unwrap_or_default();
                    self.workspace.get().wrote(part("document"), part("revision"), written);
                }
                let is_short = |(name, value): &(&String, &Value)| {
                    !matches!(&***name, "text" | "type") && !matches!(value, Value::Array(_) | Value::Object(_))
                };
                event["about"] =
                    result.iter().filter(is_short).map(|(name, value)| (name.clone(), value.clone())).collect();
                ("completed", spec.told(result), false)
            }
        };
        event["outcome"] = outcome.into();
        Done::Served(Reply {
            event: event.to_string(),
            output,
            failed,
            is_work: spec.kind != Kind::Look,
            is_known: false,
        })
    }

    /// The name that a call with effects has for good.
    fn operation(&self, ask: &Ask<'_>) -> String {
        format!("{}.{}", self.run, ask.operation)
    }

    /// What a program has left that the model wants to show, if it may use that.
    fn figure(&self, call: &Call) -> Option<Value> {
        let arguments: Value = serde_json::from_str(&call.arguments).ok()?;
        let id = arguments["artifact"].as_str()?;
        let one = self.kept.as_ref()?.kept_file(id)?;
        Some(json!({"item": id, "name": one.name, "bytes": one.bytes, "sha256": one.hash}))
    }

    fn number(&self) -> String {
        format!("q{}", self.numbers.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

const NO_FIGURE: &str = "Not run. There is no kept file with this ID that you can use here.";

/// The revision that a call is about, and how much text it writes.
fn before(arguments: &Map<String, Value>) -> (String, u64) {
    let part = |name: &str| arguments.get(name).and_then(Value::as_str).unwrap_or_default();
    (part("revision").to_owned(), part("text").len() as u64)
}

impl Tools for Hands {
    fn tools(&self) -> Vec<Tool> {
        let own = self.own.map(Tools::tools).unwrap_or_default();
        own.into_iter().chain(self.workspace.get().tools(&self.capabilities)).collect()
    }

    fn knows(&self, name: &str) -> bool {
        workspace::spec(name).is_some() || self.own.is_some_and(|own| own.knows(name))
    }

    fn permit(&self, ask: &Ask<'_>) -> Permit {
        match workspace::spec(&ask.call.name) {
            Some(spec) if spec.tool.name == "insert_figure" && self.figure(ask.call).is_none() => {
                Permit::Refuse(NO_FIGURE)
            }
            Some(spec) => self.workspace.get().permit(spec, &self.capabilities, ask),
            None => self.own.map_or(Permit::Deny, |own| own.permit(ask)),
        }
    }

    fn has_effects(&self, name: &str) -> bool {
        match workspace::spec(name) {
            Some(spec) => spec.kind.has_effects(),
            None => self.own.is_some_and(|own| own.has_effects(name)),
        }
    }

    fn carry_out(&self, ask: &Ask<'_>, control: &Control) -> Done {
        let Some(spec) = workspace::spec(&ask.call.name) else {
            return self.own.map_or(Done::Never, |own| own.carry_out(ask, control));
        };
        let Some(arguments) = spec.read(&ask.call.arguments) else { return Done::Never };
        let project = self.workspace.get().project.clone();
        let mut more = json!({"tool": spec.tool.name, "project": project, "arguments": arguments});
        let operation = if spec.kind.has_effects() {
            // Everything with the same group belongs together for whoever wants to undo it.
            more["group"] = json!({"amendments": ask.revision, "request": ask.request});
            more["approval"] = self.workspace.get().approved(ask.call).into();
            self.operation(ask)
        } else {
            self.number()
        };
        if spec.has_body() {
            more["most_bytes"] = PIECE.into();
        }
        if spec.tool.name == "read_selection"
            && let Some(selection) = &*lock(&self.selection)
        {
            more["selection"] = selection.as_str().into();
        }
        if spec.tool.name == "insert_figure" {
            more["figure"] = self.figure(ask.call).into();
        }
        let line = self.line("request", &operation, more);
        let has_effects = spec.kind.has_effects();
        let is_allowed = || is_due(has_effects, control) && self.permit(ask) == Permit::Allow;
        let (base, written) = before(&arguments);
        match self.exchange((spec, arguments), &operation, line, false, is_allowed, control) {
            Exchange::Answered(answer) => self.served(spec, (&base, written), &operation, answer),
            Exchange::Never => Done::Never,
            Exchange::Open => {
                // It can have happened.
                self.workspace.get().outdate();
                Done::Open
            }
        }
    }

    fn settle(&self, ask: &Ask<'_>, control: &Control) -> Done {
        let spec = workspace::spec(&ask.call.name).filter(|spec| spec.is_among(&self.capabilities));
        let Some((spec, arguments)) = spec.and_then(|spec| Some((spec, spec.read(&ask.call.arguments)?))) else {
            return Done::Open;
        };
        let (operation, project) = (self.operation(ask), self.workspace.get().project.clone());
        let more = json!({"tool": spec.tool.name, "project": project, "arguments": arguments});
        let line = self.line("reconcile", &operation, more);
        let is_wanted = || !control.cancel().tripped();
        let (base, written) = before(&arguments);
        match self.exchange((spec, arguments), &operation, line, true, is_wanted, control) {
            Exchange::Answered(answer) => self.served(spec, (&base, written), &operation, answer),
            Exchange::Never | Exchange::Open => Done::Open,
        }
    }

    fn ask(&self, ask: &Ask<'_>, others: &VecDeque<Call>) -> Option<String> {
        let id = opaque().ok()?;
        Some(self.workspace.get().ask(format!("a{}", &id[..12]), ask, others))
    }

    fn is_shared(&self) -> bool {
        true
    }

    fn look(&self, control: &Control) -> bool {
        let name = |name: &str, value: &str| (name.to_owned(), Value::from(value));
        let (passages, builds) = {
            let workspace = self.workspace.get();
            (workspace.relies_on(), workspace.builds())
        };
        let lists_changes = CHANGES.is_among(&self.capabilities);
        if !lists_changes {
            // A host before this one has said that, and this one cannot say whether it still holds.
            self.workspace.get().doubt_lean();
        }
        let (mut passages, mut looks) = (passages, 0);
        while lists_changes && !passages.is_empty() && looks <= LOOKS {
            for (document, since) in passages {
                let arguments = Map::from_iter([name("document", &document), name("revision", &since)]);
                let result = match (looks < LOOKS).then(|| self.find_out(&CHANGES, arguments, control)) {
                    Some(Exchange::Answered(Answer::Completed(result))) => Some(result),
                    // Whoever still writes there does not wait for anybody.
                    Some(Exchange::Answered(_)) | None => None,
                    Some(Exchange::Never | Exchange::Open) => return false,
                };
                self.workspace.get().moved(&document, &since, result.as_ref());
            }
            // Only what is known up to the same moment shows what stands in between.
            passages = self.workspace.get().relies_on();
            let all = passages.clone();
            passages.retain(|(document, at)| all.iter().any(|(other, then)| other == document && then != at));
            looks += 1;
        }
        // Only the host knows everything that a build has read.
        for document in builds {
            let spec = workspace::spec("read_build").filter(|spec| spec.is_among(&self.capabilities));
            let result =
                match spec.map(|spec| self.find_out(spec, Map::from_iter([name("document", &document)]), control)) {
                    Some(Exchange::Answered(Answer::Completed(result))) => Some(result),
                    Some(Exchange::Answered(_)) | None => None,
                    Some(Exchange::Never | Exchange::Open) => return false,
                };
            self.workspace.get().is_built(&document, result.as_ref());
        }
        true
    }

    fn note(&self) -> Option<String> {
        self.workspace.get().note()
    }

    fn findings(&self) -> Option<String> {
        self.workspace.get().findings()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Limits;
    use crate::stdio::TEXT_BYTES;
    use crate::turn::Grant;
    use crate::workspace::{Scope, Workspace};

    fn hands(permission: Permission) -> (Arc<Hands>, Arc<Outbox>) {
        let outbox = Arc::<Outbox>::default();
        let mut workspace = Workspace::new(&Scope { project: "p".into(), permission, trusted: true });
        let passage = json!({"document": "d", "revision": "r", "start": 0, "end": 1, "line": 1, "total": 1, "kind": "tex", "text": "a"});
        workspace.learn(workspace::spec("read_document").unwrap(), "", passage.as_object().unwrap());
        let capabilities = Arc::from(["workspace", "edits"]);
        (
            Hands::new("r", capabilities, None, Shared::new(workspace), (None, None), outbox.clone(), Arc::default()),
            outbox,
        )
    }

    fn edit() -> Call {
        let arguments = json!({"document": "d", "revision": "r", "changes": [{"old": "a", "new": "b"}]});
        Call { id: "c1".into(), name: "edit_document".into(), arguments: arguments.to_string() }
    }

    fn ask(call: &Call) -> Ask<'_> {
        Ask {
            call,
            operation: 1,
            request: 1,
            origin: None,
            question: 1,
            revision: 0,
            grant: Grant::new(false, 24, None),
        }
    }

    fn control() -> Control {
        Control::new(false, Limits::standard(false))
    }

    #[test]
    fn what_is_not_allowed_any_more_never_leaves() {
        let (hands, outbox) = hands(Permission::Auto);
        let call = edit();
        assert_eq!(hands.permit(&ask(&call)), Permit::Allow);
        // Somebody changes their mind after that was looked up.
        hands.allow(Permission::ReadOnly);
        assert!(matches!(hands.carry_out(&ask(&call), &control()), Done::Never));
        outbox.close();
        assert_eq!(outbox.next(), None);
    }

    #[test]
    fn a_stop_gets_through_while_the_host_reads_nothing() {
        let (hands, outbox) = hands(Permission::Auto);
        let control = Arc::new(control());
        outbox.boundary("x".repeat(TEXT_BYTES));
        let (worker, stopped) = (hands.clone(), control.clone());
        let work = std::thread::spawn(move || {
            let call = edit();
            matches!(worker.carry_out(&ask(&call), &stopped), Done::Never)
        });
        waits(&hands);
        control.stop();
        assert!(work.join().unwrap(), "nothing has left, so nothing can have happened");
        outbox.close();
        assert_eq!(outbox.next().map(|line| line.len()), Some(TEXT_BYTES));
        assert_eq!(outbox.next(), None);
    }

    /// Something that takes back what is allowed.
    type Act = fn(&Hands, &Control);

    /// The host has made no room yet, so what is about to leave is still here.
    #[test]
    fn nothing_leaves_after_somebody_has_forbidden_it() {
        let forbid: [(&str, Act); 5] = [
            ("permission", |hands, _| hands.allow(Permission::ReadOnly)),
            ("another permission", |hands, _| hands.allow(Permission::Ask)),
            ("addition", |_, control| assert!(control.amend("Rather not."))),
            ("pause", |_, control| control.pause()),
            ("nobody there", |_, control| control.leave_alone(true)),
        ];
        for (case, forbid) in forbid {
            let (hands, outbox) = hands(Permission::Auto);
            let control = Arc::new(control());
            outbox.boundary("x".repeat(TEXT_BYTES));
            let (worker, controlled) = (hands.clone(), control.clone());
            let work = std::thread::spawn(move || {
                let call = edit();
                matches!(worker.carry_out(&ask(&call), &controlled), Done::Never)
            });
            waits(&hands);
            forbid(&hands, &control);
            assert_eq!(outbox.next().map(|line| line.len()), Some(TEXT_BYTES), "{case}");
            assert!(work.join().unwrap(), "{case}");
            outbox.close();
            assert_eq!(outbox.next(), None, "{case}: the host hears nothing of it");
        }
    }

    /// It is in the queue already, and still nobody has read it.
    #[test]
    fn what_is_still_in_the_queue_is_taken_back() {
        let forbid: [(&str, Act); 4] = [
            ("permission", |hands, _| hands.allow(Permission::ReadOnly)),
            ("pause", |hands, control| {
                control.pause();
                hands.hold(control);
            }),
            ("stop", |_, control| control.stop()),
            ("end of the session", |hands, _| hands.leave()),
        ];
        for (case, forbid) in forbid {
            let (hands, outbox) = hands(Permission::Auto);
            let control = Arc::new(control());
            outbox.boundary("before".into());
            let (worker, controlled) = (hands.clone(), control.clone());
            let work = std::thread::spawn(move || {
                let call = edit();
                matches!(worker.carry_out(&ask(&call), &controlled), Done::Never)
            });
            is_queued(&hands);
            hands.hold(&control);
            forbid(&hands, &control);
            assert!(work.join().unwrap(), "{case}");
            outbox.boundary("after".into());
            outbox.close();
            let left: Vec<_> = std::iter::from_fn(|| outbox.next()).collect();
            assert_eq!(left, ["before", "after"], "{case}");
        }
    }

    /// By the time that the host hears of a stop or a pause, not even a build can leave any more.
    #[test]
    fn a_build_in_the_queue_is_taken_back_at_once() {
        let forbid: [fn(&Control); 2] = [|control| control.pause(), |control| control.stop()];
        for forbid in forbid {
            let (hands, outbox) = hands(Permission::Auto);
            let spec = workspace::spec("build_document").unwrap();
            let place = Arc::new(AtomicU64::new(0));
            outbox.offer("build".into(), || true, |at| place.store(at, Ordering::SeqCst));
            let request = Request {
                operation: "q1".into(),
                spec,
                arguments: Map::new(),
                answer: None,
                place,
                is_question: false,
                is_withdrawn: false,
            };
            lock(&hands.slot.state).request = Some(request);
            let control = control();
            hands.hold(&control);
            forbid(&control);
            hands.hold(&control);
            outbox.close();
            assert_eq!(outbox.next(), None);
        }
    }

    /// The host reads nothing, and in the meantime the time is over for which nobody has to be there.
    #[test]
    fn nothing_leaves_once_the_user_should_be_back() {
        let (hands, outbox) = hands(Permission::Auto);
        let control = Arc::new(control());
        control.leave_alone(true);
        control.consent(Some(control.now() + Duration::from_millis(200)));
        let call = edit();
        assert!(matches!(hands.carry_out(&ask(&call), &control), Done::Never));
        outbox.close();
        assert_eq!(outbox.next(), None);
    }

    /// Whenever that time ends, also between two looks at the clock.
    #[test]
    fn nobody_waits_for_what_can_never_leave() {
        for moment in 1..40 {
            let (looks, start) = (AtomicU64::new(0), Instant::now());
            let clock = Arc::new(move || start + Duration::from_millis(looks.fetch_add(1, Ordering::SeqCst)));
            let control = Control::with_clock(false, Limits::standard(false), clock);
            control.leave_alone(true);
            control.consent(Some(start + Duration::from_millis(moment)));
            let (hands, _outbox) = hands(Permission::Auto);
            let (over, is_over) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let call = edit();
                over.send(matches!(hands.carry_out(&ask(&call), &control), Done::Never)).ok();
            });
            assert_eq!(is_over.recv_timeout(Duration::from_secs(20)), Ok(true), "{moment}");
        }
    }

    /// What has become of a change matters, whatever holds for the next one.
    #[test]
    fn a_question_about_a_change_stays_in_the_queue() {
        let (hands, outbox) = hands(Permission::Auto);
        let control = Arc::new(control());
        let (worker, controlled) = (hands.clone(), control.clone());
        let work = std::thread::spawn(move || {
            let call = edit();
            matches!(worker.settle(&ask(&call), &controlled), Done::Served(_))
        });
        is_queued(&hands);
        control.pause();
        hands.hold(&control);
        hands.allow(Permission::ReadOnly);
        let line: Value = serde_json::from_str(&outbox.next().unwrap()).unwrap();
        assert_eq!(line["event"], "reconcile");
        hands.answer(line["operation"].as_str().unwrap(), "refused", Some("cancelled"), None).unwrap();
        assert!(work.join().unwrap());
    }

    /// Whoever takes a permission back gets the request first and then, once, that it is not wanted any more.
    #[test]
    fn what_has_left_is_called_off_once() {
        let (hands, outbox) = hands(Permission::Auto);
        let control = Arc::new(control());
        let (worker, controlled) = (hands.clone(), control.clone());
        let work = std::thread::spawn(move || {
            let call = edit();
            matches!(worker.carry_out(&ask(&call), &controlled), Done::Served(_))
        });
        assert!(outbox.next().unwrap().contains("\"request\""));
        hands.allow(Permission::Auto);
        hands.allow(Permission::Ask);
        hands.allow(Permission::ReadOnly);
        control.stop();
        assert!(outbox.next().unwrap().contains("\"withdraw\""));
        hands.answer("r.1", "refused", Some("cancelled"), None).unwrap();
        assert!(work.join().unwrap());
        outbox.close();
        assert_eq!(outbox.next(), None);
    }

    #[test]
    fn nobody_answers_what_has_not_left() {
        let (hands, outbox) = hands(Permission::Auto);
        let control = Arc::new(control());
        outbox.boundary("x".repeat(TEXT_BYTES));
        let (worker, controlled) = (hands.clone(), control.clone());
        let work = std::thread::spawn(move || {
            let call = edit();
            matches!(worker.carry_out(&ask(&call), &controlled), Done::Never)
        });
        waits(&hands);
        assert_eq!(hands.answer("r.1", "refused", Some("cancelled"), None), Err("unknown_operation"));
        control.stop();
        assert!(work.join().unwrap());
    }

    /// The user goes and comes back while Lemma asks what has changed. That is no answer.
    #[test]
    fn a_look_that_was_called_off_has_seen_nothing() {
        for is_back in [true, false] {
            let (mut hands, outbox) = hands(Permission::Auto);
            Arc::get_mut(&mut hands).unwrap().capabilities = Arc::from(["workspace", "changes"]);
            let control = Arc::new(control());
            let (worker, controlled) = (hands.clone(), control.clone());
            let work = std::thread::spawn(move || worker.look(&controlled));
            waits(&hands);
            if is_back {
                let line: Value = serde_json::from_str(&outbox.next().unwrap()).unwrap();
                let result = r#"{"document":"d","revision":"r2","changes":[]}"#;
                let result = serde_json::from_str::<&RawValue>(result).unwrap();
                hands.answer(line["operation"].as_str().unwrap(), "completed", None, Some(result)).unwrap();
            } else {
                is_queued(&hands);
                control.leave_alone(true);
                hands.hold(&control);
                control.leave_alone(false);
                hands.hold(&control);
            }
            assert_eq!(work.join().unwrap(), is_back);
        }
    }

    /// Waits until the request is where the host can read it.
    fn is_queued(hands: &Hands) {
        let start = Instant::now();
        while !lock(&hands.slot.state).request.as_ref().is_some_and(Request::has_left) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    fn waits(hands: &Hands) {
        let start = Instant::now();
        while lock(&hands.slot.state).request.is_none() {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_host_that_leaves_during_a_change_leaves_it_open() {
        let (hands, outbox) = hands(Permission::Auto);
        let worker = hands.clone();
        let work = std::thread::spawn(move || {
            let call = edit();
            matches!(worker.carry_out(&ask(&call), &control()), Done::Open)
        });
        assert!(outbox.next().unwrap().contains("\"r.1\""));
        hands.leave();
        assert!(work.join().unwrap());
    }
}
