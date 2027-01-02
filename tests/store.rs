//! Saved conversations: what a run leaves behind, and what another process can make of that.

#[path = "store/helpers.rs"]
mod helpers;
mod support;

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::context::{NOTE, Room};
use lemma::engine::{
    self, Call, Checked, Checker, Control, Conversation, Entry, Event, Failure, Fate, Item, Job, Journal, Limits,
    Outcome, Provider, REPORT, Request, Sample, Show, Tool, Tools, Usage, Work,
};
use lemma::price::{Rates, SEARCH, Tariff};
use lemma::record::{Bell, Message, Recorder};
use lemma::store::{self, Count, More, News, Owned, Party, Place, Question, Refusal, Run, Saved, Spent, Status, Store};
use lemma::turn::{Bound, Reason};
use lemma::web::Web;
use rusqlite::{Connection, params};
use serde_json::Value;
use support::Scratch;

const LIMITS: Limits = Limits { requests: Some(24), time: Some(Duration::from_secs(900)), cost: None };

/// Plays fixed replies, whoever asks, and writes down what each request contained.
#[derive(Default)]
struct Script {
    replies: VecDeque<Result<Sample, Failure>>,
    seen: Vec<Vec<String>>,
    /// The most that each response was allowed to write.
    outputs: Vec<Option<u64>>,
    tariff: Option<Tariff>,
    room: Room,
}

impl Provider for Script {
    fn room(&self) -> Room {
        self.room
    }

    fn tariff(&self) -> Option<Tariff> {
        self.tariff
    }

    fn sample(&mut self, request: &Request<'_>, _: &Cancel, text: &mut dyn FnMut(Show<'_>)) -> Result<Sample, Failure> {
        self.seen.push(request.items.iter().map(|item| format!("{item:?}")).collect());
        self.outputs.push(request.output);
        let reply = self.replies.pop_front().expect("one request too many")?;
        reply.text.split_inclusive(' ').for_each(|word| text(Show::Text(word)));
        Ok(reply)
    }
}

fn usage(input: u64, output: u64) -> Option<Usage> {
    Some(Usage { input, cached: Some(input / 2), written: None, output, ..Usage::default() })
}

fn replay(content: Value) -> Vec<Box<serde_json::value::RawValue>> {
    // The spaces belong to what the provider has sent, so they have to survive.
    vec![serde_json::value::RawValue::from_string(format!("{{ \"secret_reasoning\" :  {content} }}")).unwrap()]
}

fn say(text: &str) -> Result<Sample, Failure> {
    Ok(Sample { text: text.into(), replay: replay(text.into()), usage: usage(10, 3), ..Sample::default() })
}

fn call(id: &str, name: &str, arguments: &str) -> Call {
    Call { id: id.into(), name: name.into(), arguments: arguments.into() }
}

fn ask_for(id: &str, arguments: &str) -> Result<Sample, Failure> {
    let calls = vec![call(id, "check", arguments)];
    Ok(Sample { calls, replay: replay(id.into()), usage: usage(20, 5), ..Sample::default() })
}

fn settle(text: &str) -> Result<Sample, Failure> {
    let calls = vec![call("report", REPORT.name, r#"{"status":"complete"}"#)];
    Ok(Sample { calls, ..say(text)? })
}

/// Accepts the argument "good" and counts how often it runs.
#[derive(Default)]
struct Good(AtomicU32);

impl Checker for Good {
    fn tool(&self) -> Tool {
        Tool { name: "check", about: "Checks.", schema: "{}" }
    }

    fn check(&self, arguments: &str) -> Checked {
        self.0.fetch_add(1, Ordering::SeqCst);
        let accepted = arguments == "good";
        let evidence = accepted.then(|| "ev-good".to_owned());
        let (summary, output) = (format!("it is {arguments}"), format!("accepted={accepted}"));
        Checked { accepted, evidence, summary, output, failed: false, is_known: false }
    }
}

/// A process that dies after it has kept this much. Nothing that it does later leaves a trace.
struct Mortal {
    recorder: Arc<Recorder>,
    left: AtomicI64,
}

impl Journal for Mortal {
    fn keep(&self, entry: &Entry<'_>) -> Result<(), Failure> {
        if self.left.fetch_sub(1, Ordering::SeqCst) <= 0 {
            return Err(Failure::new(Reason::Failed, "dead"));
        }
        self.recorder.keep(entry)
    }

    fn read(&self, first: u64, last: u64) -> Result<Vec<(u64, Item)>, Failure> {
        self.recorder.read(first, last)
    }
}

struct World {
    scratch: Scratch,
    time: Arc<AtomicI64>,
    script: Script,
    checker: Good,
    /// What a question may cost.
    cap: Option<i64>,
}

fn party(payer: &str) -> Party {
    let (auth, provider) = (Some("api_key".into()), "openai".into());
    Party { payer: payer.into(), auth, provider, model: "m-1".into(), label: "M 1".into(), traits: None }
}

const ADA: &str = "payer-ada";

impl World {
    fn new(replies: Vec<Result<Sample, Failure>>) -> Self {
        let script = Script { replies: replies.into(), ..Script::default() };
        let time = Arc::new(AtomicI64::new(1_000_000));
        Self { scratch: Scratch::new(), time, script, checker: Good::default(), cap: None }
    }

    fn home(&self) -> PathBuf {
        self.scratch.path().join("home")
    }

    fn file(&self) -> PathBuf {
        self.home().join("cli/conversations.db")
    }

    /// Opens the store like a new process.
    fn try_open(&self) -> Result<Store, Refusal> {
        let time = self.time.clone();
        Store::open(&self.home(), "cli", Arc::new(move || time.load(Ordering::SeqCst)))
    }

    fn open(&self) -> Store {
        self.try_open().unwrap()
    }

    /// Looks at the file from outside.
    fn look(&self) -> Connection {
        Connection::open(self.file()).unwrap()
    }

    fn accept(
        &self,
        store: &mut Store,
        to: Option<&Saved>,
        prompt: &str,
        persist: bool,
    ) -> Result<(Saved, Run, Owned, Conversation, Work), Refusal> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let submission = format!("s{}", NEXT.fetch_add(1, Ordering::SeqCst));
        let mut history = match to {
            Some(saved) => store.history(saved, Some(self.checker.tool())).unwrap(),
            None => Conversation::default(),
        };
        let work = Work::begin(&mut history, prompt.into(), Some(self.checker.tool()), persist);
        let question = Question { submission: &submission, request: "{}", prompt, persist, limits: LIMITS };
        let ada = party(ADA);
        let (id, _held) = store.fresh()?;
        let place = to.map_or(Place::New(&ada, &id), Place::In);
        let (saved, run, owned) = store.accept(place, None, &question, &history, &work)?;
        history.keep();
        Ok((saved, run, owned, history, work))
    }

    /// Works on a run until it ends or the process dies after having kept this much.
    #[allow(clippy::too_many_arguments)]
    fn work(
        &mut self,
        store: Store,
        owned: Owned,
        mut history: Conversation,
        work: Work,
        persist: bool,
        amendments: Vec<String>,
        life: i64,
    ) -> Outcome {
        let held = store.hold("somewhere").unwrap();
        let recorder = Recorder::new(Arc::new(Mutex::new(store)), owned, &held, Arc::new(Instant::now), Arc::default());
        let recorder = Arc::new(recorder);
        let control = recorder.control(persist, &Limits { cost: self.cap, ..LIMITS }, amendments);
        let journal = Mortal { recorder: recorder.clone(), left: AtomicI64::new(life) };
        let job = Job {
            provider: &mut self.script,
            checker: Some(&self.checker),
            control: &control,
            journal: Some(&journal),
        };
        engine::go_on(&mut history, work, job, &mut |event| recorder.show(&event, control.cancel()))
    }

    fn ask(&mut self, to: Option<&Saved>, prompt: &str, persist: bool) -> (Saved, Run, Outcome) {
        let mut store = self.open();
        let (saved, run, owned, history, work) = self.accept(&mut store, to, prompt, persist).unwrap();
        let outcome = self.work(store, owned, history, work, persist, Vec::new(), i64::MAX);
        let store = self.open();
        (store.find(&saved.id).unwrap(), store.run(&run.id).unwrap(), outcome)
    }

    /// What a run has shown, without the pieces that text came in.
    fn shown(&self, run: &Run) -> Vec<String> {
        let events = self.open().events(run, 0, usize::MAX).unwrap();
        let mut list: Vec<String> = Vec::new();
        for (event, seq) in events.iter().zip(1..) {
            assert_eq!((event.seq, &event.run), (seq, &run.id));
            let event: Value = serde_json::from_str(&event.body).unwrap();
            match (event["event"].as_str().unwrap(), list.last_mut()) {
                ("text", Some(last)) if last.starts_with("text ") => last.push_str(event["delta"].as_str().unwrap()),
                ("text", _) => list.push(format!("text {}", event["delta"].as_str().unwrap())),
                (kind, _) => list.push(kind.into()),
            }
        }
        list
    }

    fn spent(&self, saved: &Saved, run: Option<&Run>) -> Spent {
        self.open().spent(saved, run).unwrap()
    }
}

/// Clears up like a process that comes to a conversation.
fn recover(store: &mut Store, saved: &Saved) -> Result<(), Refusal> {
    let held = store.hold(&saved.id)?;
    store.recover(saved, &held).map(drop)
}

/// The ring example: a wrong witness, an honest failure, the right one, and the answer.
fn ring() -> Vec<Result<Sample, Failure>> {
    vec![ask_for("c1", "bad"), say("That did not work."), ask_for("c2", "good"), settle("Done, see ev-good.")]
}

#[test]
fn a_conversation_goes_on_as_if_nobody_had_left() {
    let mut world = World::new(vec![ask_for("c1", "good"), say("A ring, see ev-good."), say("Then t² = 0.")]);
    let (saved, first, outcome) = world.ask(None, "Let t be  the class\nof x.", false);
    assert_eq!((outcome.reason, outcome.evidence.as_deref()), (Reason::Supported, Some("ev-good")));
    assert_eq!((saved.title.as_str(), first.status), ("Let t be the class of x.", Status::Finished));
    let (after, second, _) = world.ask(Some(&saved), "What is t²?", false);
    assert_eq!((&after.id, second.conversation.as_str()), (&saved.id, saved.id.as_str()));
    assert_ne!(first.id, second.id);

    // The same in one process, without any store.
    let mut other = World::new(vec![ask_for("c1", "good"), say("A ring, see ev-good."), say("Then t² = 0.")]);
    let mut history = Conversation::default();
    for prompt in ["Let t be  the class\nof x.", "What is t²?"] {
        let control = Control::new(false, LIMITS);
        let job = Job { provider: &mut other.script, checker: Some(&other.checker), control: &control, journal: None };
        engine::run(&mut history, prompt.into(), job, &mut |_: Event<'_>| {});
    }
    assert_eq!(world.script.seen, other.script.seen);
    assert_eq!(world.script.seen[2].iter().filter(|item| item.contains("class")).count(), 1);
}

#[test]
fn a_run_goes_on_wherever_it_was_cut_off() {
    let mut whole = World::new(ring());
    let (saved, run, expected) = whole.ask(None, "question", true);
    assert_eq!((expected.requests, expected.checks, expected.attempts), (4, 2, 2));
    let (spent, shown) = (whole.spent(&saved, None), whole.shown(&run));
    let (mut resumed, mut unresolved) = (0, 0);
    // One question, four requests, two checks, and the answer once more before what it cites is looked at: this is everything
    // that is ever kept.
    for life in 0..12 {
        let mut world = World::new(ring());
        let mut store = world.open();
        let (saved, run, owned, history, work) = world.accept(&mut store, None, "question", true).unwrap();
        let cut = world.work(store, owned, history, work, true, Vec::new(), life);
        let (sent, checks) = (world.script.seen.len(), world.checker.0.load(Ordering::SeqCst));
        assert!(cut.is_lost || life == 11, "{life}: {cut:?}");

        let mut store = world.open();
        recover(&mut store, &saved).unwrap();
        let left = store.run(&run.id).unwrap();
        assert_eq!((world.script.seen.len(), world.checker.0.load(Ordering::SeqCst)), (sent, checks));
        match (left.status, left.code.as_deref()) {
            (Status::Paused, Some("interrupted")) => {
                resumed += 1;
                let reopened =
                    store.extend(&left, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
                let (owned, history, work) = (reopened.owned, reopened.conversation, reopened.work);
                let outcome = world.work(store, owned, history, work, true, reopened.amendments, i64::MAX);
                assert_eq!(outcome, expected, "{life}");
                assert_eq!(world.script.seen, whole.script.seen, "{life}");
                // Only a check that had not been kept yet runs once more.
                assert!(world.checker.0.load(Ordering::SeqCst) <= 3);
                let now = world.spent(&saved, None);
                assert_eq!((now.requests, now.input, now.output, now.unknown), (4, spent.input, spent.output, 0));
                let mut seen = world.shown(&store_run(&world, &run));
                let end = seen.iter().position(|kind| kind == "paused").unwrap();
                assert_eq!(seen.drain(end..end + 2).collect::<Vec<_>>(), ["paused", "resumed"], "{life}");
                assert_eq!(seen, shown, "{life}");
            }
            (Status::Finished, Some("request_unresolved")) => {
                unresolved += 1;
                assert_eq!(store.extend(&left, &saved, None, None, None, &More::default()).err(), Some("not_paused"));
                let spent = world.spent(&saved, None);
                assert_eq!((spent.unresolved, spent.unknown, spent.requests), (1, 1, sent as i64), "{life}");
                assert_eq!(store.delete(&saved, false), Err("request_unresolved"));
            }
            (Status::Finished, None) => assert_eq!((life, sent), (11, 4)),
            other => panic!("{life}: {other:?}"),
        }
    }
    assert_eq!((resumed, unresolved), (7, 4));
}

fn store_run(world: &World, run: &Run) -> Run {
    world.open().run(&run.id).unwrap()
}

#[test]
fn nothing_is_accepted_or_sent_that_could_not_be_kept() {
    let mut world = World::new(vec![say("Hello."), say("Hello again.")]);
    let (saved, ..) = world.ask(None, "hello", false);
    let fail = |table: &str| {
        let trigger = format!("CREATE TRIGGER fail BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'x'); END");
        world.look().execute_batch(&trigger).unwrap();
    };
    let count = |table: &str| {
        let sql = format!("SELECT count(*) FROM {table}");
        world.look().query_row(&sql, [], |row| row.get::<_, i64>(0)).unwrap()
    };
    let tables = ["conversation", "run", "item", "event", "dispatch"];
    let before = tables.map(count);
    for table in ["run", "item", "event"] {
        fail(table);
        for to in [None, Some(&saved)] {
            let refused = world.accept(&mut world.open(), to, "another", false).err();
            assert_eq!((refused, tables.map(count)), (Some("history_unavailable"), before), "{table}");
        }
        world.look().execute_batch("DROP TRIGGER fail").unwrap();
    }

    fail("dispatch");
    let (_, run, outcome) = world.ask(Some(&saved), "another", false);
    assert_eq!((outcome.code.as_deref(), world.script.seen.len()), (Some("history_unavailable"), 1));
    // It certainly was not sent, so it can go on once that works.
    assert_eq!((run.status, run.code.as_deref()), (Status::Paused, Some("history_unavailable")));
    world.look().execute_batch("DROP TRIGGER fail").unwrap();
    let mut store = world.open();
    let reopened = store.extend(&run, &saved, None, None, None, &More::default()).unwrap();
    let outcome = world.work(store, reopened.owned, reopened.conversation, reopened.work, false, Vec::new(), i64::MAX);
    assert_eq!((outcome.answer.as_str(), outcome.requests, world.script.seen.len()), ("Hello again.", 1, 2));
}

#[test]
fn an_owner_that_was_replaced_changes_nothing() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, first, ..) = world.accept(&mut store, None, "question", false).unwrap();
    let held = store.hold(&saved.id).unwrap();
    assert_eq!(world.open().hold(&saved.id).err(), Some("conversation_busy"));
    drop(held);
    recover(&mut store, &saved).unwrap();
    let reopened = store.extend(&store_run(&world, &run), &saved, None, None, None, &More::default()).unwrap();
    let event = ["{\"event\":\"text\"}".to_owned()];
    assert_eq!(store.publish(&first, &News { events: &event, ..News::default() }), Err("superseded"));
    assert_eq!(store.pause(&first, "late"), Err("superseded"));
    assert_eq!(store.publish(&reopened.owned, &News { events: &event, ..News::default() }), Ok(4));
    // Nobody can take a run twice with what they knew before.
    assert_eq!(
        store.extend(&store_run(&world, &run), &saved, None, None, None, &More::default()).err(),
        Some("not_paused")
    );
}

#[test]
fn another_application_learns_nothing() {
    let mut world = World::new(vec![say("Hello.")]);
    let (saved, run, _) = world.ask(None, "a private question", false);
    let store = world.open();
    // What belongs to whom is there for everybody who has to decide about it.
    assert_eq!(
        (store.find(&saved.id).unwrap().party.payer, store.run(&run.id).unwrap().payer),
        (ADA.into(), ADA.into())
    );
    assert_eq!(store.list(Some("somebody"), None, 10).unwrap().len(), 0);
    assert_eq!(store.list(Some(&saved.party.provider), None, 10).unwrap().len(), 1);
    // Another application has another file, and nobody can pass this one off as theirs.
    let wall = store::wall();
    let other = Store::open(&world.home(), "host-exposition", wall.clone()).unwrap();
    assert_eq!(other.find(&saved.id).err(), Some("unknown_conversation"));
    assert_eq!(other.list(None, None, 10).unwrap().len(), 0);
    drop((store, other));
    fs::create_dir_all(world.home().join("host-other")).unwrap();
    fs::copy(world.file(), world.home().join("host-other/conversations.db")).unwrap();
    assert_eq!(Store::open(&world.home(), "host-other", wall).err(), Some("history_damaged"));
}

#[test]
fn a_choice_outlasts_what_was_decided_before_it() {
    for on in [false, true] {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (_, run, mut owned, history, work) = world.accept(&mut store, None, "question", !on).unwrap();
        world.look().execute("UPDATE run SET deadline = NULL, max_time = NULL", []).unwrap();
        owned.deadline = None;
        let held = store.hold("somewhere").unwrap();
        let recorder = Recorder::new(Arc::new(Mutex::new(store)), owned, &held, Arc::new(Instant::now), Arc::default());
        let control = recorder.control(!on, &LIMITS, Vec::new());
        // A step has looked at what is allowed, and somebody else is faster with the store.
        let before = control.grant();
        recorder.set_persist(&control, on, &LIMITS);
        recorder.flush().unwrap();
        let (items, mood, frame, grant) = (&[], history.mood, &history.frame, &before);
        let entry = Entry { items, mood, frame, work: &work, grant, settled: None, sends: None, ends: None };
        recorder.keep(&entry).unwrap();
        let run = store_run(&world, &run);
        assert_eq!((run.persist, run.deadline.is_some()), (on, on));
    }
}

/// Somebody says no to every search while a request is out.
#[test]
fn a_no_outlasts_what_was_known_before_it() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, _, owned, history, work) = world.accept(&mut store, None, "question", false).unwrap();
    store.set_sealed(&saved, false).unwrap();
    for is_sealed in [false, true] {
        if is_sealed {
            store.seal(&owned).unwrap();
        }
        let change = store::Change {
            items: &[],
            mood: engine::Mood { sealed: false, ..history.mood },
            frame: &history.frame,
            work: &work,
            deadline: owned.deadline,
            now: owned.since,
            active: 0,
            settled: None,
            sends: None,
            ends: None,
            told: &[],
        };
        store.keep(&owned, &change, &[]).unwrap();
        assert_eq!(store.is_sealed(&saved).unwrap(), is_sealed);
    }
}

#[test]
fn an_end_never_moves_away() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (_, run, owned, history, work) = world.accept(&mut store, None, "question", true).unwrap();
    for (offered, kept) in [(5_000, 0), (-5_000, -5_000), (0, -5_000)] {
        let change = store::Change {
            items: &[],
            mood: history.mood,
            frame: &history.frame,
            work: &work,
            deadline: owned.deadline.map(|deadline| deadline + offered),
            now: owned.since,
            active: 0,
            settled: None,
            sends: None,
            ends: None,
            told: &[],
        };
        store.keep(&owned, &change, &[]).unwrap();
        assert_eq!(store_run(&world, &run).deadline, owned.deadline.map(|deadline| deadline + kept));
    }
}

#[test]
fn what_is_deleted_leaves_no_place_for_others() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (gone, first, ..) = world.accept(&mut store, None, "a private question", false).unwrap();
    recover(&mut store, &gone).unwrap();
    let held = store.hold(&gone.id).unwrap();
    store.delete(&gone, true).unwrap();
    drop(held);
    let left: Vec<_> =
        fs::read_dir(world.home().join("cli/open")).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert!(left.iter().all(|path| !path.to_string_lossy().contains(&gone.id)), "{left:?}");
    // Somebody who has looked before must not end up with what has come since.
    let (next, second, ..) = world.accept(&mut store, None, "another private question", false).unwrap();
    assert_eq!(store.page(&gone, None, 10, 1_000).unwrap(), []);
    assert_eq!(store.events(&first, 0, 1_000).unwrap(), []);
    recover(&mut store, &gone).unwrap();
    store.delete(&gone, true).unwrap();
    assert_eq!(store.run(&second.id).unwrap().status, Status::Active);
    assert_eq!(store.find(&next.id).unwrap().title, "another private question");
}

#[test]
fn what_nobody_knows_outlives_its_conversation() {
    let lost = || Err(Failure::new(Reason::Interrupted, "connection_lost"));
    let silent = || Ok(Sample { usage: None, ..say("A private answer.").unwrap() });
    // One request without a known end, and one that was answered without saying what it has cost.
    let (world, ..) = priced(10_000, Some(PLAIN), vec![lost()]);
    let reserved = dispatched(&world)[0].0;
    for reply in [lost(), silent()] {
        let (world, ..) = priced(reserved, Some(PLAIN), vec![reply]);
        let mut store = world.open();
        let saved = store.list(None, None, 1).unwrap().remove(0);
        let count = |table: &str| -> i64 {
            world.look().query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0)).unwrap()
        };
        let submission: String = world.look().query_row("SELECT submission FROM run", [], |row| row.get(0)).unwrap();
        // A question that cannot go on for lack of money is over once somebody says so.
        recover(&mut store, &saved).unwrap();
        for run in store.unfinished(&saved).unwrap() {
            store.end(&run, &saved, None).unwrap();
        }
        assert_eq!(store.delete(&saved, false), Err("request_unresolved"));
        assert_eq!((count("run"), count("remnant")), (1, 0));
        assert_eq!(store.delete(&saved, true), Ok(1));
        assert_eq!(["conversation", "run", "item", "event", "dispatch"].map(count), [0; 5]);
        assert_eq!((store.remnants(), store.find(&saved.id).err()), (Ok(1), Some("unknown_conversation")));
        let left = "SELECT payer || reserved FROM remnant WHERE submission = ?1";
        let left: String = world.look().query_row(left, [&submission], |row| row.get(0)).unwrap();
        assert_eq!(left, format!("{ADA}{reserved}"));

        // Whoever asks the same again gets no second request out of it.
        let question =
            Question { submission: &submission, request: "{}", prompt: "question", persist: false, limits: LIMITS };
        let mut history = Conversation::default();
        let work = Work::begin(&mut history, "question".into(), None, false);
        let (id, _held) = store.fresh().unwrap();
        let again = store.accept(Place::New(&party(ADA), &id), None, &question, &history, &work);
        assert_eq!((again.err(), count("conversation")), (Some("request_unresolved"), 0));
    }
    // Everything else disappears as a whole.
    let mut world = World::new(vec![say("Hello.")]);
    let (saved, ..) = world.ask(None, "question", false);
    let mut store = world.open();
    assert_eq!((store.delete(&saved, false), store.remnants()), (Ok(0), Ok(0)));
}

#[test]
fn time_only_passes() {
    let mut world = World::new(vec![say("Late.")]);
    let mut store = world.open();
    let (saved, run, owned, ..) = world.accept(&mut store, None, "question", true).unwrap();
    assert_eq!(owned.deadline, Some(owned.since + 900_000));
    // Ten minutes later, somebody goes on with it.
    world.time.fetch_add(600_000, Ordering::SeqCst);
    recover(&mut store, &saved).unwrap();
    let again = store.extend(&store_run(&world, &run), &saved, None, None, None, &More::default()).unwrap().owned;
    assert_eq!((again.deadline.unwrap() - again.since, again.deadline), (300_000, owned.deadline));
    // The clock is set back by an hour. That gives nobody more time.
    world.time.fetch_sub(3_600_000, Ordering::SeqCst);
    recover(&mut store, &saved).unwrap();
    let again = store.extend(&store_run(&world, &run), &saved, None, None, None, &More::default()).unwrap().owned;
    assert_eq!((again.deadline.unwrap() - again.since, again.deadline), (300_000, owned.deadline));
    // Then the time is over, and nothing is sent any more.
    world.time.store(owned.deadline.unwrap(), Ordering::SeqCst);
    recover(&mut store, &saved).unwrap();
    let last = store.extend(&store_run(&world, &run), &saved, None, None, None, &More::default()).unwrap();
    let outcome = world.work(store, last.owned, last.conversation, last.work, true, Vec::new(), i64::MAX);
    assert_eq!((outcome.reason, world.script.seen.len()), (Reason::Limit(Bound::Time), 0));
    let deadline = world.look().query_row("SELECT deadline FROM run", [], |row| row.get(0)).unwrap();
    assert_eq!(owned.deadline, deadline);
}

#[test]
fn usage_counts_once_and_missing_is_not_none() {
    let unknown = Failure::new(Reason::Interrupted, "connection_lost");
    let rejected = Failure { fate: Fate::Rejected, ..Failure::new(Reason::Paused, "rate_limit_exceeded") };
    let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Failed, "unreachable") };
    let silent = Sample { usage: None, ..say("Hello.").unwrap() };
    let mut world = World::new(vec![say("One."), Ok(silent), Err(unknown), Err(rejected), Err(unsent)]);
    let (saved, first, _) = world.ask(None, "1", false);
    let known = Spent { runs: 1, requests: 1, attempts: 1, input: 10, cached: 5, output: 3, ..Spent::default() };
    let one = world.spent(&saved, Some(&first));
    assert_eq!(one, Spent { unknown_written: 1, unknown_reasoning: 1, unpriced: 1, active: one.active, ..known });
    let mut runs = vec![first];
    for prompt in ["2", "3", "4", "5"] {
        runs.push(world.ask(Some(&saved), prompt, false).1);
    }
    let all = world.spent(&saved, None);
    assert_eq!((all.runs, all.requests, all.input, all.output), (5, 4, 10, 3));
    // One response said nothing, and nobody knows about another one. A refusal costs nothing.
    assert_eq!((all.unresolved, all.unknown), (1, 2));
    let status: Vec<_> = runs.iter().map(|run| (run.status, run.code.as_deref().unwrap_or("-"))).collect();
    let expected = [
        (Status::Finished, "-"),
        (Status::Finished, "-"),
        (Status::Finished, "connection_lost"),
        // Somebody has to see to these, but nothing was lost.
        (Status::Paused, "rate_limit_exceeded"),
        (Status::Paused, "unreachable"),
    ];
    assert_eq!(status, expected);
}

/// Prices that exist only here: 1 for a token that is read, whatever a cache does with it, and 10 for one that is written.
const PLAIN: Tariff =
    Tariff { usual: Rates { input: 1, cached: 1, written: 1, output: 10 }, long: None, regional: 100, search: SEARCH };
/// Few enough tokens for one response that every limit here allows all of them.
const SMALL: Room = Room { context: 1_000_000, output: 64, base: 100, tools: true };

/// Asks a question with a limit to what the answer may cost.
fn priced(cap: i64, tariff: Option<Tariff>, replies: Vec<Result<Sample, Failure>>) -> (World, Outcome, Spent) {
    let mut world = World::new(replies);
    (world.script.tariff, world.script.room) = (tariff, SMALL);
    let mut store = world.open();
    let (saved, _, owned, mut history, work) = world.accept(&mut store, None, "question", true).unwrap();
    world.look().execute("UPDATE run SET cap = ?1", [cap]).unwrap();
    let (held, bell) = (store.hold(&saved.id).unwrap(), Arc::<Bell>::default());
    let recorder = Recorder::new(Arc::new(Mutex::new(store)), owned, &held, Arc::new(Instant::now), bell);
    let control = recorder.control(true, &Limits { cost: Some(cap), ..LIMITS }, Vec::new());
    let (provider, checker) = (&mut world.script, Some(&world.checker as &dyn Tools));
    let job = Job { provider, checker, control: &control, journal: Some(&recorder) };
    let outcome = engine::go_on(&mut history, work, job, &mut |event| recorder.show(&event, control.cancel()));
    let spent = world.spent(&saved, None);
    (world, outcome, spent)
}

/// What was reserved for each request, and what it has cost.
fn dispatched(world: &World) -> Vec<(i64, Option<i64>)> {
    let look = world.look();
    let mut list = look.prepare("SELECT reserved, cost FROM dispatch ORDER BY run, number").unwrap();
    let rows = list.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    rows.map(Result::unwrap).collect()
}

#[test]
fn a_request_leaves_only_if_the_worst_case_fits() {
    const PLENTY: i64 = 1_000_000;
    let (world, outcome, spent) = priced(PLENTY, Some(PLAIN), ring());
    assert_eq!((outcome.reason, world.script.seen.len()), (Reason::Supported, 4));
    // Each check costs 70 and each answer 40.
    let all = dispatched(&world);
    assert_eq!(all.iter().map(|(_, cost)| cost.unwrap()).collect::<Vec<_>>(), [70, 40, 70, 40]);
    assert_eq!((spent.cost, spent.reserved, spent.overrun), (220, 0, 0));
    assert!(all.iter().all(|(reserved, _)| *reserved > 640), "{all:?}");
    assert_eq!(world.script.outputs, [Some(64); 4]);

    // Exactly enough for one of them is enough, and one less is not.
    for (index, before) in [(0, 0), (1, 70), (2, 110), (3, 180)] {
        let least = before + all[index].0;
        let most = all[..index].iter().scan(0, |sum, (reserved, cost)| {
            let needed = *sum + reserved;
            *sum += cost.unwrap();
            Some(needed)
        });
        // An earlier one can need more than this one.
        if most.max().is_some_and(|most| most >= least) {
            continue;
        }
        let (world, ..) = priced(least, Some(PLAIN), ring());
        assert!(world.script.seen.len() > index, "{index}");
        let (world, outcome, spent) = priced(least - 1, Some(PLAIN), ring());
        assert_eq!((outcome.reason, world.script.seen.len()), (Reason::Limit(Bound::Cost), index));
        assert_eq!((outcome.code.as_deref(), spent.cost, spent.reserved), (Some("cost"), before, 0));
    }
}

/// A request that is there to get a model back to work has no more money than any other.
#[test]
fn a_request_without_tools_has_to_fit_as_well() {
    let replies = || {
        let note = |id: &str| {
            let calls = vec![call(id, NOTE.name, r#"{"text":"Try induction."}"#)];
            Ok(Sample { calls, usage: usage(20, 64), ..ask_for(id, "").unwrap() })
        };
        vec![note("n1"), note("n2"), note("n3"), say("It holds for local rings."), settle("Yes.")]
    };
    let (world, outcome, _) = priced(1_000_000, Some(PLAIN), replies());
    assert_eq!((outcome.reason, outcome.idle.withheld, world.script.seen.len()), (Reason::Answered, 1, 5));
    let all = dispatched(&world);
    // Each note costs 660. Enough for three of them is not enough for what follows.
    let least = 3 * 660 + all[3].0;
    assert!(all[0].0 < least, "{all:?}");
    let (world, ..) = priced(least, Some(PLAIN), replies());
    assert!(world.script.seen.len() > 3);
    let (world, outcome, spent) = priced(least - 1, Some(PLAIN), replies());
    assert_eq!((outcome.reason, world.script.seen.len()), (Reason::Limit(Bound::Cost), 3));
    assert_eq!((spent.cost, spent.reserved, dispatched(&world).len()), (1_980, 0, 3));
}

#[test]
fn what_nobody_knows_stays_reserved() {
    // Without prices nobody can promise anything.
    let (world, outcome, _) = priced(1_000_000, None, ring());
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Paused, Some("cost_unknown")));
    assert_eq!((outcome.is_open, outcome.requests, world.script.seen.len()), (true, 0, 0));

    let lost = || Err(Failure::new(Reason::Interrupted, "connection_lost"));
    let (world, _, spent) = priced(1_000_000, Some(PLAIN), vec![lost()]);
    let [(reserved, None)] = dispatched(&world)[..] else { panic!("nobody knows what it has cost") };
    assert_eq!((spent.cost, spent.reserved, spent.unresolved), (0, reserved, 1));

    // A response that does not say what it has used is complete, and its price is not known all the same.
    let silent = || Ok(Sample { usage: None, ..ask_for("c1", "bad").unwrap() });
    let (world, _, spent) = priced(reserved + 1, Some(PLAIN), vec![silent()]);
    assert_eq!((spent.cost, spent.reserved, world.script.seen.len()), (0, reserved, 1));

    // Numbers that contradict each other say nothing, also not that what was reserved is enough.
    let odd = Usage { input: 10, cached: Some(11), written: None, output: 1, ..Usage::default() };
    let odd = Ok(Sample { usage: Some(odd), ..ask_for("c1", "bad").unwrap() });
    let (_, _, spent) = priced(reserved + 1, Some(PLAIN), vec![odd]);
    assert_eq!((spent.cost, spent.reserved, spent.unpriced), (0, 0, 1));

    // Whatever was turned away or never left costs nothing.
    for fate in [Fate::Rejected, Fate::Unsent] {
        let failure = Failure { fate, ..Failure::new(Reason::Paused, "rate_limit_exceeded") };
        let (_, _, spent) = priced(1_000_000, Some(PLAIN), vec![Err(failure)]);
        assert_eq!((spent.cost, spent.reserved), (0, 0));
    }
}

/// Before there was a limit nobody has reserved anything, so nobody can say how much of it is left.
#[test]
fn a_limit_that_comes_after_a_request_without_a_price_cannot_be_kept() {
    let silent = Ok(Sample { usage: None, ..ask_for("c1", "bad").unwrap() });
    let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") };
    let mut world = World::new(vec![silent, Err(unsent)]);
    (world.script.tariff, world.script.room) = (Some(PLAIN), SMALL);
    let mut store = world.open();
    let (saved, _, owned, history, work) = world.accept(&mut store, None, "question", true).unwrap();
    let first = world.work(store, owned, history, work, true, Vec::new(), i64::MAX);
    assert_eq!((first.reason, first.cost, first.is_open), (Reason::Paused, None, true));
    world.look().execute("UPDATE run SET cap = 1000000", []).unwrap();
    world.cap = Some(1_000_000);
    let mut store = world.open();
    let run = store.unfinished(&saved).unwrap().remove(0);
    let again = store.extend(&run, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
    // The store does not depend on anybody else having noticed.
    let sends = engine::Dispatch { number: 9, attempt: 1, amendments: 0, worst: Some(1), prices: None, web: Web::Off };
    let change = store::Change {
        items: &[],
        mood: again.conversation.mood,
        frame: &again.conversation.frame,
        work: &again.work,
        deadline: None,
        now: again.owned.since,
        active: 0,
        settled: None,
        sends: Some(sends),
        ends: None,
        told: &[],
    };
    assert_eq!(store.keep(&again.owned, &change, &[]), Err("cost_uncounted"));
    let outcome = world.work(store, again.owned, again.conversation, again.work, true, again.amendments, i64::MAX);
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Paused, Some("cost_uncounted")));
    assert_eq!(world.script.seen.len(), 2);
    let spent = world.spent(&saved, None);
    assert_eq!((spent.cost, spent.reserved, spent.unpriced), (0, 0, 1));
}

/// What was reserved is only enough for the way in which it was asked for.
#[test]
fn nothing_follows_a_request_that_was_served_at_another_price() {
    let other = Usage { served: engine::Served::Otherwise, ..usage(20, 5).unwrap() };
    let other = Ok(Sample { usage: Some(other), ..ask_for("c1", "bad").unwrap() });
    let (_, outcome, spent) = priced(1_000_000, Some(PLAIN), vec![other]);
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Paused, Some("cost_uncounted")));
    // It can also have cost more than what was reserved, so that says nothing any more.
    assert_eq!((outcome.cost, spent.cost, spent.reserved, spent.unpriced), (None, 0, 0, 1));
}

/// Whoever has stopped a run was told so. From then on it cannot wait for anybody, whoever was faster.
#[test]
fn a_run_that_is_stopped_is_never_kept_as_paused() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, owned, history, work) = world.accept(&mut store, None, "question", false).unwrap();
    let news = News { is_stopping: true, ..News::default() };
    store.publish(&owned, &news).unwrap();
    assert_eq!(store.pause(&owned, "storage_full"), Err("stopping"));
    let end = |status, reason| store::End { status, reason, code: None, detail: None, evidence: None };
    let mut keep = |ends| {
        let change = store::Change {
            items: &[],
            mood: history.mood,
            frame: &history.frame,
            work: &work,
            deadline: None,
            now: owned.since,
            active: 0,
            settled: None,
            sends: None,
            ends: Some(ends),
            told: &[],
        };
        store.keep(&owned, &change, &[]).map(drop)
    };
    assert_eq!(keep(end(Status::Paused, "paused")), Err("stopping"));
    assert_eq!(keep(end(Status::Finished, "stopped")), Ok(()));
    assert_eq!((store_run(&world, &run).status, recover(&mut world.open(), &saved)), (Status::Finished, Ok(())));
}

#[test]
fn nothing_follows_a_request_that_was_dearer_than_it_could_be() {
    let dear = Sample { usage: usage(500_000, 20), ..ask_for("c1", "bad").unwrap() };
    let (world, outcome, spent) = priced(1_000_000, Some(PLAIN), vec![Ok(dear)]);
    assert_eq!((outcome.reason, world.script.seen.len()), (Reason::Limit(Bound::Cost), 1));
    assert_eq!((spent.cost, spent.overrun), (500_200, 0));
    let dear = Sample { usage: usage(1_000_050, 20), ..ask_for("c1", "bad").unwrap() };
    let (_, _, spent) = priced(1_000_000, Some(PLAIN), vec![Ok(dear)]);
    assert_eq!((spent.cost, spent.overrun), (1_000_250, 250));
}

/// The same end can reach the store twice, for example from a process that was thought to be gone.
#[test]
fn a_request_is_settled_once() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, _, owned, history, work) = world.accept(&mut store, None, "question", true).unwrap();
    world.look().execute("UPDATE run SET cap = 1000", []).unwrap();
    let sends = |number, worst| engine::Dispatch {
        number,
        attempt: 1,
        amendments: 0,
        worst: Some(worst),
        prices: None,
        web: Web::Off,
    };
    let settled =
        |cost| engine::Settled { number: 1, usage: usage(10, 2), cost: Some(cost), ..engine::Settled::default() };
    let mut keep = |settled: Option<&engine::Settled>, sends| {
        let change = store::Change {
            items: &[],
            mood: history.mood,
            frame: &history.frame,
            work: &work,
            deadline: owned.deadline,
            now: owned.since,
            active: 0,
            settled,
            sends,
            ends: None,
            told: &[],
        };
        store.keep(&owned, &change, &[])
    };
    keep(None, Some(sends(1, 600))).unwrap();
    // The one before it is on its way, so both together count.
    assert_eq!(keep(None, Some(sends(2, 401))), Err("cost_limit"));
    keep(Some(&settled(30)), None).unwrap();
    keep(Some(&settled(500)), None).unwrap();
    let spent = world.spent(&saved, None);
    assert_eq!((spent.requests, spent.cost, spent.reserved, spent.input), (1, 30, 0, 10));
    assert_eq!(keep(None, Some(sends(2, 971))), Err("cost_limit"));
    keep(None, Some(sends(2, 970))).unwrap();
    // The process dies with that on its way. What it may have cost stays reserved, whoever looks and whenever.
    drop(store);
    for _ in 0..2 {
        let mut store = world.open();
        recover(&mut store, &saved).unwrap();
        assert_eq!(store.latest(&saved).unwrap().unwrap().code.as_deref(), Some("request_unresolved"));
        let spent = world.spent(&saved, None);
        assert_eq!((spent.cost, spent.reserved, spent.unresolved), (30, 970, 1));
    }
}

#[test]
fn a_question_that_goes_on_pays_the_prices_of_that_day_from_the_same_money() {
    let dearer = |factor: i64| {
        let Rates { input, cached, written, output } = PLAIN.usual;
        let [input, cached, written, output] = [input, cached, written, output].map(|price| price * factor);
        Some(Tariff { usual: Rates { input, cached, written, output }, long: None, regional: 100, search: SEARCH })
    };
    for (factor, cap, is_enough) in [(1, 6_000, true), (10, 6_000, false), (10, 60_000, true)] {
        let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") };
        let mut world = World::new(vec![ask_for("c1", "good"), Err(unsent), settle("Done, see ev-good.")]);
        (world.script.tariff, world.script.room) = (dearer(1), SMALL);
        let mut store = world.open();
        let (saved, _, owned, history, work) = world.accept(&mut store, None, "question", true).unwrap();
        world.look().execute("UPDATE run SET cap = ?1", [cap]).unwrap();
        world.cap = Some(cap);
        let first = world.work(store, owned, history, work, true, Vec::new(), i64::MAX);
        assert_eq!((first.reason, first.is_open), (Reason::Paused, true));
        world.script.tariff = dearer(factor);
        let mut store = world.open();
        let run = store.unfinished(&saved).unwrap().remove(0);
        assert_eq!(run.limits.cost, Some(cap));
        let again = store.extend(&run, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
        let outcome = world.work(store, again.owned, again.conversation, again.work, true, again.amendments, i64::MAX);
        let spent = world.spent(&saved, None);
        assert!(spent.cost + spent.reserved <= cap);
        if is_enough {
            assert_eq!((outcome.reason, spent.cost), (Reason::Supported, 70 + 40 * factor));
        } else {
            assert_eq!((outcome.reason, spent.cost), (Reason::Limit(Bound::Cost), 70));
        }
    }
}

#[test]
fn a_question_gets_the_limits_of_persist_once() {
    let limits =
        |requests, cost| Limits { requests: Some(requests), time: Some(Duration::from_secs(1_800)), cost: Some(cost) };
    // Nobody works on it.
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, ..) = world.accept(&mut store, None, "question", false).unwrap();
    let plain = Limits { requests: Some(24), time: None, cost: None };
    let queued = Question { submission: "later", request: "{}", prompt: "later", persist: false, limits: plain };
    store.queue(&saved, &queued, Status::Held).unwrap();
    let look = |store: &Store| store.unfinished(&saved).unwrap().pop().unwrap();
    assert_eq!(look(&store).limits, plain);
    store.set_persist(&look(&store), false, &limits(9, 9), None).unwrap();
    assert_eq!(look(&store).limits, plain);
    store.set_persist(&look(&store), true, &limits(40, 500), None).unwrap();
    assert_eq!((look(&store).persist, look(&store).limits), (true, limits(40, 500)));
    // Neither off and on again nor anybody else moves them.
    store.set_persist(&look(&store), false, &limits(90, 900), None).unwrap();
    store.set_persist(&look(&store), true, &limits(90, 900), None).unwrap();
    assert_eq!((look(&store).persist, look(&store).limits), (true, limits(40, 500)));

    // Less money than before is not too late.
    store.set_persist(&look(&store), true, &limits(90, 300), None).unwrap();
    assert_eq!(look(&store).limits, limits(40, 300));
    let control = Control::new(true, limits(40, 500));
    for (cost, counts) in [(900, 500), (300, 300), (400, 300)] {
        control.set_persist(true, &limits(90, cost));
        assert_eq!((control.grant().requests, control.grant().cost), (Some(40), Some(counts)));
    }

    // A number that somebody has chosen for this question stays.
    let few = Limits { requests: Some(3), ..plain };
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (other, ..) = world.accept(&mut store, None, "question", false).unwrap();
    store.queue(&other, &Question { limits: few, ..queued }, Status::Held).unwrap();
    let last = store.unfinished(&other).unwrap().pop().unwrap();
    store.set_persist(&last, true, &limits(40, 500), None).unwrap();
    assert_eq!(store.unfinished(&other).unwrap().pop().unwrap().limits, limits(3, 500));
    let control = Control::new(false, few);
    control.set_persist(true, &limits(40, 500));
    assert_eq!((control.grant().requests, control.grant().cost), (Some(3), Some(500)));

    // Somebody works on it, and changes their mind twice before anything of that is kept.
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, mut owned, ..) = world.accept(&mut store, None, "question", false).unwrap();
    world.look().execute("UPDATE run SET deadline = NULL, max_time = NULL", []).unwrap();
    owned.deadline = None;
    let held = store.hold(&saved.id).unwrap();
    let recorder = Recorder::new(Arc::new(Mutex::new(store)), owned, &held, Arc::new(Instant::now), Arc::default());
    let control = recorder.control(false, &plain, Vec::new());
    for on in [true, false] {
        recorder.set_persist(&control, on, &limits(40, 500));
    }
    recorder.flush().unwrap();
    let kept = store_run(&world, &run);
    assert_eq!((kept.persist, kept.limits.cost, kept.limits.requests), (false, Some(500), Some(40)));
    let grant = control.grant();
    assert_eq!((grant.persist, grant.cost, grant.requests), (false, Some(500), Some(40)));
    assert!(kept.deadline.is_some() && grant.deadline.is_some() && world.open().unfinished(&saved).is_ok());
}

/// The questions of a conversation with what has become of them.
fn questions(world: &World) -> Vec<(String, String)> {
    let db = world.look();
    let mut rows =
        db.prepare("SELECT submission, status || coalesce(' ' || reason, '') FROM run ORDER BY key").unwrap();
    rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().map(Result::unwrap).collect()
}

#[test]
fn what_is_taken_back_from_the_queue_never_begins() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, owned, ..) = world.accept(&mut store, None, "question", false).unwrap();
    let running = questions(&world)[0].0.clone();
    let [first, second, third] =
        ["first", "second", "third"].map(|name| Message { submission: name.into(), text: name.into() });
    let queued = [&first, &second].map(|message| message.question(false, Limits::standard(false)));
    store.publish(&owned, &News { questions: &queued, ..News::default() }).unwrap();
    // One that is new, one that has already begun, one that nobody knows, and one that comes and goes at once.
    let dropped = ["first".to_owned(), running.clone(), "unknown".into(), "third".into()];
    let new = [third.question(false, Limits::standard(false))];
    for questions in [&new[..], &[]] {
        store.publish(&owned, &News { questions, dropped: &dropped, ..News::default() }).unwrap();
        assert_eq!(self::questions(&world), [(running.clone(), "active".into()), ("second".into(), "queued".into()),]);
    }
    // Nobody has been asked these, so they are no part of what this conversation has used.
    assert_eq!(store.latest(&saved).unwrap().unwrap().id, run.id);
    assert_eq!(store.spent(&saved, None).unwrap().runs, 1);
    // Whoever has lost the conversation takes nothing back.
    recover(&mut store, &saved).unwrap();
    let later = ["second".to_owned()];
    assert!(store.publish(&owned, &News { dropped: &later, ..News::default() }).is_err());
    assert_eq!(questions(&world).len(), 2);
    assert_eq!(store_run(&world, &run).id, run.id);
    // Whoever has it can still do so, even once nobody works on it any more.
    store.withdraw(&saved, &["second".to_owned(), running.clone()]).unwrap();
    assert_eq!(questions(&world).iter().map(|(name, _)| name).collect::<Vec<_>>(), [&running]);
}

#[test]
fn a_question_that_moves_is_only_in_one_place() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, _, owned, ..) = world.accept(&mut store, None, "question", false).unwrap();
    let held = store.hold(&saved.id).unwrap();
    let recorder = Recorder::new(Arc::new(Mutex::new(store)), owned, &held, Arc::new(Instant::now), Arc::default());
    let control = recorder.control(false, &LIMITS, Vec::new());
    let [first, second] = ["first", "second"].map(|name| Message { submission: name.into(), text: name.into() });
    recorder.queue(first.clone());
    recorder.queue(second.clone());
    recorder.flush().unwrap();
    assert!(recorder.promote(&control, &first));
    recorder.flush().unwrap();
    let added = || {
        let count = "SELECT count(*) FROM amendment";
        world.look().query_row(count, [], |row| row.get::<_, i64>(0)).unwrap()
    };
    assert_eq!((questions(&world).len(), questions(&world)[1].0.as_str(), added()), (2, "second", 1));
    // It is too late for this one, so it stays where it was.
    control.stop();
    assert!(!recorder.promote(&control, &second));
    recorder.flush().unwrap();
    assert_eq!((questions(&world)[1].1.as_str(), added()), ("queued", 1));
}

/// Both providers report the parts of their input as parts of one sum, so one kind of price fits both.
#[test]
fn a_cache_has_prices_of_its_own() {
    // Read from a cache for 1, written to one for 12, everything else for 10, and output for 50.
    let tariff = Tariff {
        usual: Rates { input: 10, cached: 1, written: 12, output: 50 },
        long: None,
        regional: 100,
        search: SEARCH,
    };
    let used = |cached, written, reasoning| {
        let usage = Some(Usage { input: 3_152, cached, written, output: 11, reasoning, ..Usage::default() });
        vec![Ok(Sample { usage, ..say("Hello.").unwrap() })]
    };
    let cost = |cached, written, reasoning| {
        // Enough for one request, which can cost no more than this.
        let (world, _, spent) = priced(60_000, Some(tariff), used(cached, written, reasoning));
        assert_eq!((world.script.seen.len(), spent.requests, spent.reserved), (1, 1, 0));
        spent.cost
    };
    for reasoning in [Some(4), None] {
        assert_eq!(cost(Some(1_024), Some(2_048), reasoning), 800 + 1_024 + 24_576 + 550);
    }
    // A part that nobody knows counts as the dearest that it can be.
    assert_eq!(cost(None, Some(2_048), None), 11_040 + 24_576 + 550);
    assert_eq!(cost(Some(1_024), None, None), 1_024 + 25_536 + 550);
}

#[test]
fn only_one_of_two_gets_the_last_of_the_money() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (_, _, owned, history, work) = world.accept(&mut store, None, "question", false).unwrap();
    world.look().execute("UPDATE run SET cap = 150", []).unwrap();
    let sends = engine::Dispatch { number: 0, attempt: 1, amendments: 0, worst: None, prices: None, web: Web::Off };
    let results: Vec<Result<i64, Refusal>> = std::thread::scope(|scope| {
        let threads: Vec<_> = [1, 2]
            .map(|number| {
                let (mut store, work, history) = (world.open(), &work, &history);
                scope.spawn(move || {
                    let change = store::Change {
                        items: &[],
                        mood: history.mood,
                        frame: &history.frame,
                        work,
                        deadline: None,
                        now: 0,
                        active: 0,
                        settled: None,
                        sends: Some(engine::Dispatch { number, worst: Some(100), ..sends }),
                        ends: None,
                        told: &[],
                    };
                    store.keep(&owned, &change, &[])
                })
            })
            .into_iter()
            .collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1, "{results:?}");
    assert!(results.contains(&Err("cost_limit")), "{results:?}");
}

#[test]
fn a_file_that_cannot_be_read_stays_as_it_is() {
    let mut world = World::new(vec![say("Hello."), say("Hello.")]);
    world.ask(None, "hello", false);
    let settled = |world: &World| {
        world.look().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        fs::read(world.file()).unwrap()
    };
    let version: i64 = world.look().query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
    // A later version has been here.
    world.look().execute_batch("PRAGMA user_version = 99").unwrap();
    let newer = settled(&world);
    assert_eq!(world.try_open().err(), Some("history_newer"));
    assert_eq!(settled(&world), newer);
    world.look().execute_batch(&format!("PRAGMA user_version = {version}")).unwrap();
    assert!(world.try_open().is_ok());

    // Somebody else is in the middle of something.
    let other = world.look();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut store = world.open();
    let start = Instant::now();
    assert_eq!(world.accept(&mut store, None, "hello", false).err(), Some("history_busy"));
    assert!(start.elapsed() < Duration::from_secs(20));
    other.execute_batch("ROLLBACK").unwrap();
    assert!(world.accept(&mut store, None, "hello", false).is_ok());
    drop((other, store));

    for content in [&b"This is no database, but it is somebody's.".repeat(40)[..], &newer[..600]] {
        let _ = fs::remove_file(world.file().with_extension("db-wal"));
        fs::write(world.file(), content).unwrap();
        let refused = world.try_open().and_then(|store| store.list(None, None, 10).map(drop)).err();
        assert_eq!(refused, Some("history_damaged"));
        assert_eq!(fs::read(world.file()).unwrap(), content);
    }
}

/// It can be open in a window that has been there since before the update.
#[test]
fn what_an_earlier_version_writes_stays_out_of_every_search() {
    let mut world = World::new(vec![say("Hello.")]);
    let (saved, ..) = world.ask(None, "question", false);
    let old = world.look();
    let is_sealed = || world.open().is_sealed(&saved).unwrap();
    let ask = |more: &str, value: &str| {
        old.execute_batch(&format!(
            "UPDATE conversation SET sealed = 0;
            INSERT INTO dispatch (run, number, attempt, items, state, sent{more})
                SELECT run, max(number) + 1, 1, 1, 'answered', 1{value} FROM dispatch;"
        ))
        .unwrap();
    };
    ask(", web", ", 'live'");
    assert!(!is_sealed());
    ask("", "");
    assert!(is_sealed());
}

#[test]
fn nobody_knows_what_a_request_without_an_end_has_looked_up() {
    let mut world = World::new(vec![say("Hello.")]);
    let (saved, ..) = world.ask(None, "question", false);
    for (state, web, looked, expected) in [
        ("sent", "live", "NULL", 1),
        ("unknown", "cached", "NULL", 1),
        ("unknown", "off", "NULL", 0),
        ("answered", "live", "NULL", 0),
        ("rejected", "live", "NULL", 0),
        // What it has reported by then does not have to be all.
        ("unknown", "live", r#"'{"searches":1}'"#, 1),
    ] {
        let sql = format!("UPDATE dispatch SET state = '{state}', web = '{web}', looked = {looked}");
        world.look().execute_batch(&sql).unwrap();
        assert_eq!(world.open().spent(&saved, None).unwrap().unknown_looks, expected, "{state} {web} {looked}");
    }
}

#[test]
fn an_earlier_version_of_the_file_is_brought_up_to_date() {
    let steps =
        [include_str!("../src/store/1.sql"), include_str!("../src/store/2.sql"), include_str!("../src/store/3.sql")];
    for version in 1..=steps.len() {
        let mut world = World::new(vec![say("Hello."), say("Hello again.")]);
        fs::create_dir_all(world.home().join("cli")).unwrap();
        let old = world.look();
        old.execute_batch(&steps[..version].concat()).unwrap();
        old.pragma_update(None, "user_version", version as i64).unwrap();
        old.execute_batch(
            "INSERT INTO scope VALUES ('cli'); PRAGMA application_id = 1279610177;
        INSERT INTO conversation (key, id, payer, provider, model, label, title, created, updated, items)
            VALUES (7, 'c1', 'payer-ada', 'openai', 'm-1', 'M 1', 'before', 1, 1, 1);
        INSERT INTO item VALUES (7, 1, 'user', NULL, 'before');",
        )
        .unwrap();
        drop(old);
        let saved = world.open().find("c1").unwrap();
        assert_eq!(saved.title, "before");
        world.ask(Some(&saved), "after", false);
        assert!(world.script.seen[0].iter().any(|item| item.contains("before")));
        let version: i64 = world.look().query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 8);
        // Nobody knows what is in there, so nothing that searches gets to see it.
        let sealed: bool = world.look().query_row("SELECT sealed FROM conversation", [], |row| row.get(0)).unwrap();
        assert!(sealed);
    }
    // Many processes can find the same old file.
    for _ in 0..25 {
        let world = World::new(Vec::new());
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    barrier.wait();
                    world.open()
                });
            }
        });
    }
}

/// Everything in a file that version 3 of the schema can hold.
fn everything(db: &Connection) -> Vec<String> {
    let queries = [
        "SELECT key || id || payer || provider || model || label || title || revision || items || unanswered FROM conversation",
        "SELECT conversation || kind || coalesce(call, '-') || body FROM item ORDER BY conversation, number",
        "SELECT id || submission || status || coalesce(code, '-') || generation || persist || work || seq FROM run",
        "SELECT run || number || attempt || items || state || coalesce(input, '-') || coalesce(output, '-') FROM dispatch",
        "SELECT run || seq || body FROM event ORDER BY run, seq",
    ];
    let read = |query: &str| {
        let mut list = db.prepare(query).unwrap();
        list.query_map([], |row| row.get(0)).unwrap().collect::<Result<Vec<String>, _>>().unwrap()
    };
    queries.into_iter().flat_map(read).collect()
}

/// Takes back what the steps from 4 on have added. What is left is exactly what version 3 had written.
fn go_back_to_version_3(db: &Connection) {
    db.execute_batch(
        "ALTER TABLE run DROP COLUMN unlimited; DROP TABLE picture; DROP TRIGGER helper_ends; DROP TABLE objection; DROP TABLE helper;
        ALTER TABLE conversation DROP COLUMN window; ALTER TABLE conversation DROP COLUMN tokens;
        ALTER TABLE conversation DROP COLUMN counted; ALTER TABLE conversation DROP COLUMN notes;
        ALTER TABLE conversation DROP COLUMN open; ALTER TABLE dispatch DROP COLUMN prices;
        ALTER TABLE conversation DROP COLUMN traits; DROP TABLE failure;
        ALTER TABLE dispatch DROP COLUMN effort; ALTER TABLE dispatch DROP COLUMN model;
        DROP TRIGGER unsearched; ALTER TABLE dispatch DROP COLUMN written; ALTER TABLE dispatch DROP COLUMN web;
        ALTER TABLE dispatch DROP COLUMN looked; ALTER TABLE conversation DROP COLUMN sealed;
        PRAGMA user_version = 3",
    )
    .unwrap();
}

#[test]
fn what_version_3_has_saved_goes_on_unchanged() {
    let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") };
    let lost = Failure::new(Reason::Interrupted, "connection_lost");
    let replies = vec![say("Hello."), Err(lost), ask_for("c1", "good"), Err(unsent), settle("Done, see ev-good.")];
    let mut world = World::new(replies);
    let (saved, first, _) = world.ask(None, "hello", false);
    world.ask(Some(&saved), "lost", false);
    let (_, open, _) = world.ask(Some(&saved), "check it", true);
    assert_eq!(open.status, Status::Paused);
    let spent = world.spent(&saved, None);
    let old = world.look();
    go_back_to_version_3(&old);
    let before = everything(&old);

    // Something goes wrong at the last moment. Then nothing has changed, and the next one can try again.
    old.execute_batch("ALTER TABLE dispatch ADD COLUMN written INTEGER").unwrap();
    assert!(world.try_open().is_err());
    let added = "SELECT count(*) FROM pragma_table_info('conversation') WHERE name = 'traits'";
    let version = "SELECT user_version FROM pragma_user_version";
    let number = |query: &str| old.query_row(query, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!((number(version), number(added)), (3, 0));
    old.execute_batch("ALTER TABLE dispatch DROP COLUMN written").unwrap();

    // One that was at work before goes on with the same statements as ever. What it was paid for must not get lost.
    let mut store = world.open();
    assert_eq!((number(version), number(added), everything(&old)), (8, 1, before));
    let key: i64 = old.query_row("SELECT key FROM conversation", [], |row| row.get(0)).unwrap();
    old.execute_batch("BEGIN").unwrap();
    old.execute("INSERT INTO item VALUES (?1, ?2, ?3, ?4, ?5)", params![key, 999, "result", "c9", "late"]).unwrap();
    old.execute("INSERT INTO event VALUES (?1, ?2, ?3)", params![1, 999, "{}"]).unwrap();
    old.execute_batch("ROLLBACK").unwrap();
    let found = store.find(&saved.id).unwrap();
    assert_eq!((&found.party.provider, &found.party.traits), (&"openai".to_owned(), &None));
    assert_eq!((&*found.party.payer, &found.project), (ADA, &None));
    assert_eq!(store.spent(&found, None).unwrap(), spent);
    assert_eq!((spent.requests, spent.unresolved), (3, 1));
    // The same submission still means the same run.
    assert_eq!(store.submitted(&first.submission).unwrap().map(|run| run.id), Some(first.id));
    // The check has run, and it does not run again.
    let run = store.run(&open.id).unwrap();
    let reopened =
        store.extend(&run, &found, Some(world.checker.tool()), Some("high"), None, &More::default()).unwrap();
    let outcome = world.work(store, reopened.owned, reopened.conversation, reopened.work, true, Vec::new(), i64::MAX);
    assert_eq!((outcome.requests, outcome.checks, world.checker.0.load(Ordering::SeqCst)), (3, 1, 1));
    // Whoever goes on can have chosen another effort, and then the requests from there on have had that one.
    let sql = "SELECT group_concat(coalesce(effort, '-')) FROM dispatch WHERE run = (SELECT max(run) FROM dispatch)";
    let efforts: String = old.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(efforts, "-,-,high");
    assert_eq!(world.open().find(&saved.id).unwrap().effort.as_deref(), Some("high"));
}

/// Nobody could help with anything there, and nobody does now.
#[test]
fn what_version_6_has_saved_goes_on_and_can_have_help() {
    let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") };
    let lost = Failure::new(Reason::Interrupted, "connection_lost");
    let replies = vec![say("Hello."), Err(lost), ask_for("c1", "good"), Err(unsent), settle("Done, see ev-good.")];
    let mut world = World::new(replies);
    let (saved, _, _) = world.ask(None, "hello", false);
    world.ask(Some(&saved), "lost", false);
    let (_, open, _) = world.ask(Some(&saved), "check it", true);
    let (all, own) = (world.spent(&saved, None), world.spent(&saved, Some(&open)));
    let old = world.look();
    old.execute_batch(
        "ALTER TABLE run DROP COLUMN unlimited; DROP TABLE picture; DROP TRIGGER helper_ends; DROP TABLE objection; DROP TABLE helper;
        UPDATE conversation SET sealed = 1; PRAGMA user_version = 6",
    )
    .unwrap();
    // That is what version 6 has made of a new file.
    let shape = |db: &Connection| {
        let mut list = db.prepare("SELECT name, sql FROM sqlite_master ORDER BY name").unwrap();
        let rows = list.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        rows.collect::<Result<Vec<(String, Option<String>)>, _>>().unwrap()
    };
    let new = Connection::open_in_memory().unwrap();
    for step in [
        include_str!("../src/store/1.sql"),
        include_str!("../src/store/2.sql"),
        include_str!("../src/store/3.sql"),
        include_str!("../src/store/4.sql"),
        include_str!("../src/store/5.sql"),
        include_str!("../src/store/6.sql"),
    ] {
        new.execute_batch(step).unwrap();
    }
    assert_eq!(shape(&old), shape(&new));
    let before = everything(&old);

    let mut store = world.open();
    let kept = store.kept().unwrap().to_owned();
    assert!(kept.ends_with("conversations.v6.db"), "{kept:?}");
    for (db, now) in [(&old, 8), (&Connection::open(kept).unwrap(), 6)] {
        assert_eq!((version(db), everything(db)), (now, before.clone()));
        let sound = "SELECT (SELECT integrity_check FROM pragma_integrity_check) = 'ok' AND NOT EXISTS \
            (SELECT 1 FROM pragma_foreign_key_check) AND (SELECT min(sealed) FROM conversation) = 1";
        assert!(db.query_row(sound, [], |row| row.get::<_, bool>(0)).unwrap());
    }
    assert_eq!((store.spent(&saved, None).unwrap(), store.spent(&saved, Some(&open)).unwrap()), (all, own));
    assert!(store.helped(&saved).unwrap().is_empty() && store.helpers(open.key).unwrap().is_empty());
    let run = store.run(&open.id).unwrap();
    let again = store.extend(&run, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
    let hire = store::helpers::Hire {
        role: store::helpers::Role::Explorer,
        task: "Look.",
        prompt: "Look.",
        grants: "{}",
        revision: 0,
        candidate: None,
        after: None,
    };
    let mut history = Conversation::default();
    let work = Work::begin(&mut history, "Look.".into(), None, false);
    let (helper, _) = store.employ(&again.owned, &hire, &history, &work).unwrap();
    assert!(store.is_sealed(&helper.conversation).unwrap(), "what was private is not any more");
    let outcome = world.work(store, again.owned, again.conversation, again.work, true, Vec::new(), i64::MAX);
    // The check has run, and it does not run again.
    assert_eq!((outcome.requests, outcome.checks), (3, 1));
    assert_eq!(world.open().helpers(open.key).unwrap()[0].run.reason.as_deref(), Some("stopped"));
}

/// Every question from there has a count, and keeps it. One without can only begin now.
#[test]
fn what_version_7_has_saved_goes_on_with_its_limits() {
    let unsent = Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") };
    let mut world = World::new(vec![say("Hello."), ask_for("c1", "good"), Err(unsent), settle("Done, see ev-good.")]);
    let (saved, ..) = world.ask(None, "hello", false);
    let (_, open, _) = world.ask(Some(&saved), "check it", true);
    let old = world.look();
    old.execute_batch("ALTER TABLE run DROP COLUMN unlimited; DROP TABLE picture; PRAGMA user_version = 7").unwrap();
    let before = everything(&old);

    let mut store = world.open();
    assert!(store.kept().unwrap().ends_with("conversations.v7.db"));
    assert_eq!((version(&old), everything(&old)), (8, before));
    let run = store.run(&open.id).unwrap();
    assert_eq!(run.limits, open.limits);
    // A process of that version can still have the file open. What it writes has a count.
    let sql = "INSERT INTO run (id, conversation, submission, request, status, persist, max_requests, created, prompt) \
        SELECT 'r-old', conversation, 's-old', '{}', 'held', 0, 24, 1, 'from before' FROM run LIMIT 1";
    old.execute(sql, []).unwrap();
    assert_eq!(store.run("r-old").unwrap().limits.requests, Some(24));
    // And one without a count still has one for such a process.
    let free = Limits { requests: None, time: None, cost: None };
    let queued = Question { submission: "later", request: "{}", prompt: "later", persist: false, limits: free };
    store.queue(&saved, &queued, Status::Held).unwrap();
    let sql = "SELECT max_requests, unlimited FROM run WHERE submission = 'later'";
    let kept =
        |db: &Connection| db.query_row(sql, [], |row| Ok((row.get::<_, u32>(0)?, row.get::<_, bool>(1)?))).unwrap();
    assert_eq!(kept(&old), (24, true));
    let later = store.unfinished(&saved).unwrap().pop().unwrap();
    assert_eq!(later.limits, free);
    // Persist brings a limit of time and leaves this alone.
    store.set_persist(&later, true, &LIMITS, None).unwrap();
    assert_eq!(store.unfinished(&saved).unwrap().pop().unwrap().limits, Limits { requests: None, ..LIMITS });
    assert_eq!(kept(&old), (24, true));
    let again = store.extend(&run, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
    assert_eq!(again.limits, open.limits);
    let outcome = world.work(store, again.owned, again.conversation, again.work, true, Vec::new(), i64::MAX);
    assert_eq!((outcome.requests, outcome.checks), (3, 1));
}

/// A home with a file as version 3 has left it, and what is in there. Another process still has it open, so a part of it is
/// only in the log next to it.
fn from_version_3() -> (World, Connection, Vec<String>) {
    let mut world =
        World::new(vec![say("∀x: $x \\le 7$ 🦉"), Err(Failure::new(Reason::Interrupted, "connection_lost"))]);
    let (saved, ..) = world.ask(None, "Gilt ∫₀¹ f = 0? 数学", false);
    world.ask(Some(&saved), "lost", false);
    let old = world.look();
    go_back_to_version_3(&old);
    old.execute_batch("PRAGMA wal_autocheckpoint = 0; UPDATE conversation SET title = 'only in the log'").unwrap();
    let before = everything(&old);
    (world, old, before)
}

fn copies(world: &World) -> Vec<String> {
    let files = fs::read_dir(world.home().join("cli")).unwrap().map(|file| file.unwrap().file_name());
    let mut names: Vec<_> = files.map(|name| name.into_string().unwrap()).collect();
    names.retain(|name| name.starts_with("conversations.") && !name.starts_with("conversations.db"));
    names.sort();
    names
}

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap()
}

#[test]
fn whoever_brings_a_file_up_to_date_keeps_it_as_it_was() {
    let (world, old, before) = from_version_3();
    let folder = world.home().join("cli");
    // Something with that name can be there already, whoever has put it there.
    fs::write(folder.join("conversations.v3.db"), "mine").unwrap();
    // This is what is left of somebody who died while they were copying.
    fs::write(folder.join("conversations.part"), "half").unwrap();
    let store = world.open();
    let kept = folder.join("conversations.v3-2.db");
    assert_eq!(store.kept(), Some(&*kept));
    assert_eq!(copies(&world), ["conversations.v3-2.db", "conversations.v3.db"]);
    assert_eq!(fs::read_to_string(folder.join("conversations.v3.db")).unwrap(), "mine");
    let copy = Connection::open(&kept).unwrap();
    assert_eq!((version(&copy), everything(&copy)), (3, before.clone()));
    assert_eq!((version(&old), everything(&old)), (8, before.clone()));
    let check: String = copy.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
    assert_eq!(check, "ok");
    drop((copy, store));
    // Once is enough.
    assert_eq!(world.open().kept(), None);
    assert_eq!(copies(&world).len(), 2);

    // Whoever goes back puts it where the other one was, and nothing is missing.
    let other = World::new(Vec::new());
    fs::create_dir_all(other.home().join("cli")).unwrap();
    fs::copy(&kept, other.home().join("cli/conversations.db")).unwrap();
    assert_eq!((version(&other.look()), everything(&other.look())), (3, before.clone()));
    assert!(other.open().kept().is_some());
    assert_eq!(everything(&other.look()), before);
}

#[test]
fn without_a_copy_nothing_is_brought_up_to_date() {
    // A folder is in the way, so there cannot be one.
    let (world, old, before) = from_version_3();
    let part = world.home().join("cli/conversations.part");
    fs::create_dir(&part).unwrap();
    fs::write(part.join("x"), "").unwrap();
    for _ in 0..2 {
        assert_eq!(world.try_open().err(), Some("history_unavailable"));
        assert_eq!(
            (version(&old), everything(&old), copies(&world)),
            (3, before.clone(), vec!["conversations.part".into()])
        );
    }
    fs::remove_dir_all(&part).unwrap();

    // If it fails after that, everything is as before, and there is no copy of what is still there.
    old.execute_batch("ALTER TABLE dispatch ADD COLUMN written INTEGER").unwrap();
    for _ in 0..2 {
        assert!(world.try_open().is_err());
        assert_eq!((version(&old), copies(&world)), (3, Vec::new()));
    }
    old.execute_batch("ALTER TABLE dispatch DROP COLUMN written").unwrap();

    // Whoever is about to write something finishes that first.
    old.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(world.try_open().err(), Some("history_busy"));
    old.execute_batch("ROLLBACK").unwrap();
    assert_eq!((version(&old), copies(&world)), (3, Vec::new()));
    world.open();
    assert_eq!((version(&old), everything(&old), copies(&world)), (8, before, vec!["conversations.v3.db".into()]));
}

#[test]
fn a_copy_gets_its_name_only_once_the_file_is_up_to_date() {
    // Somebody has died right after the file was up to date.
    let (world, old, before) = from_version_3();
    let folder = world.home().join("cli");
    let [part, ready, kept] = ["part", "ready", "v3.db"].map(|end| folder.join(format!("conversations.{end}")));
    world.open();
    fs::rename(&kept, &ready).unwrap();
    let store = world.open();
    assert_eq!((store.kept(), copies(&world)), (Some(&*kept), vec!["conversations.v3.db".into()]));
    assert_eq!(everything(&Connection::open(&kept).unwrap()), before);
    assert_eq!(world.open().kept(), None);
    // What nobody has finished is no copy, and it never keeps anybody from their conversations.
    fs::write(&part, "half").unwrap();
    assert_eq!((world.open().kept(), copies(&world).len(), version(&old), part.exists()), (None, 1, 8, false));
    fs::create_dir(&part).unwrap();
    assert_eq!(world.open().kept(), None);
    fs::remove_dir(&part).unwrap();

    // A whole one stays if it cannot be read right now, and gets its name the next time.
    fs::rename(&kept, &ready).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Others may delete it, but not read it.
        let busy = fs::File::options().read(true).share_mode(4).open(&ready).unwrap();
        let store = world.open();
        assert_eq!((store.kept(), store.copies(), ready.exists()), (None, vec![ready.clone()], true));
        drop(busy);
    }
    assert_eq!(world.open().kept(), Some(&*kept));

    // A later version has been here, and its copy waits. This is none of our business.
    fs::rename(&kept, &ready).unwrap();
    old.execute_batch("PRAGMA user_version = 9").unwrap();
    assert_eq!((world.try_open().err(), ready.exists(), kept.exists()), (Some("history_newer"), true, false));

    // Next to a file that is still as it was, a copy says nothing new.
    let (world, old, _) = from_version_3();
    let folder = world.home().join("cli");
    for name in ["conversations.part", "conversations.ready"] {
        old.execute("VACUUM INTO ?1", [folder.join(name).to_str().unwrap()]).unwrap();
    }
    old.execute_batch("UPDATE conversation SET title = 'since then'").unwrap();
    let before = everything(&old);
    let store = world.open();
    assert_eq!((copies(&world), store.copies().len()), (vec!["conversations.v3.db".into()], 1));
    assert_eq!(everything(&Connection::open(store.kept().unwrap()).unwrap()), before);

    // The file of another application is not touched, even if it is old.
    let (world, old, before) = from_version_3();
    old.execute_batch("UPDATE scope SET name = 'other'").unwrap();
    assert_eq!(world.try_open().err(), Some("history_damaged"));
    assert_eq!((version(&old), everything(&old), copies(&world)), (3, before, Vec::new()));
}

#[test]
fn whoever_waits_for_a_later_version_leaves_its_copy_alone() {
    let (world, old, _) = from_version_3();
    let folder = world.home().join("cli");
    let ready = folder.join("conversations.ready");
    world.open();
    fs::rename(folder.join("conversations.v3.db"), &ready).unwrap();
    // The later one has this while it works, and dies before its copy has a name.
    let busy = lemma::vault::lock(&folder.join("setup"), Duration::ZERO).unwrap();
    let found = std::thread::scope(|scope| {
        let waits = scope.spawn(|| world.try_open().map(|store| store.kept().map(PathBuf::from)));
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waits.is_finished());
        old.execute_batch("PRAGMA user_version = 9").unwrap();
        drop(busy);
        waits.join().unwrap()
    });
    assert_eq!((found.err(), copies(&world)), (Some("history_newer"), vec!["conversations.ready".into()]));
}

#[test]
fn many_that_find_the_same_old_file_keep_one_copy() {
    for _ in 0..8 {
        let (world, old, before) = from_version_3();
        let barrier = std::sync::Barrier::new(6);
        let kept = std::thread::scope(|scope| {
            let open = || {
                barrier.wait();
                world.open().kept().is_some()
            };
            let all: Vec<_> = (0..6).map(|_| scope.spawn(open)).collect();
            all.into_iter().map(|one| u32::from(one.join().unwrap())).sum::<u32>()
        });
        assert_eq!((kept, copies(&world).len()), (1, 1));
        assert_eq!((version(&old), everything(&old)), (8, before));
    }
    // A new file has nothing that anybody could want back.
    let world = World::new(Vec::new());
    assert_eq!((world.open().kept(), copies(&world)), (None, Vec::new()));
}

#[test]
fn what_was_not_carried_out_is_still_known_later() {
    let call = Call { id: "c1".into(), name: "nothing like that".into(), arguments: "{}".into() };
    let mut world =
        World::new(vec![Ok(Sample { calls: vec![call], ..Sample::default() }), ask_for("c2", "good"), say("Done.")]);
    let (saved, ..) = world.ask(None, "question", false);
    let history = world.open().history(&saved, Some(world.checker.tool())).unwrap();
    let results = history.items.iter().filter_map(|item| match item {
        engine::Item::Result { call, failed, .. } => Some((call.as_str(), *failed)),
        _ => None,
    });
    assert_eq!(results.collect::<Vec<_>>(), [("c1", true), ("c2", false)]);
}

/// SQLite does not promise that its amalgamation works without a part that it would usually have.
#[test]
fn sqlite_is_complete() {
    let db = Connection::open_in_memory().unwrap();
    let mut list = db.prepare("SELECT compile_options FROM pragma_compile_options").unwrap();
    let options: Vec<String> = list.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    assert!(options.iter().any(|option| option == "THREADSAFE=1"), "{options:?}");
    assert!(!options.iter().any(|option| option.starts_with("OMIT_")), "{options:?}");
}

#[test]
fn a_page_reads_no_more_than_it_shows() {
    let mut world = World::new(vec![say("Hello."), say("Hello again.")]);
    let (saved, run, _) = world.ask(None, "first", false);
    let (saved, _, _) = world.ask(Some(&saved), "second", false);
    let store = world.open();
    let kinds = |page: &[store::Shown]| -> Vec<String> {
        let kind = |shown: &store::Shown| serde_json::from_str::<Value>(&shown.body).unwrap()["event"].to_string();
        page.iter().map(kind).collect()
    };
    let last = store.page(&saved, None, 2, usize::MAX).unwrap();
    assert_eq!(kinds(&last), ["\"finished\"", "\"text\""]);
    let before = store.page(&saved, Some((&last[1].run, last[1].seq)), 2, usize::MAX).unwrap();
    assert_eq!(kinds(&before), ["\"accepted\"", "\"finished\""]);
    assert!(before[0].body.contains("second") && before[1].run == run.id);
    let rest = store.page(&saved, Some((&before[1].run, before[1].seq)), 50, usize::MAX).unwrap();
    assert!(rest.last().unwrap().body.contains("first"));
    assert_eq!(store.page(&saved, Some((&run.id, 1)), 50, usize::MAX).unwrap(), []);
    for cursor in [(run.id.as_str(), 0), (run.id.as_str(), run.seq + 1), ("r0", 1)] {
        assert_eq!(store.page(&saved, Some(cursor), 50, usize::MAX).err(), Some("invalid_cursor"));
    }
    // However little fits, there is some progress.
    assert_eq!(store.page(&saved, None, 50, 1).unwrap().len(), 1);
    assert_eq!(store.events(&run, 0, 1).unwrap().len(), 1);
}

#[test]
fn nothing_that_is_open_can_be_deleted() {
    let mut world = World::new(vec![say("Hello.")]);
    let (kept, ..) = world.ask(None, "stay", false);
    let mut store = world.open();
    let (saved, run, ..) = world.accept(&mut store, None, "go", false).unwrap();
    assert_eq!(store.delete(&saved, true), Err("run_open"));
    recover(&mut store, &saved).unwrap();
    assert_eq!(store.delete(&saved, false), Err("run_open"));
    store.end(&store_run(&world, &run), &saved, None).unwrap();
    assert_eq!(store_run(&world, &run).reason.as_deref(), Some("stopped"));
    store.delete(&saved, false).unwrap();
    assert_eq!(store.find(&saved.id).err(), Some("unknown_conversation"));
    assert_eq!(store.find(&kept.id).unwrap().title, "stay");
    let left: i64 = world
        .look()
        .query_row("SELECT (SELECT count(*) FROM run) + (SELECT count(*) FROM item) FROM scope", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 1 + 3);
}

/// What somebody has stopped is over for whoever comes next, whatever the store says about it.
#[test]
fn a_stop_that_the_store_never_saw_is_the_end() {
    let world = World::new(Vec::new());
    let note = |run: Option<&[u8]>, status: &str| {
        let mut store = world.open();
        let (saved, run_, ..) = world.accept(&mut store, None, "question", true).unwrap();
        world.look().execute("UPDATE run SET status = ?1 WHERE id = ?2", [status, &run_.id]).unwrap();
        let key: i64 = world.look().query_row("SELECT max(key) FROM run", [], |row| row.get(0)).unwrap();
        match run {
            // The usual way. Whoever has written this is gone when it is read.
            None => store.hold(&saved.id).unwrap().stop(key),
            Some(content) => {
                let path = world.home().join("cli/open").join(&saved.id).with_extension("lock");
                fs::write(path, content).unwrap();
            }
        }
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        let run = store_run(&world, &run_);
        (run.status, run.reason.unwrap())
    };
    let (ended, waits) = ((Status::Finished, "stopped".to_owned()), (Status::Paused, "paused".to_owned()));
    assert_eq!((note(None, "active"), note(None, "paused")), (ended.clone(), ended.clone()));
    // An earlier question of this conversation, and none.
    assert_eq!((note(Some(&[0, 0, 0, 0, 0, 0, 0, 99]), "active"), note(Some(b""), "active")), (waits.clone(), waits));
    // Nobody knows whom this meant.
    for damaged in [&b"\0\0"[..], b"\0\0\0\0\0\0\0\x01\0"] {
        assert_eq!(note(Some(damaged), "active"), ended);
    }
}

/// After that everything is as it was before: the next question of the same conversation has nothing to do with it.
#[test]
fn a_note_that_nobody_can_read_counts_once() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, first, ..) = world.accept(&mut store, None, "question", true).unwrap();
    let path = world.home().join("cli/open").join(&saved.id).with_extension("lock");
    fs::write(path, b"\0\0\0\0\0\0\0\x01\0").unwrap();
    let mut crash = |run: &Run| {
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        store_run(&world, run).status
    };
    assert_eq!(crash(&first), Status::Finished);
    let (_, second, ..) = world.accept(&mut world.open(), Some(&saved), "another one", true).unwrap();
    assert_eq!(crash(&second), Status::Paused);
}

/// Somebody can stop two runs before the store takes any of it, and a run that was held begins after later ones.
#[test]
fn every_note_counts() {
    for other in [-1, 1] {
        let world = World::new(Vec::new());
        let mut store = world.open();
        let (saved, run, ..) = world.accept(&mut store, None, "question", true).unwrap();
        let key: i64 = world.look().query_row("SELECT max(key) FROM run", [], |row| row.get(0)).unwrap();
        let held = store.hold(&saved.id).unwrap();
        held.stop(key + other);
        held.stop(key);
        held.stop(key + other);
        drop(held);
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        assert_eq!(store_run(&world, &run).reason.as_deref(), Some("stopped"), "{other}");
    }
}

/// The money for a request without a known end stays reserved, also if the run was stopped and nobody could say so.
#[test]
fn a_noted_stop_keeps_what_was_reserved() {
    let world = World::new(Vec::new());
    let mut store = world.open();
    let (saved, run, ..) = world.accept(&mut store, None, "question", true).unwrap();
    let key: i64 = world.look().query_row("SELECT max(key) FROM run", [], |row| row.get(0)).unwrap();
    let sent = "INSERT INTO dispatch (run, number, attempt, items, state, sent, reserved) VALUES (?1, 1, 1, 1, 'sent', 0, 700)";
    world.look().execute(sent, [key]).unwrap();
    let held = store.hold(&saved.id).unwrap();
    held.stop(key);
    store.recover(&saved, &held).unwrap();
    let spent = store.spent(&saved, Some(&run)).unwrap();
    assert_eq!((spent.reserved, spent.unresolved), (700, 1));
    assert_eq!(store_run(&world, &run).reason.as_deref(), Some("stopped"));
}
