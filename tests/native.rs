//! A question that OpenAI itself keeps the model at: whose time it is, when that is over and what a request costs. OpenAI
//! is a server on this computer that follows its guide to the letter, and time passes only when a test says so.

mod support;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::engine::{
    Checked, Checker, Control, Conversation, Event, Failure, Limits, Mode, Outcome, Provider, Tool, Tools, Work,
};
use lemma::http::Client;
use lemma::openai::{FACTS, OpenAi};
use lemma::price::DOLLAR;
use lemma::provider::Credential;
use lemma::record::Recorder;
use lemma::store::{Count, More, Party, Place, Question, Saved, Status, Store};
use lemma::turn::{Bound, Reason};
use rusqlite::Connection;
use serde_json::{Value, json};
use support::Scratch;
use support::server::{Reply, Server};
use support::timed::{
    DAY, Verdict, call, complete, expire, is_native, judge, look, opening, thought, turn_away, words,
};
use zeroize::Zeroizing;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
/// Monday, 7 December 2026, 14:00 UTC.
const MONDAY: i64 = 1_796_652_000_000;
const LIMITS: Limits =
    Limits { requests: Some(24), time: Some(Duration::from_secs(90 * 60 * 60)), cost: Some(20 * DOLLAR) };
const PROBLEM: &str = "Show that n³ - n is always a multiple of 6.";
const ANSWER: &str = "It is (n-1)n(n+1), so 2 and 3 both divide it.";

/// What time it is for OpenAI, and how much time has passed for everybody.
#[derive(Clone, Default)]
struct Time(Arc<AtomicI64>);

impl Time {
    fn pass(&self, time: i64) {
        self.0.fetch_add(time, SeqCst);
    }

    fn now(&self) -> i64 {
        MONDAY + self.0.load(SeqCst)
    }
}

struct Fixed;

impl Credential for Fixed {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(Zeroizing::new("synthetic-token".into()))
    }
}

/// Accepts the argument "good". Time can pass while it runs.
struct Slow(Time, AtomicI64, AtomicU32);

impl Checker for Slow {
    fn tool(&self) -> Tool {
        Tool { name: "check", about: "Checks.", schema: r#"{"type":"object","properties":{}}"# }
    }

    fn check(&self, arguments: &str) -> Checked {
        self.0.pass(self.1.load(SeqCst));
        self.2.fetch_add(1, SeqCst);
        let accepted = arguments.contains("good");
        let evidence = accepted.then(|| "ev-good".to_owned());
        Checked {
            accepted,
            evidence,
            output: format!("{accepted}"),
            summary: "a check".into(),
            failed: false,
            is_known: false,
        }
    }
}

/// What the server does with a request once it knows what the guide says about that.
type Answer = Box<dyn FnOnce(&Verdict, &Time, &mut Reply) + Send>;

/// A complete response with these items, after what there is to say about time.
fn say(items: Vec<Value>) -> Answer {
    Box::new(move |verdict, time, reply| {
        complete(reply, &[opening(verdict, time.now()), items].concat(), (900, 200));
    })
}

fn answer() -> Answer {
    say(vec![thought("end"), words("final_answer", ANSWER)])
}

/// The model thinks, looks at the clock and wants something checked.
fn ask_for(id: &'static str) -> Answer {
    Box::new(move |verdict, time, reply| {
        let own = [thought(id), words("commentary", "I will check a case."), call(id, "check", json!("good"))];
        let items = [&opening(verdict, time.now())[..], &look(id, time.now()), &own].concat();
        complete(reply, &items, (900, 200));
    })
}

fn after(minutes: i64, answer: Answer) -> Answer {
    Box::new(move |verdict, time, reply| {
        // OpenAI has decided about it before that.
        time.pass(minutes * MINUTE);
        answer(verdict, time, reply);
    })
}

struct World {
    scratch: Scratch,
    time: Time,
    /// How far the clock of this computer is from the one of OpenAI.
    skew: Arc<AtomicI64>,
    server: Server,
    answers: Arc<Mutex<VecDeque<Answer>>>,
    verdicts: Arc<Mutex<Vec<Verdict>>>,
    checker: Slow,
    saved: Option<Saved>,
    is_able: bool,
}

struct Asked {
    outcome: Outcome,
    events: Vec<String>,
}

impl World {
    fn new() -> Self {
        let (time, answers) = (Time::default(), Arc::<Mutex<VecDeque<Answer>>>::default());
        let verdicts = Arc::<Mutex<Vec<Verdict>>>::default();
        let (clock, next, log) = (time.clone(), answers.clone(), verdicts.clone());
        let server = Server::start(move |request, reply| {
            let verdict = judge(&request.json(), clock.now());
            log.lock().unwrap().push(verdict.clone());
            let answer = next.lock().unwrap().pop_front().expect("one request too many");
            match &verdict {
                Verdict::Wrong(words) => turn_away(reply, words),
                Verdict::Late => turn_away(reply, "The deadline has passed."),
                Verdict::Until(..) => answer(&verdict, &clock, reply),
            }
        });
        let checker = Slow(time.clone(), AtomicI64::new(0), AtomicU32::new(0));
        let (scratch, skew) = (Scratch::new(), Arc::default());
        Self { scratch, time, skew, server, answers, verdicts, checker, saved: None, is_able: true }
    }

    fn provider(&self) -> OpenAi {
        OpenAi {
            client: Arc::new(Client::new(false)),
            api: format!("{}/v1", self.server.url()),
            model: "gpt-6.3-astra".into(),
            effort: Some("high"),
            instructions: "Be brief.",
            tariff: (FACTS.tariff)("gpt-6.3-astra"),
            credential: Box::new(Fixed),
            measures: false,
            native: self.is_able,
        }
    }

    fn store(&self) -> Store {
        let (time, skew) = (self.time.clone(), self.skew.clone());
        let wall = Arc::new(move || time.now() + skew.load(SeqCst));
        Store::open(&self.scratch.path().join("home"), "cli", wall).unwrap().recovering()
    }

    fn native(&mut self, prompt: &str, limits: Limits, answers: Vec<Answer>) -> Asked {
        self.ask(prompt, true, false, limits, answers)
    }

    fn ask(&mut self, prompt: &str, native: bool, persist: bool, limits: Limits, answers: Vec<Answer>) -> Asked {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let submission = format!("s{}", NEXT.fetch_add(1, SeqCst));
        let (mut store, tool) = (self.store(), Some(self.checker.tool()));
        let mut history = match &self.saved {
            Some(saved) => store.history(saved, tool).unwrap(),
            None => Conversation::default(),
        };
        let work = if native {
            Work::begin_as(&mut history, prompt.into(), tool, Mode::Native, &self.provider())
        } else {
            Work::begin(&mut history, prompt.into(), tool, persist)
        };
        let question = Question { submission: &submission, request: "{}", prompt, persist, limits };
        let party = Party {
            payer: "payer-ada".into(),
            auth: Some("api_key".into()),
            provider: "openai".into(),
            model: "gpt-6.3-astra".into(),
            label: "GPT-6.3 Astra".into(),
            traits: None,
        };
        let (id, held) = store.fresh().unwrap();
        let place = self.saved.as_ref().map_or(Place::New(&party, &id), Place::In);
        let (saved, _, owned) = store.accept(place, None, &question, &history, &work).unwrap();
        history.keep();
        self.saved = Some(saved);
        let recorder = self.recorder(store, owned, &held);
        let control = recorder.control(persist, &limits, Vec::new());
        self.work(history, work, recorder, control, answers)
    }

    fn recorder(&self, store: Store, owned: lemma::store::Owned, held: &Arc<lemma::store::Held>) -> Arc<Recorder> {
        let (begun, time, start) = (Instant::now(), self.time.clone(), self.time.now());
        let clock = Arc::new(move || begun + Duration::from_millis((time.now() - start).unsigned_abs()));
        Arc::new(Recorder::new(Arc::new(Mutex::new(store)), owned, held, clock, Arc::default()))
    }

    /// Goes on in another process, once somebody has asked for it.
    fn resume(&mut self, more: More, answers: Vec<Answer>) -> Asked {
        let mut store = self.store();
        let saved = self.saved.clone().unwrap();
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        let run = store.unfinished(&saved).unwrap().into_iter().find(|run| run.status == Status::Paused).unwrap();
        let reopened = store.extend(&run, &saved, Some(self.checker.tool()), None, None, &more).unwrap();
        let recorder = self.recorder(store, reopened.owned, &held);
        let control = recorder.control(run.persist, &reopened.limits, reopened.amendments);
        self.work(reopened.conversation, reopened.work, recorder, control, answers)
    }

    fn work(
        &mut self,
        mut history: Conversation,
        work: Work,
        recorder: Arc<Recorder>,
        control: Control,
        answers: Vec<Answer>,
    ) -> Asked {
        *self.answers.lock().unwrap() = answers.into();
        let (mut provider, mut events) = (self.provider(), Vec::new());
        let answerer = (&mut provider as _, Some(&self.checker as &dyn Tools));
        let outcome = recorder.work(&mut history, work, answerer, &control, &mut |event| {
            events.extend(match event {
                Event::Rolled(_) => Some("rolled".to_owned()),
                Event::Attempt(number) => Some(format!("attempt {number}")),
                Event::Check { .. } => Some("check".into()),
                _ => None,
            });
        });
        let left = self.answers.lock().unwrap().len();
        assert_eq!(left, 0, "{left} answers are left: {outcome:?} {:?}", self.verdicts());
        Asked { outcome, events }
    }

    fn verdicts(&self) -> Vec<Verdict> {
        self.verdicts.lock().unwrap().clone()
    }

    fn bodies(&self) -> Vec<Value> {
        self.server.requests("/v1/responses").iter().map(|request| request.json()).collect()
    }

    /// What was new in the last request, compared with the one before.
    fn added(&self) -> Vec<Value> {
        let bodies = self.bodies();
        let [.., before, last] = &bodies[..] else { panic!("there was only one") };
        let (before, last) = (before["input"].as_array().unwrap(), last["input"].as_array().unwrap());
        assert_eq!(last[..before.len()], before[..], "what was sent before has changed");
        last[before.len()..].to_vec()
    }

    fn look(&self) -> Connection {
        Connection::open(self.scratch.path().join("home/cli/conversations.db")).unwrap()
    }

    fn number(&self, query: &str) -> Option<i64> {
        self.look().query_row(query, [], |row| row.get(0)).unwrap()
    }

    /// Until when the last question may go on at OpenAI, as it is saved, counted from the beginning of the test.
    fn cutoff(&self) -> Option<i64> {
        self.number("SELECT json_extract(work, '$.cutoff') FROM run ORDER BY key DESC LIMIT 1").map(|end| end - MONDAY)
    }
}

fn until(time: i64, reason: Option<&'static str>) -> Verdict {
    Verdict::Until(MONDAY + time, reason)
}

fn kinds(items: &[Value]) -> Vec<&str> {
    items.iter().map(|item| item["type"].as_str().or(item["role"].as_str()).unwrap()).collect()
}

fn time(minutes: u64) -> More {
    More { time: Some(Duration::from_secs(minutes * 60)), ..More::default() }
}

#[test]
fn a_native_question_is_one_attempt_with_everything_that_it_needs() {
    let mut world = World::new();
    world.checker.1.store(HOUR, SeqCst);
    let Asked { outcome, events } = world.native(PROBLEM, LIMITS, vec![ask_for("c1"), ask_for("c2"), answer()]);
    assert_eq!((outcome.reason, outcome.answer.as_str()), (Reason::Answered, ANSWER), "{outcome:?}");
    assert_eq!((outcome.requests, outcome.checks, outcome.attempts), (3, 2, 1));
    assert_eq!(events, ["check", "check"]);
    // The time that a check takes is a part of the same time.
    assert_eq!(world.verdicts(), [until(DAY, Some("activated")), until(DAY, None), until(DAY, None)]);
    assert_eq!(world.cutoff(), Some(DAY));
    let bodies = world.bodies();
    for body in &bodies {
        for field in ["model", "reasoning", "tools", "include", "max_tool_calls", "store"] {
            assert_eq!(body[field], bodies[0][field], "{field}");
        }
        assert!(!body.to_string().contains("effort"));
    }
    // Everything goes back in its place: what is about time, the sealed thoughts, the remark and the call.
    let clock = ["clock_call", "clock_call_output"];
    let rest = ["reasoning", "message", "function_call", "function_call_output"];
    let mut expected = vec!["current_time_reminder"];
    expected.extend(clock.iter().chain(&rest));
    assert_eq!(kinds(&world.added()), expected);
    let first = bodies[1]["input"].as_array().unwrap();
    let news = &first[bodies[0]["input"].as_array().unwrap().len()..];
    assert_eq!((news[0]["type"].as_str(), news[0]["reason"].as_str()), (Some("reasoning_deadline"), Some("activated")));
    assert_eq!(
        (news[4]["encrypted_content"].as_str(), news[5]["phase"].as_str()),
        (Some("sealed-c1=="), Some("commentary"))
    );
    // Nobody here has answered the clock.
    let results: Vec<_> = first.iter().filter(|item| item["type"] == "function_call_output").collect();
    assert_eq!((results.len(), &results[0]["call_id"]), (1, &json!("c1")));
}

#[test]
fn an_answer_is_the_end_whatever_it_says() {
    let mut world = World::new();
    let open = "I could not settle it. The case n = 7 is still open.";
    let asked = world.native(PROBLEM, LIMITS, vec![say(vec![words("final_answer", open)])]);
    assert_eq!((asked.outcome.reason, asked.outcome.requests, asked.outcome.attempts), (Reason::Answered, 1, 1));
    assert!(asked.events.is_empty());
    let text = world.bodies()[0].to_string();
    assert!(!text.contains("Persist") && !text.contains(r#""name":"report""#), "{text}");
}

#[test]
fn persist_cannot_be_turned_on_around_it() {
    let mut history = Conversation::default();
    let world = World::new();
    *world.answers.lock().unwrap() = vec![answer()].into();
    // Whoever has asked for both gets the one that the question has begun with.
    let control = Control::new(true, LIMITS);
    let work = Work::begin_as(&mut history, PROBLEM.into(), None, Mode::Native, &world.provider());
    let mut provider = world.provider();
    let job = lemma::engine::Job { provider: &mut provider, checker: None, control: &control, journal: None };
    let outcome = lemma::engine::go_on(&mut history, work, job, &mut |_| control.set_persist(true, &LIMITS));
    assert_eq!((outcome.reason, outcome.requests, outcome.attempts), (Reason::Answered, 1, 1));
    assert!(!control.grant().persist);
}

#[test]
fn a_result_that_comes_too_late_waits_for_somebody_to_ask_for_more_time() {
    let mut world = World::new();
    world.checker.1.store(25 * HOUR, SeqCst);
    let late = world.native(PROBLEM, LIMITS, vec![ask_for("c1")]).outcome;
    // Nothing is sent that OpenAI would only turn away.
    assert_eq!((late.reason, late.code.as_deref()), (Reason::Incomplete, Some("reasoning_deadline_exceeded")));
    assert_eq!((late.is_open, late.requests, late.checks), (true, 1, 1));
    assert_eq!(world.verdicts().len(), 1);
    assert_eq!(world.cutoff(), Some(DAY), "looking at it gives no time");

    let done = world.resume(More::default(), vec![answer()]).outcome;
    assert_eq!((done.reason, done.requests, done.checks), (Reason::Answered, 2, 1));
    assert_eq!(world.checker.2.load(SeqCst), 1, "the check does not run again");
    assert_eq!(world.verdicts()[1], until(25 * HOUR + DAY, Some("updated")));
    assert_eq!(world.cutoff(), Some(25 * HOUR + DAY));
    // First the result, and then the word about the time.
    let added = world.added();
    assert_eq!(kinds(&added[added.len() - 2..]), ["function_call_output", "configuration_update"]);
}

#[test]
fn time_that_ends_during_a_response_is_not_renewed_by_itself() {
    let mut world = World::new();
    let ends: Answer = Box::new(|_, time, reply| {
        time.pass(DAY + MINUTE);
        expire(reply, &[], (700, 5_000));
    });
    let ended = world.native(PROBLEM, LIMITS, vec![ask_for("c1"), ends]).outcome;
    assert_eq!((ended.reason, ended.code.as_deref()), (Reason::Incomplete, Some("reasoning_deadline_exceeded")));
    assert!(ended.is_open && ended.requests == 2);
    // It is known what that has cost, so nothing stays reserved.
    assert_eq!(world.number("SELECT output FROM dispatch WHERE number = 2"), Some(5_000));
    assert_eq!(ended.cost, world.number("SELECT sum(cost) FROM dispatch"));
    // What was found out before is still there.
    let done = world.resume(More::default(), vec![answer()]).outcome;
    assert_eq!((done.reason, done.checks), (Reason::Answered, 1));
    assert_eq!(world.verdicts()[2], until(DAY + MINUTE + DAY, Some("updated")));
}

#[test]
fn a_response_that_ends_after_its_time_counts() {
    let mut world = World::new();
    let outcome = world.native(PROBLEM, LIMITS, vec![after(25 * 60, answer())]).outcome;
    assert_eq!((outcome.reason, outcome.answer.as_str(), outcome.requests), (Reason::Answered, ANSWER, 1));
    // A call in it is carried out as well, but nothing follows.
    let mut world = World::new();
    let outcome = world.native(PROBLEM, LIMITS, vec![after(25 * 60, ask_for("c1"))]).outcome;
    assert_eq!((outcome.reason, outcome.is_open, outcome.checks), (Reason::Incomplete, true, 1));
}

#[test]
fn a_limit_of_the_user_comes_first() {
    let mut world = World::new();
    world.checker.1.store(16 * MINUTE, SeqCst);
    let limits = Limits { time: Some(Duration::from_secs(15 * 60)), ..LIMITS };
    let outcome = world.native(PROBLEM, limits, vec![ask_for("c1")]).outcome;
    assert_eq!((outcome.reason, outcome.is_open, outcome.requests), (Reason::Limit(Bound::Time), true, 1));
    // OpenAI would still let it go on, and that changes nothing.
    assert_eq!(world.resume(More::default(), Vec::new()).outcome.reason, Reason::Limit(Bound::Time));
    assert_eq!((world.cutoff(), world.verdicts().len()), (Some(DAY), 1));
    // More time here is not more time there.
    let outcome = world.resume(time(15), vec![answer()]).outcome;
    assert_eq!((outcome.reason, world.cutoff()), (Reason::Answered, Some(DAY)));
    assert_eq!(world.verdicts()[1], until(DAY, None));

    let mut world = World::new();
    let outcome = world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![ask_for("c1")]).outcome;
    assert_eq!((outcome.reason, outcome.is_open), (Reason::Limit(Bound::Requests), true));
    let more = More { requests: Some(Count::Of(3)), ..More::default() };
    assert_eq!(world.resume(more, vec![answer()]).outcome.reason, Reason::Answered);
    assert_eq!(world.verdicts()[1], until(DAY, None));
}

#[test]
fn going_on_much_later_says_first_that_the_time_is_over() {
    let mut world = World::new();
    world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![ask_for("c1")]);
    world.time.pass(30 * HOUR);
    let more = More { requests: Some(Count::Of(3)), ..More::default() };
    let outcome = world.resume(more, Vec::new()).outcome;
    assert_eq!((outcome.reason, outcome.is_open, outcome.requests), (Reason::Incomplete, true, 1));
    // Now somebody knows, and asks for it all the same.
    let outcome = world.resume(More::default(), vec![answer()]).outcome;
    assert_eq!(outcome.reason, Reason::Answered);
    assert_eq!(world.verdicts()[1], until(30 * HOUR + DAY, Some("updated")));
}

#[test]
fn no_process_and_no_clock_makes_the_time_longer() {
    let mut world = World::new();
    world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![ask_for("c1")]);
    // Somebody sets the clock of this computer back by a day, and another process goes on.
    world.time.pass(2 * HOUR);
    world.skew.store(-DAY, SeqCst);
    let more = More { requests: Some(Count::Of(1)), ..More::default() };
    world.resume(more, vec![ask_for("c2")]);
    assert_eq!(world.cutoff(), Some(DAY));
    // For a clock that is ahead, the time is over sooner.
    world.skew.store(DAY, SeqCst);
    let outcome = world.resume(more, Vec::new()).outcome;
    assert_eq!((outcome.reason, world.cutoff()), (Reason::Incomplete, Some(DAY)));
}

#[test]
fn a_new_window_brings_no_new_time() {
    let long = |id: &'static str| -> Answer {
        Box::new(move |verdict, time, reply| {
            let remark = words("commentary", &"The case is like the last one. ".repeat(1_000));
            let own = [thought(id), remark, call(id, "check", json!("good"))];
            complete(reply, &[opening(verdict, time.now()), own.into()].concat(), (900, 200));
        })
    };
    let mut world = World::new();
    world.checker.1.store(HOUR, SeqCst);
    world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![long("c1")]);
    // The next request begins with a record, so OpenAI knows of no earlier time.
    let full = |world: &World| {
        let context = world.provider().room().context as i64;
        world.look().execute("UPDATE conversation SET tokens = ?1, counted = items", [context]).unwrap();
    };
    full(&world);
    let more = More { requests: Some(Count::Of(3)), ..More::default() };
    let asked = world.resume(more, vec![ask_for("c2"), answer()]);
    assert_eq!((asked.outcome.reason, &asked.events[0][..]), (Reason::Answered, "rolled"));
    assert_eq!(world.verdicts()[1], until(HOUR + DAY, Some("activated")));
    assert_eq!(world.cutoff(), Some(DAY), "the time from before still counts");

    // The same, and by now it is over.
    let mut world = World::new();
    world.checker.1.store(HOUR, SeqCst);
    world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![long("c1")]);
    full(&world);
    world.checker.1.store(DAY, SeqCst);
    let late = world.resume(more, vec![ask_for("c2")]).outcome;
    assert_eq!((late.reason, late.is_open, late.requests), (Reason::Incomplete, true, 2));
}

#[test]
fn what_openai_says_about_the_time_only_ever_makes_it_shorter() {
    let deadline = |time: i64, reason: &str| json!({"type": "reasoning_deadline", "id": "rd", "deadline": support::timed::stamp(MONDAY + time), "reason": reason});
    let silent = |id: &'static str, items: Vec<Value>| -> Answer {
        Box::new(move |_, _, reply| {
            complete(reply, &[items, vec![call(id, "check", json!("good"))]].concat(), (900, 200));
        })
    };
    let once = Limits { requests: Some(1), ..LIMITS };
    for (items, expected) in [
        // Without a word about it, it is as long as the guide says.
        (vec![], DAY),
        (vec![deadline(DAY, "activated"), deadline(DAY, "activated")], DAY),
        (vec![deadline(3 * DAY, "turn_start")], DAY),
        (vec![deadline(HOUR, "activated")], HOUR),
        (vec![deadline(HOUR, "activated"), deadline(5 * HOUR, "updated")], 5 * HOUR),
        (vec![json!({"type": "reasoning_deadline", "id": "rd", "reason": "activated"})], DAY),
        // What nobody can read takes nothing back.
        (
            vec![deadline(HOUR, "activated"), json!({"type": "reasoning_deadline", "id": "rd", "deadline": "soon"})],
            HOUR,
        ),
    ] {
        let mut world = World::new();
        world.native(PROBLEM, once, vec![silent("c1", items.clone())]);
        assert_eq!(world.cutoff(), Some(expected), "{items:?}");
    }
    // Later, too, and the one from before does not come back.
    let mut world = World::new();
    world.native(PROBLEM, once, vec![silent("c1", vec![deadline(5 * HOUR, "activated")])]);
    let more = More { requests: Some(Count::Of(1)), ..More::default() };
    world.resume(more, vec![silent("c2", vec![deadline(9 * HOUR, "updated")])]);
    assert_eq!(world.cutoff(), Some(5 * HOUR));
    world.resume(more, vec![silent("c3", vec![deadline(4 * HOUR, "updated")])]);
    assert_eq!(world.cutoff(), Some(4 * HOUR));
}

#[test]
fn every_question_has_a_time_of_its_own() {
    let mut world = World::new();
    world.native(PROBLEM, LIMITS, vec![answer()]);
    world.time.pass(30 * HOUR);
    // Whether OpenAI begins again by itself depends on what it takes for an answer, so Lemma always says it.
    world.native("And for n⁵ - n?", LIMITS, vec![answer()]);
    assert_eq!(world.verdicts()[1], until(30 * HOUR + DAY, Some("turn_start")));
    assert_eq!(world.cutoff(), Some(30 * HOUR + DAY));

    // The last question has no answer, so its time would go on.
    world.native("And for n⁷ - n?", Limits { requests: Some(1), ..LIMITS }, vec![ask_for("c1")]);
    world.time.pass(2 * HOUR);
    world.native("And for n⁹ - n?", LIMITS, vec![answer()]);
    assert_eq!(world.verdicts()[3], until(32 * HOUR + DAY, Some("updated")));
    assert_eq!(world.cutoff(), Some(32 * HOUR + DAY));
}

#[test]
fn an_ordinary_question_takes_nothing_along_that_only_a_native_one_can() {
    for persist in [false, true] {
        let mut world = World::new();
        world.native(PROBLEM, LIMITS, vec![ask_for("c1"), answer()]);
        let usual: Answer = Box::new(|_, _, reply| {
            let report = call("r1", "report", json!({"status": "complete", "addressed": []}));
            complete(reply, &[words("final_answer", "By Fermat."), report], (900, 20));
        });
        let plain: Answer = Box::new(|_, _, reply| complete(reply, &[words("final_answer", "By Fermat.")], (900, 20)));
        let asked = world.ask("And for n⁵ - n?", false, persist, LIMITS, vec![if persist { usual } else { plain }]);
        assert_eq!((asked.outcome.reason, asked.events), (Reason::Answered, vec!["rolled".to_owned()]));
        let body = world.bodies().pop().unwrap();
        assert!(!is_native(&body) && body["reasoning"] == json!({"effort": "high"}), "the effort is what it was");
        assert!(body["input"].to_string().contains(ANSWER), "what was found out is still known");
        // Once is enough.
        let asked = world.ask("Thanks. And why?", false, false, LIMITS, vec![say_plainly("Because p divides it.")]);
        assert!(asked.events.is_empty(), "{:?}", asked.events);
        // Another native question begins its own time.
        world.native("And for n⁷ - n?", LIMITS, vec![answer()]);
        assert!(matches!(world.verdicts().last(), Some(Verdict::Until(_, Some("activated")))));
    }
}

fn say_plainly(text: &'static str) -> Answer {
    Box::new(move |_, _, reply| complete(reply, &[words("final_answer", text)], (900, 20)))
}

#[test]
fn it_never_goes_on_as_something_else() {
    let mut world = World::new();
    world.native(PROBLEM, Limits { requests: Some(1), ..LIMITS }, vec![ask_for("c1")]);
    world.is_able = false;
    let more = More { requests: Some(Count::Of(3)), ..More::default() };
    let outcome = world.resume(more, Vec::new()).outcome;
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Paused, Some("native_unsupported")));
    assert!(outcome.is_open && outcome.requests == 1);
    // Neither does a new one.
    let mut other = World { is_able: false, ..World::new() };
    let outcome = other.native(PROBLEM, LIMITS, Vec::new()).outcome;
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Paused, Some("native_unsupported")));
    assert_eq!((outcome.requests, other.server.connections()), (0, 0));
    world.is_able = true;
    assert_eq!(world.resume(More::default(), vec![answer()]).outcome.reason, Reason::Answered);
}

#[test]
fn a_reservation_pays_for_everything_that_can_be_read_again() {
    let hangs_up: Answer = Box::new(|_, _, reply| {
        reply.stream();
        reply.hang_up();
    });
    let mut world = World::new();
    let limits = Limits { cost: Some(3 * DOLLAR), ..LIMITS };
    let lost = world.native(PROBLEM, limits, vec![hangs_up]).outcome;
    assert_eq!((lost.reason, lost.code.as_deref()), (Reason::Interrupted, Some("connection_lost")));
    // Nobody knows what has become of it, so all of it stays reserved.
    let reserved = world.number("SELECT reserved FROM dispatch").unwrap();
    assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'unknown' AND cost IS NULL"), Some(1));
    assert_eq!(lost.cost, Some(reserved));
    let most = world.bodies()[0]["max_output_tokens"].as_i64().unwrap();
    // $40 to write a million tokens and $10 to read them, twice more for each token.
    assert!(reserved >= most * (40 + 2 * 10) * 1_000_000 && reserved <= 3 * DOLLAR, "{reserved} for {most}");
    // What is left is not enough for another one.
    let stuck = world.resume(More::default(), Vec::new()).outcome;
    assert_eq!((stuck.reason, stuck.requests), (Reason::Limit(Bound::Cost), 1));

    // One that turns out dearer than it could have been is the last one.
    let mut world = World::new();
    let dear: Answer = Box::new(|verdict, time, reply| {
        let items = [opening(verdict, time.now()), vec![call("c1", "check", json!("good"))]].concat();
        complete(reply, &items, (900_000, 200));
    });
    let outcome = world.native(PROBLEM, limits, vec![dear]).outcome;
    assert_eq!((outcome.reason, outcome.is_open), (Reason::Limit(Bound::Cost), false));
}

#[test]
fn what_was_read_several_times_does_not_look_like_a_long_conversation() {
    let mut world = World::new();
    let long: Answer = Box::new(|_, _, reply| {
        complete(reply, &[words("final_answer", &"It is like the last case. ".repeat(24_000))], (900, 150_000));
    });
    let limits = Limits { cost: Some(100 * DOLLAR), ..LIMITS };
    world.ask(PROBLEM, false, false, limits, vec![long]);
    let often: Answer = Box::new(|verdict, time, reply| {
        let items = [opening(verdict, time.now()), vec![call("c1", "check", json!("good"))]].concat();
        // Three times the same. A conversation that is really of this length would begin a new window.
        complete(reply, &items, (450_000, 200));
    });
    let asked = world.native("And for n⁵ - n?", limits, vec![often, answer()]);
    assert_eq!((asked.outcome.reason, asked.events), (Reason::Answered, vec!["check".to_owned()]));
}

#[test]
fn there_is_nothing_to_renew_where_nothing_has_begun() {
    let mut world = World::new();
    let fails: Answer = Box::new(|_, _, reply| reply.json(500, &json!({"error": {"code": "server_error"}})));
    world.ask(PROBLEM, false, false, LIMITS, vec![fails]);
    world.native("And for n⁵ - n?", LIMITS, vec![answer()]);
    assert_eq!(world.verdicts()[1], until(DAY, Some("activated")));
    assert!(!world.bodies()[1].to_string().contains("configuration_update"));
}

#[test]
fn a_provider_that_does_not_want_to_is_not_asked_again() {
    let mut world = World::new();
    let declines: Answer = Box::new(|_, _, reply| {
        reply.stream();
        reply.event(&json!({"type": "error", "error": {"type": "invalid_request_error", "code": "bio_policy"}}));
        reply.end();
    });
    let outcome = world.native(PROBLEM, LIMITS, vec![ask_for("c1"), declines]).outcome;
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Failed, Some("bio_policy")));
    assert!(!outcome.is_open && outcome.requests == 2);
    // The check from before is in the history all the same.
    assert_eq!(world.number("SELECT count(*) FROM item WHERE kind = 'result'"), Some(1));

    // OpenAI's clock is ahead, so it finds a request late that did not look like it.
    let mut world = World::new();
    world.checker.1.store(DAY - 2 * MINUTE, SeqCst);
    world.skew.store(0, SeqCst);
    let slow: Answer = Box::new(|verdict, time, reply| {
        let Verdict::Until(until, _) = verdict else { panic!("{verdict:?}") };
        let early = Verdict::Until(until - 3 * MINUTE, Some("activated"));
        let own = [opening(&early, time.now()), vec![call("c1", "check", json!("good"))]].concat();
        // Without a word about it, Lemma only knows what the guide says.
        let own: Vec<Value> = own.into_iter().filter(|item| item["type"] != "reasoning_deadline").collect();
        complete(reply, &own, (900, 200));
    });
    let late: Answer = Box::new(|_, _, reply| turn_away(reply, "SECRET words about a deadline"));
    let outcome = world.native(PROBLEM, LIMITS, vec![slow, late]).outcome;
    assert_eq!((outcome.reason, outcome.is_open, outcome.requests), (Reason::Failed, false, 2));
    assert!(!format!("{outcome:?}").contains("SECRET"));
    assert_eq!(world.number("SELECT cost FROM dispatch WHERE number = 2"), Some(0));
}

#[test]
fn a_process_that_is_gone_leaves_the_time_and_the_money_as_they_were() {
    let mut world = World::new();
    let dies: Answer = Box::new(|_, _, reply| {
        reply.stream();
        reply.hang_up();
    });
    world.native(PROBLEM, LIMITS, vec![ask_for("c1"), dies]);
    // As if the process had ended before it could write down how that went.
    let look = world.look();
    look.execute("UPDATE dispatch SET state = 'sent' WHERE number = 2", []).unwrap();
    look.execute("UPDATE run SET status = 'active', reason = NULL, code = NULL", []).unwrap();
    let mut store = world.store();
    let saved = world.saved.clone().unwrap();
    let held = store.hold(&saved.id).unwrap();
    store.recover(&saved, &held).unwrap();
    let run = store.latest(&saved).unwrap().unwrap();
    assert_eq!((run.status, run.code.as_deref()), (Status::Finished, Some("request_unresolved")));
    assert!(store.unfinished(&saved).unwrap().is_empty());
    let spent = store.spent(&saved, None).unwrap();
    assert!(spent.unresolved == 1 && spent.reserved > 0 && spent.requests == 2, "{}", spent.reserved);
    assert_eq!((world.cutoff(), world.verdicts().len()), (Some(DAY), 2));
    drop((store, held));
    // Whatever is asked next can build on the check, and says that its time is new.
    world.native("Go on.", LIMITS, vec![answer()]);
    assert_eq!(world.verdicts()[2], until(DAY, Some("updated")));
    assert!(world.bodies()[2]["input"].to_string().contains("sealed-c1=="));
}

fn seal(length: usize) -> Value {
    json!({"type": "reasoning", "id": "rs_long", "summary": [], "encrypted_content": "x".repeat(length)})
}

/// Sealed thoughts have far fewer tokens than bytes, and OpenAI says how many there are.
#[test]
fn long_thoughts_neither_use_up_the_limit_nor_begin_a_new_window() {
    for (length, cost) in [(60_000, 2 * DOLLAR), (250_000, 20 * DOLLAR)] {
        let mut world = World::new();
        let thinks = say(vec![seal(length), call("c1", "check", json!("good"))]);
        let asked = world.native(PROBLEM, Limits { cost: Some(cost), ..LIMITS }, vec![thinks, answer()]);
        assert_eq!((asked.outcome.reason, asked.events), (Reason::Answered, vec!["check".to_owned()]), "{length}");
        assert!(world.bodies()[1].to_string().len() > length);
    }
}

/// OpenAI renews the time only after a final answer. Whether the last one was that is not for Lemma to guess.
#[test]
fn a_new_question_begins_a_new_time_whatever_the_last_answer_was_called() {
    for phase in ["commentary", "final_answer"] {
        let mut world = World::new();
        assert_eq!(
            world.native(PROBLEM, LIMITS, vec![say(vec![words(phase, ANSWER)])]).outcome.reason,
            Reason::Answered
        );
        world.time.pass(30 * HOUR);
        assert_eq!(world.native("And for n⁵ - n?", LIMITS, vec![answer()]).outcome.reason, Reason::Answered, "{phase}");
        assert!(matches!(world.verdicts()[1], Verdict::Until(end, Some(_)) if end == MONDAY + 54 * HOUR), "{phase}");
        assert_eq!(world.cutoff(), Some(54 * HOUR));
        // As the guide has it: the change comes before what the user says next.
        assert_eq!(kinds(&world.added())[3..], ["configuration_update", "user"], "{phase}");
    }
}

#[test]
fn what_a_response_had_finished_before_its_time_was_over_goes_back() {
    let mut world = World::new();
    let ends: Answer = Box::new(|verdict, time, reply| {
        let half = json!({"type": "message", "id": "msg_half", "role": "assistant", "status": "incomplete",
            "phase": "commentary", "content": [{"type": "output_text", "text": "And th", "annotations": []}]});
        let own = [thought("late"), call("c1", "check", json!("good")), half];
        expire(reply, &[&opening(verdict, time.now())[..], &look("a", time.now()), &own].concat(), (900, 4_000));
        time.pass(DAY);
    });
    let asked = world.native(PROBLEM, LIMITS, vec![ends]);
    assert_eq!(asked.outcome.code.as_deref(), Some("reasoning_deadline_exceeded"));
    // Nobody was there any more to use what it had asked for.
    assert_eq!((asked.outcome.checks, asked.outcome.is_open), (0, true));
    assert_eq!(world.resume(time(60), vec![answer()]).outcome.reason, Reason::Answered);
    assert_eq!(world.verdicts()[1], until(2 * DAY, Some("updated")));
    let added = world.added();
    let expected = ["reasoning_deadline", "current_time_reminder", "clock_call", "clock_call_output", "reasoning"];
    assert_eq!(kinds(&added)[..5], expected);
    assert_eq!(added[4]["encrypted_content"], "sealed-late==");
    assert_eq!(kinds(&added)[5..7], ["function_call", "function_call_output"]);
    assert_eq!(kinds(&added).last(), Some(&"configuration_update"));
    let added = json!(added).to_string();
    assert!(!added.contains("And th"), "half a message is none");
    // The rest is part of the conversation, so nothing says that it is not.
    assert!(added.contains("Ask for this again") && !added.contains("nothing of it is part of"), "{added}");

    // What OpenAI had said about its time still counts.
    let mut world = World::new();
    let ends: Answer = Box::new(|_, time, reply| {
        let own = [opening(&until(5 * HOUR, Some("activated")), time.now()), vec![call("c1", "check", json!("good"))]];
        expire(reply, &own.concat(), (900, 4_000));
    });
    world.native(PROBLEM, LIMITS, vec![ends]);
    assert_eq!(world.cutoff(), Some(5 * HOUR));
    // Also if there was nothing else in it.
    let mut world = World::new();
    let ends: Answer = Box::new(|_, time, reply| {
        expire(reply, &opening(&until(5 * HOUR, Some("activated")), time.now()), (900, 4_000));
    });
    world.native(PROBLEM, LIMITS, vec![ends]);
    assert_eq!(world.cutoff(), Some(5 * HOUR));
}

#[test]
fn a_refusal_stays_one_even_if_the_response_breaks_off() {
    // Only the end of the response may have it.
    for (status, is_late) in
        [("completed", false), ("incomplete", false), ("completed", true), ("incomplete", true), ("in_progress", true)]
    {
        let mut world = World::new();
        let declines: Answer = Box::new(move |verdict, time, reply| {
            let mut refusal = words("final_answer", "");
            refusal["content"] = json!([{"type": "refusal", "refusal": "I cannot help with that."}]);
            refusal["status"] = json!(status);
            let items = [opening(verdict, time.now()), vec![refusal]].concat();
            if !is_late {
                return expire(reply, &items, (900, 4_000));
            }
            reply.stream();
            let usage = json!({"input_tokens": 900, "output_tokens": 4_000});
            let details = json!({"reason": "max_output_tokens"});
            let response =
                json!({"status": "incomplete", "incomplete_details": details, "output": items, "usage": usage});
            reply.event(&json!({"type": "response.incomplete", "response": response}));
            reply.end();
        });
        let asked = world.native(PROBLEM, LIMITS, vec![declines]);
        let end = (asked.outcome.reason, asked.outcome.is_open);
        assert_eq!(end, (Reason::Refused, false), "{status}: {:?}", asked.outcome);
        // Whole words about that belong to the conversation, and half of them do not.
        assert_eq!(world.native("And for n⁵ - n?", LIMITS, vec![answer()]).outcome.reason, Reason::Answered);
        assert_eq!(json!(world.added()).to_string().contains("I cannot help"), status == "completed", "{status}");
    }
}

#[test]
fn time_does_not_begin_with_a_request_that_was_turned_down() {
    let mut world = World::new();
    let busy: Answer = Box::new(|_, _, reply| reply.json(429, &json!({"error": {"code": "rate_limit_exceeded"}})));
    let asked = world.native(PROBLEM, LIMITS, vec![busy]);
    assert_eq!((asked.outcome.reason, asked.outcome.is_open), (Reason::Paused, true), "{:?}", asked.outcome);
    assert_eq!(world.cutoff(), None);
    world.time.pass(25 * HOUR);
    assert_eq!(world.resume(More::default(), vec![answer()]).outcome.reason, Reason::Answered);
    assert_eq!(world.cutoff(), Some(49 * HOUR));
}

/// Whatever OpenAI turns down is over for good, so Lemma does not let it come to that.
#[test]
fn nothing_leaves_in_the_last_moment() {
    let mut world = World::new();
    world.checker.1.store(DAY - MINUTE / 2, SeqCst);
    let asked = world.native(PROBLEM, LIMITS, vec![ask_for("c1")]);
    assert_eq!(asked.outcome.code.as_deref(), Some("reasoning_deadline_exceeded"));
    assert!(asked.outcome.is_open);
}

/// A completed response has read something. Whoever says otherwise has said nothing about what it costs.
#[test]
fn a_usage_of_nothing_releases_nothing() {
    let mut world = World::new();
    let free: Answer = Box::new(|verdict, time, reply| {
        complete(reply, &[opening(verdict, time.now()), vec![words("final_answer", ANSWER)]].concat(), (0, 0));
    });
    let asked = world.native(PROBLEM, LIMITS, vec![free]);
    assert_eq!(asked.outcome.reason, Reason::Answered);
    assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE cost IS NULL AND reserved > 0"), Some(1));
    assert!(asked.outcome.cost.unwrap() > DOLLAR);
}

/// Lemma never asks for a response by its name, so nothing depends on whether it has one.
#[test]
fn a_response_needs_no_name() {
    let mut world = World::new();
    let nameless: Answer = Box::new(|verdict, time, reply| {
        let items = [opening(verdict, time.now()), vec![call("c1", "check", json!("good"))]].concat();
        reply.stream();
        for (index, item) in items.iter().enumerate() {
            reply.event(&json!({"type": "response.output_item.done", "output_index": index, "item": item}));
        }
        let usage = json!({"input_tokens": 900, "output_tokens": 200});
        let response = json!({"status": "completed", "output": items, "usage": usage, "service_tier": "default"});
        reply.event(&json!({"type": "response.completed", "response": response}));
        reply.end();
    });
    let outcome = world.native(PROBLEM, LIMITS, vec![nameless, answer()]).outcome;
    assert_eq!((outcome.reason, outcome.requests), (Reason::Answered, 2));
    assert_eq!(world.verdicts()[1], until(DAY, None));
}

/// A list of questions does not depend on what only one of them needs.
#[test]
fn a_damaged_question_does_not_take_the_others_with_it() {
    let mut world = World::new();
    world.ask(PROBLEM, false, false, LIMITS, vec![answer()]);
    world.look().execute("UPDATE run SET work = 'damaged'", []).unwrap();
    let store = world.store();
    let latest = store.latest(world.saved.as_ref().unwrap());
    assert!(latest.is_ok_and(|run| run.is_some_and(|run| !run.is_native)));
}

#[test]
fn a_usual_question_is_saved_as_before() {
    let mut world = World::new();
    world.ask(PROBLEM, false, false, LIMITS, vec![say_plainly(ANSWER)]);
    let work: String = world.look().query_row("SELECT work FROM run", [], |row| row.get(0)).unwrap();
    for name in ["native", "cutoff", "renews"] {
        assert!(!work.contains(name), "{work}");
    }
    // And whatever was saved before there was any of this can still go on.
    let work: Work = serde_json::from_str(&work).unwrap();
    assert!(!work.is_native);
}
