//! Long work: what a model still knows once a conversation no longer fits into a request, after a restart and after
//! somebody has changed the question.

mod support;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lemma::cancel::Cancel;
use lemma::context::{self, NOTE, RECALL, Room, Task};
use lemma::engine::{
    self, Ask, CUT_OFF, Call, Cause, Checked, Checker, Control, Conversation, Entry, Event, Failure, Fate, Item, Job,
    Journal, Limits, Naming, Origin, Outcome, Permit, Provider, REPORT, Request, Sample, Show, Told, Tool, Tools,
    Usage, Work,
};
use lemma::price::{Rates, SEARCH, Tariff};
use lemma::record::Recorder;
use lemma::store::{Count, More, Party, Place, Question, Saved, Status, Store, wall};
use lemma::turn::{Bound, Reason};
use rusqlite::{Connection, params};
use serde_json::{Value, json, value::RawValue};
use support::Scratch;

const LIMITS: Limits = Limits { requests: Some(24), time: Some(Duration::from_secs(900)), cost: None };
/// So little that a few pages fill it: 19,900 tokens for a conversation.
const NARROW: Room = Room { context: 40_000, output: 4_000, base: 100, tools: true };

/// What a reply can reach while its request is on the way.
struct Live<'a> {
    items: &'a [Item],
    run: &'a (Arc<Recorder>, Arc<Control>),
}

impl Live<'_> {
    fn add(&self, text: &str) {
        assert!(self.run.0.amend(&self.run.1, text, None));
    }

    fn stop(&self) {
        self.run.0.stop(&self.run.1);
    }

    /// Everything that the model gets to read.
    fn text(&self) -> String {
        self.items.iter().map(|item| lemma::context::said(item) + "\n").collect()
    }
}

type Reply = Box<dyn FnOnce(&Live<'_>) -> Result<Sample, Failure> + Send>;

fn then(reply: impl FnOnce(&Live<'_>) -> Result<Sample, Failure> + Send + 'static) -> Reply {
    Box::new(reply)
}

fn blocks(text: &str, calls: &[Call]) -> Vec<Box<RawValue>> {
    let raw = |value: Value| RawValue::from_string(value.to_string()).unwrap();
    let text = (!text.is_empty()).then(|| raw(json!({"type": "text", "text": text})));
    let calls = calls.iter().map(|Call { id, name, arguments }| {
        raw(json!({"type": "function_call", "call_id": id, "name": name, "arguments": arguments}))
    });
    text.into_iter().chain(calls).collect()
}

/// A complete response. The provider counts four bytes as one token.
fn sample(live: &Live<'_>, text: &str, calls: Vec<Call>) -> Sample {
    let replay = blocks(text, &calls);
    let read: usize = live.items.iter().map(|item| lemma::context::size(item) as usize).sum();
    let written: usize = replay.iter().map(|block| block.get().len()).sum();
    let usage = Usage { input: read as u64 / 4, output: written as u64 / 4, ..Usage::default() };
    Sample { text: text.into(), calls, replay, usage: Some(usage), ..Sample::default() }
}

fn call(id: &str, name: &str, arguments: Value) -> Call {
    Call { id: id.into(), name: name.into(), arguments: arguments.to_string() }
}

fn say(text: impl Into<String>) -> Reply {
    let text = text.into();
    then(move |live| Ok(sample(live, &text, Vec::new())))
}

fn calls(id: &'static str, name: &'static str, arguments: Value) -> Reply {
    then(move |live| Ok(sample(live, "", vec![call(id, name, arguments)])))
}

fn report(text: &'static str, arguments: Value) -> Reply {
    then(move |live| Ok(sample(live, text, vec![call("report", REPORT.name, arguments)])))
}

#[derive(Default)]
struct Script {
    replies: VecDeque<Reply>,
    /// What each request contained, item by item, and how many bytes that is.
    seen: Vec<Vec<String>>,
    sizes: Vec<u64>,
    /// Which requests allowed no tool.
    only_words: Vec<bool>,
    room: Room,
    run: Option<(Arc<Recorder>, Arc<Control>)>,
    tariff: Option<Tariff>,
}

impl Provider for Script {
    fn sample(&mut self, request: &Request<'_>, _: &Cancel, text: &mut dyn FnMut(Show<'_>)) -> Result<Sample, Failure> {
        whole(request.items);
        self.seen.push(request.items.iter().map(|item| format!("{item:?}")).collect());
        self.sizes.push(request.items.iter().map(lemma::context::size).sum());
        self.only_words.push(request.only_words);
        let live = Live { items: request.items, run: self.run.as_ref().unwrap() };
        let reply = self.replies.pop_front().expect("one request too many")(&live)?;
        text(Show::Text(&reply.text));
        Ok(reply)
    }

    fn room(&self) -> Room {
        self.room
    }

    fn tariff(&self) -> Option<Tariff> {
        self.tariff
    }
}

/// No provider takes a call without a result, a result without a call, or a tool that nobody has offered.
fn whole(items: &[Item]) {
    let (mut waiting, mut tools) = (Vec::new(), Vec::new());
    for item in items {
        match item {
            Item::Model(blocks) => {
                assert!(waiting.is_empty(), "{waiting:?} have no result");
                for block in blocks {
                    let block: Value = serde_json::from_str(block.get()).unwrap();
                    waiting.extend(block["call_id"].as_str().map(str::to_owned));
                    assert!(block["name"].is_null() || tools.contains(&block["name"].as_str().unwrap().to_owned()));
                }
            }
            Item::Result { call, .. } => {
                let place = waiting.iter().position(|id| id == call).expect("a result without a call");
                waiting.remove(place);
            }
            Item::Offer(tool) => {
                assert!(!tools.contains(&tool.name.to_owned()), "{} is there twice", tool.name);
                tools.push(tool.name.into());
            }
            Item::User(_) | Item::Guidance(_) => {}
        }
    }
    assert!(waiting.is_empty(), "{waiting:?} have no result");
}

/// Accepts the argument "good" and counts how often it runs. What is "kept" was checked before. What it says can be made
/// longer.
#[derive(Default)]
struct Good(AtomicU32, usize);

impl Checker for Good {
    fn tool(&self) -> Tool {
        Tool { name: "check", about: "Checks.", schema: "{}" }
    }

    fn check(&self, arguments: &str) -> Checked {
        self.0.fetch_add(1, Ordering::SeqCst);
        let accepted = arguments.contains("good");
        let evidence = accepted.then(|| "ev-good".to_owned());
        let summary = format!("the check of {arguments}");
        let output = format!("{summary}: {accepted}{}", " z".repeat(self.1 / 2));
        Checked { accepted, evidence, output, summary, failed: false, is_known: arguments.contains("kept") }
    }
}

/// A question, and whether somebody lets it go on by itself.
struct Asked {
    outcome: Outcome,
    events: Vec<String>,
}

struct World {
    scratch: Scratch,
    script: Script,
    checker: Good,
    saved: Option<Saved>,
    recovers: bool,
}

const ADA: &str = "payer-ada";

impl World {
    fn new(room: Room) -> Self {
        let script = Script { room, ..Script::default() };
        Self { scratch: Scratch::new(), script, checker: Good::default(), saved: None, recovers: false }
    }

    /// Questions stay open here after a request that has brought nothing.
    fn recovering() -> Self {
        Self { recovers: true, ..Self::new(NARROW) }
    }

    /// Opens the store like a new process, because nothing else is left of the one before.
    fn open(&self) -> Store {
        let store = Store::open(&self.scratch.path().join("home"), "cli", wall()).unwrap();
        if self.recovers { store.recovering() } else { store }
    }

    /// What somebody can still use, for a process that knows nothing else.
    fn draft(&self) -> Option<(u32, bool, String)> {
        let found = self.open().draft(self.saved.as_ref().unwrap(), None).unwrap()?;
        Some((found.draft.attempt, found.draft.is_whole, found.text))
    }

    /// Whoever opens the conversation next finds nothing that could go on.
    fn is_over(&self, reason: &str, code: Option<&str>) {
        let mut store = self.open();
        let saved = self.saved.as_ref().unwrap();
        let held = store.hold(&saved.id).unwrap();
        store.recover(saved, &held).unwrap();
        assert!(store.unfinished(saved).unwrap().is_empty());
        let run = store.latest(saved).unwrap().unwrap();
        assert_eq!((run.status, run.reason.as_deref(), run.code.as_deref()), (Status::Finished, Some(reason), code));
        let more =
            store.extend(&run, saved, None, None, None, &More { requests: Some(Count::Of(5)), ..More::default() });
        assert_eq!(more.err(), Some("not_paused"));
    }

    fn look(&self) -> Connection {
        Connection::open(self.scratch.path().join("home/cli/conversations.db")).unwrap()
    }

    fn number(&self, query: &str) -> i64 {
        self.look().query_row(query, [], |row| row.get(0)).unwrap()
    }

    fn ask(&mut self, prompt: &str, persist: bool, replies: Vec<Reply>) -> Asked {
        self.ask_within(prompt, persist, LIMITS, replies)
    }

    fn ask_within(&mut self, prompt: &str, persist: bool, limits: Limits, replies: Vec<Reply>) -> Asked {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let submission = format!("s{}", NEXT.fetch_add(1, Ordering::SeqCst));
        let mut store = self.open();
        let tool = Some(self.checker.tool());
        let mut history = match &self.saved {
            Some(saved) => store.history(saved, tool).unwrap(),
            None => Conversation::default(),
        };
        let work = Work::begin(&mut history, prompt.into(), tool, persist);
        let question = Question { submission: &submission, request: "{}", prompt, persist, limits };
        let party = Party {
            payer: ADA.into(),
            auth: Some("api_key".into()),
            provider: "openai".into(),
            model: "m-1".into(),
            label: "M 1".into(),
            traits: None,
        };
        let (id, held) = store.fresh().unwrap();
        let place = self.saved.as_ref().map_or(Place::New(&party, &id), Place::In);
        let (saved, _, owned) = store.accept(place, None, &question, &history, &work).unwrap();
        history.keep();
        self.saved = Some(saved);
        let recorder = Arc::new(Recorder::new(
            Arc::new(Mutex::new(store)),
            owned,
            &held,
            Arc::new(std::time::Instant::now),
            Arc::default(),
        ));
        let control = Arc::new(recorder.control(persist, &limits, Vec::new()));
        self.go_on(history, work, recorder, control, replies)
    }

    /// Goes on with a question that is paused.
    fn resume(&mut self, replies: Vec<Reply>) -> Asked {
        self.extend(&More::default(), replies)
    }

    /// The same with more than it could use before.
    fn extend(&mut self, more: &More, replies: Vec<Reply>) -> Asked {
        let mut store = self.open();
        let saved = self.saved.clone().unwrap();
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        let run = store.unfinished(&saved).unwrap().into_iter().find(|run| run.status == Status::Paused).unwrap();
        let reopened = store.extend(&run, &saved, Some(self.checker.tool()), None, None, more).unwrap();
        let store = Arc::new(Mutex::new(store));
        let recorder =
            Arc::new(Recorder::new(store, reopened.owned, &held, Arc::new(std::time::Instant::now), Arc::default()));
        let control = Arc::new(recorder.control(run.persist, &reopened.limits, reopened.amendments));
        self.go_on(reopened.conversation, reopened.work, recorder, control, replies)
    }

    fn go_on(
        &mut self,
        mut history: Conversation,
        work: Work,
        recorder: Arc<Recorder>,
        control: Arc<Control>,
        replies: Vec<Reply>,
    ) -> Asked {
        self.script.replies = replies.into();
        self.script.run = Some((recorder.clone(), control.clone()));
        let mut events = Vec::new();
        let answerer = (&mut self.script as &mut dyn Provider, Some(&self.checker as &dyn Tools));
        let outcome = recorder.work(&mut history, work, answerer, &control, &mut |event| {
            events.push(match event {
                Event::Text(text) => format!("text {}", &text[..text.len().min(20)]),
                Event::Check { result, .. } => format!("check {}", result.accepted),
                Event::Attempt(number) => format!("attempt {number}"),
                Event::Amended(_) => "amended".into(),
                Event::Left(_) => "left".into(),
                Event::Addressed { item, .. } => format!("addressed {item}"),
                Event::Rolled(item) => format!("rolled {item}"),
                Event::Withheld => "withheld".into(),
                Event::Web(act) => format!("web {:?}", act.stage),
                Event::Drafted(_) | Event::Settled(..) | Event::Hosted(_) => return,
            });
        });
        assert!(self.script.replies.is_empty(), "{} replies are left: {outcome:?}", self.script.replies.len());
        self.script.run = None;
        Asked { outcome, events }
    }

    /// Fills the conversation until its last item has this number. Every exchange is a question and an answer.
    fn fill(&mut self, last: i64, bytes: usize) {
        for number in 1.. {
            if self.number_of_items() >= last {
                break;
            }
            let answer = format!("answer {number} {}", "lorem ".repeat(bytes / 6));
            self.ask(&format!("question {number}"), false, vec![say(answer)]);
        }
        assert_eq!(self.number_of_items(), last);
    }

    fn number_of_items(&self) -> i64 {
        if self.saved.is_none() { 0 } else { self.number("SELECT items FROM conversation") }
    }

    fn history(&self) -> Vec<String> {
        let look = self.look();
        let mut list = look.prepare("SELECT number || kind || coalesce(call, '-') || body FROM item ORDER BY number");
        let rows = list.as_mut().unwrap().query_map([], |row| row.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn last_request(&self) -> String {
        self.script.seen.last().unwrap().join("\n")
    }

    /// Makes the next request begin a new window, whatever is in this one.
    fn crowd(&self) {
        let context = self.script.room.context as i64;
        self.look().execute("UPDATE conversation SET tokens = ?1, counted = items", [context]).unwrap();
    }
}

#[test]
fn a_short_conversation_stays_as_it_was() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    for number in 1..=20 {
        world.ask(&format!("question {number}"), false, vec![say(format!("answer {number}"))]);
    }
    // One request for each question, everything is still in there, and there is nothing besides.
    assert_eq!((world.script.seen.len(), world.number("SELECT count(*) FROM dispatch")), (20, 20));
    let last = &world.script.seen[19];
    assert_eq!(last.len(), 1 + 20 + 19, "a tool, the questions and the answers");
    assert!(!last.iter().any(|item| item.contains(RECALL.name) || item.contains(NOTE.name) || item.contains("Lemma")));
    for (earlier, later) in world.script.seen.iter().zip(&world.script.seen[1..]) {
        assert_eq!(earlier[..], later[..earlier.len()]);
    }
    assert_eq!(world.number("SELECT window FROM conversation"), 0);
}

#[test]
fn a_long_conversation_goes_on_with_a_record() {
    let mut world = World::new(NARROW);
    let mut before: Vec<String> = Vec::new();
    for number in 1..=120 {
        let answer = format!("answer {number}: {}", "lorem ipsum ".repeat(200));
        let asked = world.ask(&format!("question {number}"), false, vec![say(answer)]);
        assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Answered, 1), "memory costs no request");
        // The history only ever gains something.
        let after = world.history();
        assert_eq!(after[..before.len()], before);
        before = after;
        let request = world.last_request();
        assert!(request.contains(&format!("User(\"question {number}\")")), "{request}");
    }
    let total: i64 = world.number("SELECT sum(length(body)) FROM item");
    let largest = *world.script.sizes.iter().max().unwrap();
    assert!(largest < 80_000 && total > 280_000, "{largest} of {total}");
    assert!(world.number("SELECT window FROM conversation") > 1);
    // Between two windows every request only adds to the one before.
    let windows = world.script.seen.windows(2).filter(|pair| pair[1].len() < pair[0].len()).count();
    let grown = world.script.seen.windows(2).filter(|pair| pair[1].starts_with(&pair[0])).count();
    assert!((2..12).contains(&windows), "{windows}");
    assert_eq!(windows + grown, 119);
    // The record says what was said last, and where the rest is.
    let first = world.script.seen.windows(2).find(|pair| pair[1].len() < pair[0].len()).unwrap()[1].join("\n");
    assert!(first.contains("The latest exchanges") && first.contains("recall") && first.contains(", from you]"));
}

#[test]
fn what_a_record_leaves_out_can_be_read_again() {
    let mut world = World::new(Room { context: 200_000, ..NARROW });
    let long = format!("start {} the needle é {} end", "a".repeat(20_000), "b".repeat(20_000));
    let body = long.clone();
    world.ask("Find the lemma of Ada.", false, vec![say(long)]);
    world.crowd();
    let asked = world.ask(
        "Now something else.",
        false,
        vec![
            then(|live| {
                assert!(!live.text().contains("the needle"), "it is too long for the record");
                Ok(sample(live, "", vec![call("c1", RECALL.name, json!({"words": "NEEDLE É"}))]))
            }),
            then(|live| {
                let Some(Item::Result { output, failed: false, .. }) = live.items.last() else { panic!() };
                let found: Vec<_> = output.lines().skip(1).collect();
                assert!(found.len() == 1 && found[0].starts_with("[item 3, from you] ... "), "{output}");
                assert!(found[0].contains("the needle é"), "{output}");
                Ok(sample(live, "", vec![call("c2", RECALL.name, json!({"first": 2, "last": 3}))]))
            }),
            then(|live| {
                let Some(Item::Result { output, .. }) = live.items.last() else { panic!() };
                assert!(output.contains("[item 2, from the user]\nFind the lemma of Ada."), "{output}");
                let (part, more) = output.rsplit_once("\n[There is more. Go on with first 3 and skip ").unwrap();
                let skip: usize = more.strip_suffix(".]").unwrap().parse().unwrap();
                assert!(part.ends_with(&"a".repeat(1_000)) && output.len() < 17_000);
                Ok(sample(live, "", vec![call("c3", RECALL.name, json!({"first": 3, "skip": skip, "last": null}))]))
            }),
            // Nonsense gets an answer as well.
            then(|live| {
                let Some(Item::Result { output, .. }) = live.items.last() else { panic!() };
                assert!(output.contains("a the needle é b"), "{}", output.len());
                let nonsense = [json!({"first": 99}), json!({"first": 0}), json!({}), json!([]), json!({"words": " "})];
                let calls = nonsense.into_iter().enumerate();
                let calls =
                    calls.map(|(index, arguments)| call(&format!("n{index}"), RECALL.name, arguments)).collect();
                Ok(sample(live, "", calls))
            }),
            then(|live| {
                let last = &live.items[live.items.len() - 5..];
                assert!(last.iter().all(|item| matches!(item, Item::Result { failed: true, .. })), "{last:?}");
                Ok(sample(live, "Done.", Vec::new()))
            }),
        ],
    );
    assert_eq!(
        (asked.outcome.reason, asked.outcome.checks),
        (Reason::Answered, 0),
        "looking something up proves nothing"
    );
    let saved: String = world.look().query_row("SELECT body FROM item WHERE number = 3", [], |row| row.get(0)).unwrap();
    assert_eq!(saved, serde_json::to_string(&blocks(&body, &[])).unwrap());
}

/// Otherwise the model would ask for the same again and again.
#[test]
fn what_was_just_looked_up_is_in_the_next_window() {
    let mut world = World::new(NARROW);
    world.ask("The key is 7.", false, vec![say("I see. ".repeat(1_000))]);
    world.crowd();
    world.ask(
        "What is the key?",
        false,
        vec![
            then(|live| {
                let calls = vec![call("c1", RECALL.name, json!({"first": 2})), call("c2", "check", json!("bad"))];
                Ok(sample(live, "", calls))
            }),
            say("It is 7."),
        ],
    );
    world.crowd();
    let asked = world.ask(
        "And now?",
        false,
        vec![
            then(|live| {
                let calls = vec![call("c3", RECALL.name, json!({"words": "the key is"}))];
                Ok(crowded(live, &"Let me look. ".repeat(500), calls))
            }),
            then(|live| {
                let text = live.text();
                // Only what the model has not seen yet is worth another copy.
                assert_eq!(text.matches("From the history of this conversation:").count(), 1, "{text}");
                assert!(text.contains("[item 2, from the user] ... the key is 7."), "{text}");
                Ok(sample(live, "Still 7.", Vec::new()))
            }),
        ],
    );
    assert_eq!(asked.events.iter().filter(|event| event.starts_with("rolled")).count(), 1, "{:?}", asked.events);
}

#[test]
fn long_results_never_fill_a_request() {
    let mut world = World::new(NARROW);
    world.checker.1 = 20_000;
    let mut replies: Vec<Reply> = (0..80)
        .map(|number| {
            let id: &'static str = format!("c{number}").leak();
            calls(id, "check", json!(format!("bad {number}")))
        })
        .collect();
    // The first of them has left the window long ago.
    replies.push(then(|live| {
        assert!(!live.text().contains("the check of \"bad 0\": false z"));
        Ok(sample(live, "", vec![call("r1", RECALL.name, json!({"words": "\"bad 0\": false"}))]))
    }));
    replies.push(then(|live| {
        let Some(Item::Result { output, failed: false, .. }) = live.items.last() else { panic!() };
        assert!(output.contains("the check of \"bad 0\": false z"), "{output}");
        Ok(sample(live, "Nothing.", vec![call("r", REPORT.name, json!({"status": "blocked"}))]))
    }));
    let asked = world.ask_within(PROBLEM, true, Limits { requests: Some(200), ..LIMITS }, replies);
    assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Blocked, 82), "windows cost no request");
    let largest = *world.script.sizes.iter().max().unwrap();
    let total = world.number("SELECT sum(length(body)) FROM item");
    assert!(largest < 80_000 && total > 1_600_000, "{largest} of {total}");
    assert!(asked.events.iter().filter(|event| event.starts_with("rolled")).count() > 10);
}

#[test]
fn nothing_of_one_conversation_gets_into_another() {
    let mut world = World::new(NARROW);
    world.fill(41, 2_000);
    let first = world.saved.take().unwrap();
    world.ask("A secret: SYNTHETIC-7.", false, vec![say("I will keep it.")]);
    world.saved = Some(first);
    world.look().execute("UPDATE conversation SET tokens = 19000, counted = items WHERE key = 1", []).unwrap();
    world.ask(
        "Do you know a secret?",
        true,
        vec![
            calls("c1", RECALL.name, json!({"words": "SYNTHETIC-7"})),
            then(|live| {
                let text = live.text();
                assert!(text.contains("No item contains \"SYNTHETIC-7\".") && !text.contains("A secret:"), "{text}");
                Ok(sample(live, "No.", vec![call("r", REPORT.name, json!({"status": "complete", "addressed": []}))]))
            }),
        ],
    );
}

#[test]
fn the_notes_of_a_model_stay_with_it() {
    let mut world = World::new(NARROW);
    let note = |id, text: &str| call(id, NOTE.name, json!({"text": text}));
    let asked = world.ask(
        "Prove it.",
        true,
        vec![
            then(move |live| {
                let odd = call("n0", NOTE.name, json!({"notes": "The base case is wrong."}));
                Ok(sample(live, "", vec![note("n1", "old"), odd, call("c1", "check", json!("bad"))]))
            }),
            // Notes alone do not end an attempt, and they replace each other.
            then(move |live| Ok(sample(live, "", vec![note("n2", "Induction on n fails at n = 3.")]))),
            then(move |live| Ok(sample(live, "", vec![note("n3", &"x".repeat(8_193))]))),
            then(|live| {
                let Some(Item::Result { output, failed: true, .. }) = live.items.last() else { panic!() };
                assert!(output.starts_with("Not kept."));
                Ok(sample(live, "No proof yet.", Vec::new()))
            }),
            report("I cannot get further.", json!({"status": "partial", "addressed": []})),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.attempts), (Reason::Partial, 2));
    world.crowd();
    world.ask(
        "Go on.",
        true,
        vec![
            then(|live| {
                let text = live.text();
                assert!(text.contains("Nobody has checked them\nInduction on n fails at n = 3.\n"), "{text}");
                // Once is enough, and what they have replaced does not come back.
                assert_eq!(text.matches("Induction on n fails").count(), 1, "{text}");
                assert!(!text.contains("old") && text.contains("(called check with"), "{text}");
                // What was not kept is nowhere else.
                assert_eq!(text.matches("The base case is wrong.").count(), 1, "{text}");
                Ok(sample(live, "", vec![call("r", REPORT.name, json!({"status": "blocked"}))]))
            }),
            say("Blocked."),
        ],
    );
}

/// Keeps a note and does nothing else.
fn note(id: &'static str) -> Reply {
    calls(id, NOTE.name, json!({"text": format!("Plan {id}: try induction on the length of R.")}))
}

const COMPLETE: &str = r#"{"status": "complete", "addressed": []}"#;

fn settle(text: &'static str) -> Reply {
    report(text, serde_json::from_str(COMPLETE).unwrap())
}

/// Which requests of a script had to go without tools.
fn withheld(world: &World) -> String {
    world.script.only_words.iter().map(|only_words| if *only_words { 'w' } else { '.' }).collect()
}

/// This is how a real run has spent all of its 24 requests: 24 notes, and not one word about the question.
#[test]
fn a_model_that_only_keeps_notes_has_to_say_something() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let asked = world.ask(
        PROBLEM,
        true,
        vec![
            note("n1"),
            note("n2"),
            note("n3"),
            // It gets its notes back, is told what to do, and nothing that was said before has changed.
            then(|live| {
                assert!(live.text().contains("Plan n3"));
                assert!(matches!(live.items.last(), Some(Item::Guidance(text)) if text == engine::ONLY_WORDS));
                Ok(sample(live, "Idempotents lift along N, because N is nil.", Vec::new()))
            }),
            // Afterwards it has its tools again.
            note("n4"),
            settle("Yes. Idempotents lift modulo a nil ideal."),
        ],
    );
    assert_eq!(withheld(&world), "...w..");
    let Outcome { reason, requests, attempts, .. } = asked.outcome;
    assert_eq!((reason, requests, attempts), (Reason::Answered, 6, 2));
    assert_eq!(asked.events.iter().filter(|event| *event == "withheld").count(), 1, "{:?}", asked.events);
    for (earlier, later) in world.script.seen.iter().zip(&world.script.seen[1..]) {
        assert_eq!(earlier[..], later[..earlier.len()], "the history was changed");
    }
}

/// Another real run has begun with two notes and then worked. Nothing gets in its way.
#[test]
fn two_notes_before_the_work_are_welcome() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = vec![note("n1"), note("n2")];
    replies.extend((1..=14).map(|number| say(format!("Attempt {number} settles the case of length {number}."))));
    replies.push(settle("Yes."));
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, asked.outcome.requests, asked.outcome.attempts), (Reason::Answered, 17, 15));
    assert_eq!(withheld(&world), ".".repeat(17));
    assert!(!world.last_request().contains(engine::ONLY_WORDS));
}

/// A provider that does not keep to it gets one more chance, and then the run ends with what there is.
#[test]
fn notes_without_end_do_not_use_up_a_run() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = vec![say("The case N = 0 is trivial.")];
    replies.extend(["n1", "n2", "n3", "n4", "n5"].map(note));
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!(withheld(&world), "....ww");
    assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Blocked, Some("no_progress")));
    assert_eq!((asked.outcome.requests, asked.outcome.attempts), (6, 2));
    // Everything that was written is still there, and the last notes count.
    let kept: String = world.look().query_row("SELECT notes FROM conversation", [], |row| row.get(0)).unwrap();
    assert!(kept.starts_with("Plan n5"), "{kept}");
    assert!(world.history().iter().any(|item| item.contains("The case N = 0 is trivial.")));
    assert_eq!(world.history().iter().filter(|item| item.contains("Lemma note: your last replies")).count(), 1);

    // The next question begins anew.
    let asked = world.ask("Try again.", true, vec![note("m1"), note("m2"), settle("Yes.")]);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "....ww..."));
}

/// Words that are fewer than those in the note next to them are a remark about it, whatever their number.
#[test]
fn a_remark_next_to_a_note_is_no_work() {
    let remark = |id: &'static str| {
        then(move |live| {
            let text = json!({"text": format!("Plan {id}: try induction on the length of R.")});
            Ok(sample(live, &format!("Noting {id}."), vec![call(id, NOTE.name, text)]))
        })
    };
    let attempt = |id: &'static str| {
        then(move |live| {
            let text = format!("Attempt {id}: for R of finite length, lift step by step along the powers of N.");
            Ok(sample(live, &text, vec![call(id, NOTE.name, json!({"text": "Finite length is done."}))]))
        })
    };
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let replies = vec![remark("n1"), note("n2"), remark("n3"), say("It holds."), settle("Yes.")];
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "...w."));

    // Notes next to work are what they are for, however often.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies: Vec<Reply> = ["a1", "a2", "a3", "a4", "a5", "a6"].map(attempt).into();
    // A short answer is as good as a long one.
    replies.extend([say("It holds."), note("n1"), note("n2"), say("1."), note("n3"), note("n4"), settle("Yes.")]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, withheld(&world)), (Reason::Answered, ".".repeat(13)));
}

/// A check is work. Looking something up is not, but nobody minds it either.
#[test]
fn a_note_next_to_a_check_is_not_alone() {
    let both = |id: &'static str, check: &'static str| {
        then(move |live| {
            let notes = call(id, NOTE.name, json!({"text": "Trying it."}));
            Ok(sample(live, "", vec![notes, call(check, "check", json!(check))]))
        })
    };
    let look = |id| calls(id, RECALL.name, json!({"first": 2, "last": 2, "skip": null, "words": null}));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = vec![note("n1"), note("n2"), both("n3", "good1"), note("n4"), note("n5"), both("n6", "good2")];
    replies.push(settle("Yes."));
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.checks, withheld(&world).as_str()), (2, "......."));

    // Only a new window offers a look back. The first time it tells something, and later it is no more than a note.
    let mut world = World::new(NARROW);
    world.fill(5, 6_000);
    world.crowd();
    let replies = vec![note("n1"), look("l1"), note("n2"), look("l2"), settle("Yes.")];
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.checks, withheld(&world).as_str()), (0, "......w"));
}

/// The same holds for calls that tell a model nothing new. They cost as much as notes do.
#[test]
fn calls_that_lead_nowhere_do_not_use_up_a_run() {
    let check = |id: &'static str, what: &'static str| calls(id, "check", json!(what));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    // What was rejected once is not checked again.
    let mut replies = vec![check("c1", "bad1"), check("c2", "bad1"), note("n1"), check("c3", "bad1")];
    let open = report("It is open.", json!({"status": "partial", "addressed": []}));
    replies.extend([say("Not with this element."), check("c4", "bad2"), open]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.checks, withheld(&world).as_str()), (2, "....w.."));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let replies = ["c1", "c2", "c3", "c4", "c5", "c6"].map(|id| check(id, "bad1"));
    let asked = world.ask(PROBLEM, true, replies.into());
    let Outcome { reason, code, requests, idle, .. } = asked.outcome;
    assert_eq!((reason, code.as_deref(), requests), (Reason::Blocked, Some("no_progress"), 6));
    assert_eq!((idle.notes, idle.most_in_a_row, idle.withheld), (0, 5, 1));
}

/// The result of a check that was kept is as good as a new one, but asking for it is no work.
#[test]
fn what_was_checked_before_supports_an_answer_and_is_no_step() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let replies = vec![
        calls("c1", "check", json!("good and kept")),
        report("Yes, by ev-good.", json!({"status": "complete", "addressed": []})),
    ];
    let Outcome { reason, evidence, checks, .. } = world.ask(PROBLEM, true, replies).outcome;
    assert_eq!((reason, evidence.as_deref(), checks), (Reason::Supported, Some("ev-good"), 1));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let ids = ["c1", "c2", "c3", "c4", "c5"];
    let replies = ids.map(|id| calls(id, "check", json!(format!("kept {id}"))));
    let asked = world.ask(PROBLEM, true, replies.into());
    let Outcome { reason, code, requests, .. } = asked.outcome;
    assert_eq!((reason, code.as_deref(), requests), (Reason::Blocked, Some("no_progress"), 5));
}

/// Neither a pause nor a crash gives a model its notes back.
#[test]
fn a_run_that_goes_on_later_still_knows_about_the_notes() {
    let paused = |id: &'static str| {
        then(move |live| {
            live.run.1.pause();
            Ok(sample(live, "", vec![call(id, NOTE.name, json!({"text": format!("Plan {id}.")}))]))
        })
    };
    // Before, right at and after the point where the notes are taken away.
    for (before, expected) in [(1, ".|..ww"), (2, "..|.ww"), (3, "...|ww"), (4, "...w|w")] {
        let names = ["n1", "n2", "n3", "n4", "n5"];
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let mut replies: Vec<Reply> = names[..before - 1].iter().map(|id| note(id)).collect();
        replies.push(paused(names[before - 1]));
        let asked = world.ask(PROBLEM, true, replies);
        assert_eq!((asked.outcome.reason, asked.outcome.is_open), (Reason::Paused, true));
        // This is also how it looks after a crash, because nothing but the store is left.
        world.look().execute("UPDATE run SET status = 'active'", []).unwrap();
        let asked = world.resume(names[before..].iter().map(|id| note(id)).collect());
        assert_eq!(asked.outcome.code.as_deref(), Some("no_progress"), "{before}");
        let (first, rest) = expected.split_once('|').unwrap();
        assert_eq!(withheld(&world), format!("{first}{rest}"));
        let guidance = |item: &&String| item.contains("Lemma note: your last replies");
        assert_eq!(world.history().iter().filter(guidance).count(), 1, "{before}");
    }
    // After words of its own a model has its tools back, and the count begins again.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let words = then(|live| {
        live.run.1.pause();
        Ok(sample(live, "It holds for local rings.", Vec::new()))
    });
    world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), words]);
    world.resume(vec![note("n4"), note("n5"), note("n6"), say("It holds for products."), settle("Yes.")]);
    assert_eq!(withheld(&world), "...w...w.");
}

/// The version before this one has saved nothing about notes. Its runs go on, and the count begins there.
#[test]
fn a_run_of_an_older_version_goes_on() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let paused = then(|live| {
        live.run.1.pause();
        Ok(sample(live, "", vec![call("n2", NOTE.name, json!({"text": "Plan n2."}))]))
    });
    world.ask(PROBLEM, true, vec![note("n1"), paused]);
    let older = "UPDATE run SET work = json_remove(work, '$.turn.idle') WHERE work LIKE '%\"idle\"%'";
    assert_eq!(world.look().execute(older, []).unwrap(), 1);
    let last = vec![note("n3"), note("n4"), note("n5"), say("It holds for local rings."), settle("Yes.")];
    let asked = world.resume(last);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, ".....w."));
}

/// What the user allows comes first. No request is on its way that anybody has not admitted.
#[test]
fn a_limit_or_a_stop_also_ends_a_run_that_only_keeps_notes() {
    for (requests, expected) in [(3, "..."), (4, "...w")] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let mut replies = vec![note("n1"), note("n2"), note("n3")];
        if requests == 4 {
            replies.push(say("It holds for local rings."));
        }
        let asked = world.ask_within(PROBLEM, true, Limits { requests: Some(requests), ..LIMITS }, replies);
        assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Limit(Bound::Requests), requests));
        assert_eq!(withheld(&world), expected);
        assert_eq!(world.number("SELECT count(*) FROM dispatch"), i64::from(requests));
    }
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let stops = then(|live| {
        live.stop();
        Err(Failure::new(Reason::Stopped, "stopped"))
    });
    let asked = world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), stops]);
    assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Stopped, 4));
    assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'unknown'"), 1);
}

/// A provider that does not take the field with which a request goes without tools.
fn turned_down() -> Failure {
    let (kind, parameter) = (Some("invalid_request_error"), Some("tool_choice".into()));
    let told = Some(Box::new(Told { event: None, code: Naming::Known, kind, parameter, cause: None }));
    Failure { fate: Fate::Rejected, told, ..Failure::new(Reason::Failed, "unsupported_parameter") }
}

/// Something that may have been received is not sent again. What was turned away has not been worked on, so another
/// request may follow that does without what the provider did not like.
#[test]
fn a_request_without_tools_that_fails_is_never_repeated() {
    let notes = || vec![note("n1"), note("n2"), note("n3")];
    for code in ["connection_lost", "unreadable_response"] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let mut replies = notes();
        replies.push(then(move |_| Err(Failure::new(Reason::Interrupted, code))));
        let asked = world.ask(PROBLEM, true, replies);
        assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Interrupted, Some(code)));
        assert_eq!((asked.outcome.requests, withheld(&world).as_str()), (4, "...w"));
    }
    let turned_away = |reason| then(move |_| Err(Failure { reason, ..turned_down() }));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = notes();
    replies.extend([turned_away(Reason::Failed), say("It holds for local rings."), settle("Yes.")]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "...w.."));
    // It is only tried once, and notes still come to an end.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = notes();
    replies.extend([turned_away(Reason::Failed), note("n4"), note("n5")]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.code.as_deref(), withheld(&world).as_str()), (Some("no_progress"), "...w.."));
    // An account that needs attention is another matter.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = notes();
    replies.push(then(|_| {
        let told = Told { code: Naming::Known, ..*turned_down().told.unwrap() };
        let failure = Failure::new(Reason::Paused, "insufficient_permissions");
        Err(Failure { fate: Fate::Rejected, told: Some(Box::new(told)), ..failure })
    }));
    assert_eq!(world.ask(PROBLEM, true, replies).outcome.reason, Reason::Paused);
    assert_eq!(withheld(&world), "...w");
}

/// Notes replace each other, so whoever goes on with them writes all of them again. What stands next to them is judged
/// by itself, and so are words that a provider does not count as part of the answer.
#[test]
fn work_next_to_long_notes_or_calls_is_work() {
    let step = |number: usize, text: usize, remarks: usize, name: &'static str| {
        then(move |live| {
            // Only the first check of the same thing takes place.
            let arguments = json!({"text": format!("bad: {}", "all that is known so far, ".repeat(100))});
            // An attempt that says the same as the one before would end the run for another reason.
            let text = if text > 0 { format!("Step {number}: {}", "x".repeat(text)) } else { String::new() };
            let sample = sample(live, &text, vec![call(&format!("c{number}"), name, arguments)]);
            Ok(Sample { remarks, ..sample })
        })
    };
    for (text, remarks, name, expected) in [
        (600, 0, NOTE.name, "......."),
        (0, 600, NOTE.name, "......."),
        (0, 600, "check", "......."),
        (200, 0, NOTE.name, "...ww"),
        (0, 200, NOTE.name, "...ww"),
        (0, 200, "check", "....ww"),
    ] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let mut replies: Vec<Reply> =
            (0..expected.len().min(6)).map(|number| step(number, text, remarks, name)).collect();
        if !expected.contains('w') {
            replies.push(report("It is open.", json!({"status": "partial", "addressed": []})));
        }
        world.ask(PROBLEM, true, replies);
        assert_eq!(withheld(&world), expected, "{text} {remarks} {name}");
    }
    // A few words on the way are none, however short the notes are.
    let hint = |id| {
        let note = move || vec![call(id, NOTE.name, json!({"text": "Step 2 is next."}))];
        then(move |live| Ok(Sample { remarks: 60, ..sample(live, "", note()) }))
    };
    let mut world = World::new(Room { tools: true, ..Room::default() });
    world.ask(PROBLEM, true, vec![hint("n1"), hint("n2"), hint("n3"), hint("n4"), hint("n5")]);
    assert_eq!(withheld(&world), "...ww");
}

/// Whoever has reported where the question stands and goes on with a note still owes the answer, and nothing else.
#[test]
fn a_note_takes_no_report_back() {
    for remarks in [0, 600] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let noted = then(move |live| {
            let calls = vec![call("n1", NOTE.name, json!({"text": "It is 42."}))];
            Ok(Sample { remarks, ..sample(live, "", calls) })
        });
        let asked = world.ask(PROBLEM, true, vec![settle(""), noted, say("It is 42.")]);
        assert_eq!((asked.outcome.reason, asked.outcome.attempts), (Reason::Answered, 1), "{remarks}");
    }
}

/// What is worked out next to a call begins the count again, even if the call leads nowhere.
#[test]
fn work_next_to_a_call_begins_the_count_again() {
    let futile = |id: &'static str, remarks: usize| {
        then(move |live| Ok(Sample { remarks, ..sample(live, "", vec![call(id, "check", json!("bad"))]) }))
    };
    for (remarks, expected) in [(600, "......."), (100, "....w")] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let mut replies = vec![futile("c1", 0), note("n1"), note("n2"), futile("c2", remarks)];
        if remarks > 100 {
            replies.extend([note("n3"), note("n4")]);
        }
        replies.push(report("It is open.", json!({"status": "partial", "addressed": []})));
        world.ask(PROBLEM, true, replies);
        assert_eq!(withheld(&world), expected);
    }
}

/// A model that wanted to call a tool can have nothing else to say. That is one more reply without anything new.
#[test]
fn an_empty_reply_is_not_the_end_of_the_work() {
    let empty = || then(|_| Err(Failure { fate: Fate::Ended, ..Failure::new(Reason::Incomplete, "empty_response") }));
    let notes = || vec![note("n1"), note("n2"), note("n3")];
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = notes();
    replies.extend([empty(), say("It holds for local rings."), settle("Yes.")]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "...ww."));
    assert_eq!(world.number("SELECT count(*) FROM dispatch"), 6);
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let mut replies = notes();
    replies.extend([empty(), empty()]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.code.as_deref(), withheld(&world).as_str()), (Some("no_progress"), "...ww"));
    // Whoever may still call a tool and says nothing has ended the work, as before.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let asked = world.ask(PROBLEM, true, vec![note("n1"), empty()]);
    assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Incomplete, 2));
}

/// Nobody is told anything about a note that is not true, or that does not hold any more.
#[test]
fn what_is_said_about_a_note_is_true() {
    let result = |world: &World| -> String {
        let last = "SELECT (item.number IN (SELECT number FROM failure)) || body FROM item \
            WHERE kind = 'result' AND call LIKE 'n%' ORDER BY number DESC";
        world.look().query_row(last, [], |row| row.get(0)).unwrap()
    };
    let short = |id: &'static str| {
        then(move |live| {
            let notes = json!({"text": "The answer is 42, and the user wanted to know only that."});
            Ok(sample(live, "It is 42.", vec![call(id, NOTE.name, notes)]))
        })
    };
    let silent = || calls("r1", REPORT.name, serde_json::from_str(COMPLETE).unwrap());
    // The question is settled, so nothing has to go on.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let asked = world.ask(PROBLEM, true, vec![silent(), short("n1")]);
    assert_eq!(asked.outcome.reason, Reason::Answered);
    assert_eq!(result(&world), "0Recorded.");
    // It is still open, and the notes are kept in any case.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    world.ask(PROBLEM, true, vec![note("n1"), settle("Yes.")]);
    assert!(result(&world).starts_with("0Recorded. A note is not an attempt"), "{}", result(&world));
    let mut world = World::new(Room { tools: true, ..Room::default() });
    world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), note("n4"), settle("Yes.")]);
    assert!(result(&world).starts_with("0Your notes are kept."), "{}", result(&world));
    // A model that gives up says so itself, even if it has kept notes for a long time.
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let refused = then(|_| Err(turned_down()));
    let gives_up = calls("r1", REPORT.name, json!({"status": "blocked", "addressed": []}));
    let asked =
        world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), refused, note("n4"), gives_up, short("n5")]);
    assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Blocked, Some("reported")));
}

/// Without the restriction a model is only asked for words. Nobody claims that its tools are gone.
#[test]
fn nothing_is_withheld_that_the_provider_insists_on() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let refused = then(|_| Err(turned_down()));
    let mut replies = vec![note("n1"), note("n2"), note("n3"), refused, say("It holds for local rings.")];
    replies.extend([note("n4"), note("n5"), note("n6"), say("It holds for products."), settle("Yes.")]);
    let asked = world.ask(PROBLEM, true, replies);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "...w......"));
    assert_eq!(asked.events.iter().filter(|event| *event == "withheld").count(), 1, "{:?}", asked.events);
    assert_eq!(asked.outcome.idle.withheld, 1);
    assert_eq!(world.history().iter().filter(|item| item.contains("Lemma note: your last replies")).count(), 2);
    // What a provider says about the question or the model has nothing to do with tools.
    for code in ["invalid_prompt", "model_not_found", "request_too_large"] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let refused = then(move |_| Err(Failure { fate: Fate::Rejected, ..Failure::new(Reason::Failed, code) }));
        let asked = world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), refused]);
        assert_eq!((asked.outcome.code.as_deref(), asked.outcome.requests), (Some(code), 4));
    }
}

/// Searching again and again for what is not there brings nothing. Reading something once more in a new window does.
#[test]
fn a_search_that_finds_nothing_is_no_step() {
    let search = |id, words: &'static str| {
        calls(id, RECALL.name, json!({"first": null, "last": null, "skip": null, "words": words}))
    };
    let mut world = World::new(NARROW);
    world.fill(5, 6_000);
    world.crowd();
    let asked =
        world.ask(PROBLEM, true, vec![search("l1", "zebra"), search("l2", "yak"), search("l3", "gnu"), settle("Yes.")]);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, ".....w"), "{:?}", asked.events);

    // Neither does reading on after the end of an item.
    let mut world = World::new(NARROW);
    world.fill(5, 6_000);
    world.crowd();
    let beyond = |id, skip| calls(id, RECALL.name, json!({"first": 2, "last": 2, "skip": skip, "words": null}));
    let far = vec![beyond("l1", 7_000), beyond("l2", 8_000), beyond("l3", 9_000), settle("Yes.")];
    assert_eq!(world.ask(PROBLEM, true, far).outcome.reason, Reason::Answered);
    assert_eq!(withheld(&world), ".....w");

    // The second time it is no more than a note, unless a new window has begun in between.
    let look = |id| calls(id, RECALL.name, json!({"first": 2, "last": 2, "skip": null, "words": null}));
    for (rolls, expected) in [(false, ".......w"), (true, "........")] {
        let mut world = World::new(NARROW);
        world.fill(5, 6_000);
        world.crowd();
        let last = then(move |live| {
            let calls = vec![call("n2", NOTE.name, json!({"text": "Plan n2."}))];
            Ok(if rolls { crowded(live, "", calls) } else { sample(live, "", calls) })
        });
        let first = say("It holds for products of local rings. ".repeat(200));
        let asked = world.ask(PROBLEM, true, vec![first, look("l1"), note("n1"), last, look("l2"), settle("Yes.")]);
        assert_eq!(withheld(&world), expected, "{:?}", asked.events);
        let windows = asked.events.iter().filter(|event| event.starts_with("rolled")).count();
        assert_eq!(windows, 1 + usize::from(rolls), "{:?}", asked.events);
    }
}

/// Reports that nobody can read are no work either.
#[test]
fn reports_without_a_meaning_do_not_use_up_a_run() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    let odd = |id| calls(id, REPORT.name, json!({"status": "thinking"}));
    let asked = world.ask(PROBLEM, true, vec![odd("r1"), note("n1"), odd("r2"), say("It holds."), settle("Yes.")]);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "...w."));
}

/// Tools that were offered once stay there. An ordinary question afterwards cannot get stuck in notes either.
#[test]
fn an_ordinary_question_is_not_lost_in_notes() {
    let mut world = World::new(Room { tools: true, ..Room::default() });
    world.ask(PROBLEM, true, vec![settle("Yes.")]);
    let asked = world.ask("Why?", false, vec![note("n1"), note("n2"), note("n3"), say("Because N is nil.")]);
    assert_eq!((asked.outcome.reason, withheld(&world).as_str()), (Reason::Answered, "....w"));
    let remark = then(|live| {
        let notes = call("n9", NOTE.name, json!({"text": "The user asks for the reason."}));
        Ok(sample(live, "N is nil.", vec![notes]))
    });
    assert_eq!(world.ask("Why?", false, vec![remark]).outcome.reason, Reason::Answered);
}

const PROBLEM: &str = "Let R be a commutative ring.\nIs every idempotent of R/N the image of an idempotent of R?";
const OBJECTION: &str = "Counterexample to step 3: take R = Z/12.";

/// The question is item 42 or so, and what the user adds while its first request runs comes after it.
fn objected(world: &mut World, rest: Vec<Reply>) -> Asked {
    world.fill(41, 1_200);
    let mut replies = vec![then(|live| {
        live.add(OBJECTION);
        Ok(sample(live, "", vec![call("c1", "check", json!("bad"))]))
    })];
    replies.extend(rest);
    world.ask(PROBLEM, true, replies)
}

fn number_of(world: &World, text: &str) -> u64 {
    let found = world.look().query_row("SELECT min(number) FROM item WHERE body = ?1", [text], |row| row.get(0));
    found.map(i64::unsigned_abs).unwrap()
}

/// What a request has to contain for as long as nobody has dealt with the objection.
fn holds_it(live: &Live<'_>) {
    let questions: Vec<_> =
        live.items.iter().filter(|item| matches!(item, Item::User(text) if text == PROBLEM)).collect();
    let objections = live.items.iter().filter(|item| matches!(item, Item::User(text) if text == OBJECTION)).count();
    assert_eq!((questions.len(), objections), (1, 1), "{}", live.text());
}

fn unsent() -> Reply {
    then(|_| Err(Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") }))
}

fn crowded(live: &Live<'_>, text: &str, calls: Vec<Call>) -> Sample {
    let usage = Some(Usage { input: 19_850, output: 100, ..Usage::default() });
    Sample { usage, ..sample(live, text, calls) }
}

#[test]
fn an_objection_outlives_two_windows_and_a_restart() {
    let mut world = World::new(NARROW);
    let asked = objected(
        &mut world,
        vec![
            then(|live| {
                holds_it(live);
                Ok(crowded(live, "Step 3 is fine, I think. ".repeat(100).as_str(), Vec::new()))
            }),
            // The first new window, and then the connection is gone.
            then(|live| {
                holds_it(live);
                assert!(live.text().contains("Nobody has dealt with it yet"));
                Err(Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") })
            }),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.is_open, asked.outcome.unaddressed), (Reason::Paused, true, 1));
    let item = number_of(&world, OBJECTION);
    assert!(asked.events.iter().any(|event| event.starts_with("rolled ")), "{:?}", asked.events);

    let asked = world.resume(vec![
        then(|live| {
            holds_it(live);
            Ok(crowded(live, "Still fine. ".repeat(300).as_str(), Vec::new()))
        }),
        // The second one in a row. The model says that it is done, and has forgotten what was added.
        then(|live| {
            holds_it(live);
            assert!(live.text().contains("Nobody has dealt with it yet"));
            let done = json!({"status": "complete", "addressed": []});
            Ok(sample(live, "It is true.", vec![call("r1", REPORT.name, done)]))
        }),
        then(move |live| {
            let Some(Item::Result { output, failed: true, .. }) = live.items.last() else { panic!() };
            assert!(output.contains(&format!("item {item} ")), "{output}");
            let addressed = json!([{"item": item, "how": "Z/12 has the idempotents 0, 1, 4 and 9, so step 3 holds."}]);
            let done = json!({"status": "complete", "addressed": addressed});
            Ok(sample(live, "It is true, also for Z/12.", vec![call("r2", REPORT.name, done)]))
        }),
    ]);
    assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Answered, 0));
    assert!(asked.events.contains(&format!("addressed {item}")), "{:?}", asked.events);
    assert_eq!(world.number("SELECT open = '[]' FROM conversation"), 1);
    // It is in the history once as the user has said it, and the new windows repeat it word for word.
    let copies = world.look().query_row("SELECT count(*) FROM item WHERE body = ?1", [OBJECTION], |row| row.get(0));
    assert_eq!(copies, Ok(3));
}

#[test]
fn a_changed_hypothesis_takes_the_evidence_with_it() {
    let mut world = World::new(NARROW);
    let changed = "R need not be commutative.";
    world.fill(41, 1_200);
    let asked = world.ask(
        PROBLEM,
        true,
        vec![
            calls("c1", "check", json!("good")),
            then(move |live| {
                live.add(changed);
                // This comes too late: it answers the question as it was.
                let done = json!({"status": "complete", "addressed": []});
                Ok(sample(live, "Yes, by ev-good.", vec![call("r1", REPORT.name, done)]))
            }),
            then(move |live| {
                assert!(live.text().contains(changed));
                Ok(crowded(live, "Let me see.", Vec::new()))
            }),
            then(move |live| {
                let text = live.text();
                let old = "What checks had found before the user changed the question";
                assert!(text.contains(old) && text.contains("accepted, evidence ev-good"), "{text}");
                assert!(!text.contains("about the question as it is now\n"), "{text}");
                // The evidence is still there to read, but it supports nothing any more.
                let item =
                    1 + text.rsplit_once("It is item ").unwrap().1.split('.').next().unwrap().parse::<u64>().unwrap();
                let done =
                    json!({"status": "complete", "addressed": [{"item": item - 1, "how": "The proof never uses it."}]});
                Ok(sample(live, "Yes, by ev-good.", vec![call("r2", REPORT.name, done)]))
            }),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.evidence), (Reason::Answered, None));
    // The same check counts once it has run for the question as it is now.
    assert_eq!(world.checker.0.load(Ordering::SeqCst), 1);
}

#[test]
fn an_objection_outlives_whoever_stops_or_loses_its_question() {
    for is_lost in [false, true] {
        let mut world = World::new(NARROW);
        let asked = objected(
            &mut world,
            vec![then(move |live| {
                holds_it(live);
                if is_lost {
                    return Err(Failure::new(Reason::Interrupted, "connection_lost"));
                }
                live.stop();
                Ok(sample(live, "Nobody hears this.", Vec::new()))
            })],
        );
        let reason = if is_lost { Reason::Interrupted } else { Reason::Stopped };
        assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (reason, 1));
        let item = number_of(&world, OBJECTION);
        for _ in 0..2 {
            world.crowd();
            world.look().execute("UPDATE conversation SET tokens = 30000", []).unwrap();
            let asked = world.ask(
                "What were we doing?",
                false,
                vec![then(move |live| {
                    let text = live.text();
                    let open = "What the user added to earlier questions and nobody has dealt with";
                    assert!(text.contains(open) && text.contains(&format!("- item {item}: {OBJECTION}")), "{text}");
                    Ok(sample(live, &"Idempotents. ".repeat(1_000), Vec::new()))
                })],
            );
            assert_eq!(asked.outcome.reason, Reason::Answered);
        }
    }
}

#[test]
fn an_ordinary_answer_covers_what_was_added_to_its_question() {
    let mut world = World::new(NARROW);
    let asked = world.ask(
        "Is it true?",
        false,
        vec![
            then(|live| {
                live.add("For n = 2 only.");
                Ok(sample(live, "Yes.", Vec::new()))
            }),
            say("Yes, for n = 2."),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Answered, 0));
    assert_eq!(world.number("SELECT open = '[]' FROM conversation"), 1);
}

#[test]
fn a_process_can_die_at_every_step_of_a_new_window() {
    /// Keeps this much and then nothing any more.
    struct Mortal(Arc<Recorder>, std::sync::atomic::AtomicI64);
    impl Journal for Mortal {
        fn keep(&self, entry: &Entry<'_>) -> Result<(), Failure> {
            if self.1.fetch_sub(1, Ordering::SeqCst) <= 0 {
                return Err(Failure::new(Reason::Failed, "dead"));
            }
            self.0.keep(entry)
        }
        fn read(&self, first: u64, last: u64) -> Result<Vec<(u64, Item)>, Failure> {
            self.0.read(first, last)
        }
    }
    for life in 0..5 {
        let mut world = World::new(NARROW);
        world.fill(41, 1_200);
        let asked = world.ask(
            PROBLEM,
            true,
            vec![
                then(|live| {
                    live.add(OBJECTION);
                    Ok(crowded(live, "", vec![call("c1", "check", json!("bad"))]))
                }),
                unsent(),
            ],
        );
        assert!(asked.outcome.is_open);
        let before = world.history();

        // Goes on, and dies in between.
        let mut store = world.open();
        let saved = world.saved.clone().unwrap();
        let run = store.unfinished(&saved).unwrap().remove(0);
        let reopened = store.extend(&run, &saved, Some(world.checker.tool()), None, None, &More::default()).unwrap();
        let clock: engine::Clock = Arc::new(std::time::Instant::now);
        let held = store.hold(&saved.id).unwrap();
        let store = Arc::new(Mutex::new(store));
        let recorder = Arc::new(Recorder::new(store, reopened.owned, &held, clock, Arc::default()));
        let control = Arc::new(recorder.control(true, &LIMITS, reopened.amendments));
        let journal = Mortal(recorder.clone(), life.into());
        world.script.replies = VecDeque::from([
            then(|live| Ok(crowded(live, &"Hm. ".repeat(2_000), Vec::new()))),
            then(|live| Ok(crowded(live, &"Hm hm. ".repeat(2_000), Vec::new()))),
            unsent(),
        ]);
        world.script.run = Some((recorder.clone(), control.clone()));
        let (provider, checker) = (&mut world.script as _, Some(&world.checker as _));
        let job = Job { provider, checker, control: &control, journal: Some(&journal) };
        let mut history = reopened.conversation;
        engine::go_on(&mut history, reopened.work, job, &mut |_| {});
        world.script.run = None;
        drop((history, journal, recorder, control, held));

        assert_eq!(world.history()[..before.len()], before);
        world.open().recover(&saved, &world.open().hold(&saved.id).unwrap()).unwrap();
        let open = world.open().unfinished(&saved).unwrap();
        if open.is_empty() {
            // A request was on its way. It is not sent again, and what was added is still there for the next question.
            assert_eq!(world.open().latest(&saved).unwrap().unwrap().code.as_deref(), Some("request_unresolved"));
            world.ask(
                "And now?",
                true,
                vec![then(|live| {
                    assert!(live.text().contains(OBJECTION));
                    Ok(sample(live, "Later.", vec![call("r", REPORT.name, json!({"status": "blocked"}))]))
                })],
            );
        } else {
            let asked = world.resume(vec![then(|live| {
                holds_it(live);
                Ok(sample(live, "Later.", vec![call("r", REPORT.name, json!({"status": "blocked"}))]))
            })]);
            assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Blocked, 1), "life {life}");
        }
    }
}

/// Somebody stops or pauses the run while the history is read.
struct Slow(Arc<Recorder>, Arc<Control>, bool);

impl Journal for Slow {
    fn keep(&self, entry: &Entry<'_>) -> Result<(), Failure> {
        self.0.keep(entry)
    }
    fn read(&self, first: u64, last: u64) -> Result<Vec<(u64, Item)>, Failure> {
        if self.2 {
            self.1.stop()
        } else {
            self.1.pause()
        }
        self.0.read(first, last)
    }
}

/// Asks something else in a conversation whose history is read as slowly as that.
fn interrupted(world: &mut World, stops: bool, replies: Vec<Reply>) -> Outcome {
    let mut store = world.open();
    let saved = world.saved.clone().unwrap();
    let mut history = store.history(&saved, Some(world.checker.tool())).unwrap();
    assert!(history.before() > 0);
    let work = Work::begin(&mut history, PROBLEM.into(), Some(world.checker.tool()), true);
    let question = Question { submission: "late", request: "{}", prompt: PROBLEM, persist: true, limits: LIMITS };
    let (_, _, owned) = store.accept(Place::In(&saved), None, &question, &history, &work).unwrap();
    history.keep();
    let clock: engine::Clock = Arc::new(std::time::Instant::now);
    let held = store.hold(&saved.id).unwrap();
    let recorder = Arc::new(Recorder::new(Arc::new(Mutex::new(store)), owned, &held, clock, Arc::default()));
    let control = Arc::new(recorder.control(true, &LIMITS, Vec::new()));
    let journal = Slow(recorder.clone(), control.clone(), stops);
    (world.script.replies, world.script.run) = (replies.into(), Some((recorder, control.clone())));
    let (provider, checker) = (&mut world.script as _, Some(&world.checker as _));
    let job = Job { provider, checker, control: &control, journal: Some(&journal) };
    let outcome = engine::go_on(&mut history, work, job, &mut |_| {});
    world.script.run = None;
    outcome
}

/// A search that was not finished has not found nothing. It begins again with the run.
#[test]
fn a_search_that_was_interrupted_says_nothing() {
    let mut world = World::new(NARROW);
    world.fill(41, 1_200);
    world.crowd();
    world.ask("Go on.", false, vec![say("It goes on.")]);
    let search =
        calls("l1", RECALL.name, json!({"first": null, "last": null, "skip": null, "words": "answer 1 lorem"}));
    assert_eq!(interrupted(&mut world, false, vec![search]).reason, Reason::Paused);
    let found = then(|live| {
        let Some(Item::Result { output, failed: false, .. }) = live.items.last() else { panic!() };
        assert!(output.contains("[item 3, "), "{output}");
        Ok(sample(live, "Yes.", vec![call("r", REPORT.name, serde_json::from_str(COMPLETE).unwrap())]))
    });
    assert_eq!(world.resume(vec![found]).outcome.reason, Reason::Answered);
}

#[test]
fn stopping_while_a_window_is_put_together_sends_nothing() {
    for stops in [true, false] {
        let mut world = World::new(NARROW);
        world.fill(41, 1_200);
        // An older version has left a conversation that nobody has measured, and that is too long.
        world
            .look()
            .execute("UPDATE item SET body = '[\"' || hex(zeroblob(300000)) || '\"]' WHERE kind = 'model'", [])
            .unwrap();
        world.look().execute("UPDATE conversation SET tokens = 0, counted = 0, window = 0", []).unwrap();
        let sent = world.number("SELECT count(*) FROM dispatch");
        let outcome = interrupted(&mut world, stops, Vec::new());
        assert_eq!(outcome.reason, if stops { Reason::Stopped } else { Reason::Paused });
        assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state <> 'unsent'"), sent);
        if !stops {
            let asked = world.resume(vec![report("Yes.", json!({"status": "complete"}))]);
            assert_eq!(asked.outcome.reason, Reason::Answered);
            assert!(world.last_request().contains("Is every idempotent"));
        }
    }
}

#[test]
fn a_question_that_cannot_fit_waits_with_everything_that_was_added() {
    let mut world = World::new(NARROW);
    let long = format!("Is this true? {}", "x".repeat(400_000));
    let asked = world.ask(&long, true, Vec::new());
    assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Paused, Some("context_full")));
    assert_eq!((asked.outcome.is_open, asked.outcome.requests, world.script.seen.len()), (true, 0, 0));
    // With a model that can read it the same question goes on.
    world.script.room = Room { context: 1_000_000, ..NARROW };
    let asked = world.resume(vec![report("Yes.", json!({"status": "complete"}))]);
    assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Answered, 1));
}

#[test]
fn a_provider_that_counts_otherwise_gets_a_shorter_request_once() {
    let too_long = || {
        then(|_| {
            let failure = Failure::new(Reason::Failed, "context_length_exceeded");
            Err(Failure { fate: Fate::Rejected, ..failure })
        })
    };
    let mut world = World::new(NARROW);
    world.fill(41, 1_200);
    let asked = world.ask(PROBLEM, true, vec![too_long(), report("Yes.", json!({"status": "complete"}))]);
    assert_eq!((asked.outcome.reason, asked.outcome.requests), (Reason::Answered, 2));
    let [.., long, short] = &world.script.sizes[..] else { panic!() };
    assert!(short * 2 < *long, "{long} {short}");

    // If that does not help either, nobody goes on trying.
    let mut world = World::new(NARROW);
    world.fill(41, 1_200);
    let asked = world.ask(PROBLEM, true, vec![too_long(), too_long()]);
    assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Paused, Some("context_full")));
    assert!(asked.outcome.is_open);
}

#[test]
fn a_check_that_has_failed_is_not_run_again_for_the_same_question() {
    let mut world = World::new(NARROW);
    let asked = world.ask(
        "Is it good?",
        true,
        vec![
            calls("c1", "check", json!("bad")),
            calls("c2", "check", json!("bad")),
            then(|live| {
                let Some(Item::Result { output, failed: false, .. }) = live.items.last() else { panic!() };
                assert!(output.starts_with("Not run again."));
                live.add("Look once more.");
                Ok(sample(live, "Not yet.", Vec::new()))
            }),
            // The question has changed, so the same check can mean something else.
            calls("c3", "check", json!("bad")),
            report("No.", json!({"status": "blocked"})),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.checks), (Reason::Blocked, 2));
    assert_eq!(world.checker.0.load(Ordering::SeqCst), 2);
}

#[test]
fn what_a_model_says_about_its_answer_is_not_evidence() {
    for (status, reason, code) in [
        ("complete", Reason::Answered, None),
        ("candidate", Reason::Unverified, Some("candidate")),
        ("partial", Reason::Partial, None),
        ("blocked", Reason::Blocked, Some("reported")),
    ] {
        let mut world = World::new(NARROW);
        let asked = world.ask("Prove it.", true, vec![report("A proof.", json!({"status": status, "addressed": []}))]);
        assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (reason, code), "{status}");
        assert_eq!(asked.outcome.evidence, None);
        let run = world.open().latest(world.saved.as_ref().unwrap()).unwrap().unwrap();
        assert_eq!(lemma::store::reason(run.reason.as_deref().unwrap(), run.code.as_deref()), Some(reason));
    }
    // Not even if it names some: a candidate says itself that this does not cover everything.
    let mut world = World::new(NARROW);
    let asked = world.ask(
        "Prove it.",
        true,
        vec![
            calls("c1", "check", json!("good")),
            report("A proof with ev-good.", json!({"status": "candidate", "addressed": []})),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.evidence), (Reason::Unverified, None));
}

#[test]
fn whoever_permits_something_knows_for_what() {
    type Asked = (Option<Origin>, u64, u32, bool, Option<u32>);
    /// Writes down what it was asked.
    #[derive(Default)]
    struct Careful(Mutex<Vec<Asked>>);
    impl Checker for Careful {
        fn tool(&self) -> Tool {
            Tool { name: "act", about: "Acts.", schema: "{}" }
        }
        fn has_effects(&self) -> bool {
            true
        }
        fn permit(&self, ask: &Ask<'_>) -> Permit {
            assert_eq!(ask.call.name, "act");
            let seen = (ask.origin.clone(), ask.question, ask.revision, ask.grant.persist, ask.grant.requests);
            self.0.lock().unwrap().push(seen);
            Permit::Allow
        }
        fn check(&self, _: &str) -> Checked {
            let (summary, output) = ("done".into(), "done".into());
            Checked { accepted: false, evidence: None, summary, output, failed: false, is_known: false }
        }
    }
    let world = World::new(NARROW);
    let mut store = world.open();
    let mut history = Conversation::default();
    let checker = Careful::default();
    let work = Work::begin(&mut history, "question".into(), Some(checker.tool()), true);
    let question = Question { submission: "s", request: "{}", prompt: "question", persist: true, limits: LIMITS };
    let party = Party {
        payer: ADA.into(),
        auth: None,
        provider: "openai".into(),
        model: "m".into(),
        label: "M".into(),
        traits: None,
    };
    let (id, held) = store.fresh().unwrap();
    let (saved, run, owned) = store.accept(Place::New(&party, &id), None, &question, &history, &work).unwrap();
    history.keep();
    let clock: engine::Clock = Arc::new(std::time::Instant::now);
    let recorder = Arc::new(Recorder::new(Arc::new(Mutex::new(store)), owned, &held, clock, Arc::default()));
    let control = Arc::new(recorder.control(true, &LIMITS, Vec::new()));
    let mut script = Script { room: NARROW, run: Some((recorder.clone(), control.clone())), ..Script::default() };
    script.replies = VecDeque::from([
        calls("c1", "act", json!({})),
        then(|live| {
            live.add("Something else.");
            Ok(sample(live, "Done.", Vec::new()))
        }),
        calls("c2", "act", json!({})),
        report("Done.", json!({"status": "blocked"})),
    ]);
    recorder.work(&mut history, work, (&mut script, Some(&checker)), &control, &mut |_| {});
    let origin = Some(Origin { conversation: saved.id, run: run.id, payer: ADA.into() });
    let seen = checker.0.into_inner().unwrap();
    // Each is asked twice: before it is kept that something begins, and right before it does.
    let of = |revision| (origin.clone(), 5, revision, true, Some(24));
    assert_eq!(seen, [of(0), of(0), of(1), of(1)]);
}

#[test]
fn a_limit_leaves_what_was_found_for_the_next_question() {
    let mut world = World::new(NARROW);
    let limits = Limits { requests: Some(2), ..LIMITS };
    let asked = world.ask_within(
        PROBLEM,
        true,
        limits,
        vec![
            then(|live| Ok(sample(live, "", vec![call("n", NOTE.name, json!({"text": "Lift along N."}))]))),
            calls("c1", "check", json!("good")),
        ],
    );
    assert_eq!(asked.outcome.reason, Reason::Limit(Bound::Requests));
    assert_eq!(world.number("SELECT notes = 'Lift along N.' FROM conversation"), 1);
    let last: String = world
        .look()
        .query_row("SELECT body FROM item WHERE number = ?1", params![world.number_of_items()], |row| row.get(0))
        .unwrap();
    assert_eq!(last, "the check of \"good\": true");
}

/// Whatever ends a question, what the user has said about it is not lost.
#[test]
fn an_addition_that_no_request_contains_stays_open() {
    for way in ["lost", "stopped", "limit", "given up", "killed"] {
        let mut world = World::new(NARROW);
        world.fill(5, 60);
        let limits = Limits { requests: Some(if way == "limit" { 1 } else { 24 }), ..LIMITS };
        let first = then(move |live| {
            live.add(OBJECTION);
            match way {
                "lost" => return Err(Failure::new(Reason::Interrupted, "connection_lost")),
                "stopped" => live.stop(),
                "limit" => {}
                _ => return Err(Failure { fate: Fate::Unsent, ..Failure::new(Reason::Paused, "unreachable") }),
            }
            Ok(sample(live, "Not yet.", vec![call("c1", "check", json!("bad"))]))
        });
        let asked = world.ask_within(PROBLEM, true, limits, vec![first]);
        let saved = world.saved.clone().unwrap();
        if way == "given up" {
            let mut store = world.open();
            let run = store.unfinished(&saved).unwrap().remove(0);
            store.end(&run, &saved, None).unwrap();
        } else if way == "killed" {
            let look = world.look();
            look.execute("UPDATE run SET status = 'active', stopping = 1 WHERE status = 'paused'", []).unwrap();
            world.open().recover(&saved, &world.open().hold(&saved.id).unwrap()).unwrap();
        } else {
            assert_eq!(asked.outcome.unaddressed, 1, "{way}");
        }
        assert_eq!(world.number("SELECT count(*) FROM run WHERE status <> 'finished'"), 0, "{way}");
        let item = number_of(&world, OBJECTION);
        assert_eq!(world.number("SELECT json_extract(open, '$[0]') FROM conversation") as u64, item, "{way}");
        for event in ["\"event\":\"amended\"", "\"unaddressed\":1"] {
            let sql = format!("SELECT count(*) FROM event WHERE body LIKE '%{event}%'");
            assert_eq!(world.number(&sql), 1, "{way}: {event}");
        }
        world.ask("And now?", false, vec![say("Let me see.")]);
        assert_eq!(world.last_request().matches(OBJECTION).count(), 1, "{way}");
    }
}

#[test]
fn a_report_that_comes_too_early_deals_with_nothing() {
    let mut world = World::new(NARROW);
    let addressed = |live: &Live<'_>| {
        let item =
            live.items.iter().position(|item| matches!(item, Item::User(text) if text == OBJECTION)).unwrap() + 1;
        json!({"status": "complete", "addressed": [{"item": item, "how": "It does not apply."}]})
    };
    let asked = world.ask(
        PROBLEM,
        true,
        vec![
            then(|live| {
                live.add(OBJECTION);
                Ok(sample(live, "Yes.", Vec::new()))
            }),
            then(move |live| {
                let calls = vec![call("r1", REPORT.name, addressed(live)), call("c1", "check", json!("bad"))];
                Ok(sample(live, "", calls))
            }),
            report("I give up.", json!({"status": "partial", "addressed": []})),
        ],
    );
    assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Partial, 1));
    assert!(!asked.events.iter().any(|event| event.starts_with("addressed")), "{:?}", asked.events);
}

/// Whoever turns Persist off wants no further attempt. What the model says about this one still counts.
#[test]
fn what_is_open_stays_open_without_persist() {
    for (status, reason, code) in [
        (Some("partial"), Reason::Partial, None),
        (Some("candidate"), Reason::Unverified, Some("candidate")),
        (Some("blocked"), Reason::Blocked, Some("reported")),
        (None, Reason::Answered, None),
    ] {
        let mut world = World::new(NARROW);
        let asked = world.ask(
            PROBLEM,
            true,
            vec![
                then(|live| {
                    live.add(OBJECTION);
                    Ok(sample(live, "Yes.", Vec::new()))
                }),
                then(move |live| {
                    live.run.0.set_persist(&live.run.1, false, &LIMITS);
                    let report = |status| call("r", REPORT.name, json!({"status": status, "addressed": []}));
                    Ok(sample(live, "For Noetherian rings.", status.map(report).into_iter().collect()))
                }),
            ],
        );
        let outcome = asked.outcome;
        assert_eq!((outcome.reason, outcome.code.as_deref(), outcome.unaddressed), (reason, code, 1), "{status:?}");
    }
}

#[test]
fn accepted_evidence_is_never_left_out_of_a_record() {
    let mut world = World::new(NARROW);
    let asked = world.ask(
        PROBLEM,
        true,
        vec![
            calls("c0", "check", json!("good")),
            then(|live| {
                let ids: Vec<String> = (1..=60).map(|number| format!("c{number}")).collect();
                let calls = ids.iter().map(|id| call(id, "check", json!(format!("bad {id}")))).collect();
                Ok(crowded(live, "Let me try all of these. ".repeat(400).as_str(), calls))
            }),
            then(|live| {
                let text = live.text();
                assert!(text.contains("accepted, evidence ev-good: the check of \"good\""), "{text}");
                assert!(
                    text.contains("the check of \"bad c60\"") && !text.contains("rejected: the check of \"bad c1\"")
                );
                assert!(text.contains("21 earlier ones that were rejected are left out"), "{text}");
                Ok(sample(live, "Enough.", vec![call("r", REPORT.name, json!({"status": "partial", "addressed": []}))]))
            }),
        ],
    );
    assert_eq!(asked.outcome.reason, Reason::Partial);
}

/// So much that the beginning of the window is not even loaded. The tool for checks was offered there.
#[test]
fn a_window_whose_beginning_is_missing_loses_no_tool() {
    let mut world = World::new(Room { context: 8_000_000, ..NARROW });
    for number in 1..=5 {
        world.ask(&format!("question {number}"), false, vec![say("lorem ".repeat(170_000))]);
    }
    world.crowd();
    world.ask(
        "Is it so?",
        true,
        vec![calls("c1", "check", json!("good")), report("Yes, see ev-good.", json!({"status": "complete"}))],
    );
    assert_eq!(world.checker.0.load(Ordering::SeqCst), 1);
    assert!(world.script.sizes[5] < 100_000, "{:?}", world.script.sizes);
}

#[test]
fn a_question_that_a_provider_finds_too_long_waits_as_well() {
    let mut world = World::new(NARROW);
    let too_long = || {
        then(|_| {
            let failure = Failure::new(Reason::Failed, "context_length_exceeded");
            Err(Failure { fate: Fate::Rejected, ..failure })
        })
    };
    let asked = world.ask(&"Is this true? ".repeat(2_000), false, vec![too_long()]);
    for asked in [asked, world.resume(vec![too_long()])] {
        assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Paused, Some("context_full")));
        assert!(asked.outcome.is_open);
    }
}

/// The oldest tool for reports could say nothing about additions.
#[test]
fn an_older_report_tool_is_asked_for_nothing_that_it_cannot_say() {
    const OLD: &str = r#"["report","Say how it went.","{\"type\":\"object\"}"]"#;
    let mut world = World::new(NARROW);
    let asked = world.ask(PROBLEM, true, vec![unsent()]);
    assert!(asked.outcome.is_open);
    let look = world.look();
    look.execute("UPDATE item SET body = ?1 WHERE kind = 'offer' AND body LIKE '[\"report\"%'", [OLD]).unwrap();
    let asked = world.resume(vec![
        then(|live| {
            live.add(OBJECTION);
            Ok(sample(live, "Yes.", Vec::new()))
        }),
        then(|live| {
            let text = "Yes, also for Z/12. ".repeat(300);
            Ok(sample(live, &text, vec![call("r", REPORT.name, json!({"status": "complete"}))]))
        }),
    ]);
    assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Answered, 1));
    // A new window brings the current one along.
    world.crowd();
    world.look().execute("UPDATE conversation SET tokens = 30000", []).unwrap();
    world.ask(
        "Go on.",
        true,
        vec![then(|live| {
            let is_current = |item: &&Item| matches!(item, Item::Offer(tool) if tool.schema == REPORT.schema);
            assert_eq!(live.items.iter().filter(is_current).count(), 1);
            Ok(sample(live, "Done.", vec![call("r", REPORT.name, json!({"status": "partial", "addressed": []}))]))
        })],
    );
}

/// Whoever was asked how they deal with an addition has to say so, even if nobody insists on a report any more.
#[test]
fn turning_persist_off_does_not_deal_with_anything() {
    for is_told in [false, true] {
        let mut world = World::new(NARROW);
        let mut replies = vec![
            then(|live| {
                live.add(OBJECTION);
                Ok(sample(live, "Step 3 is fine.", Vec::new()))
            }),
            // The request that contains it has left without Persist.
            then(|live| {
                live.run.0.set_persist(&live.run.1, true, &LIMITS);
                Ok(sample(live, "Let me think.", Vec::new()))
            }),
        ];
        if is_told {
            replies.push(report("Done.", json!({"status": "complete", "addressed": []})));
        }
        replies.push(then(|live| {
            live.run.0.set_persist(&live.run.1, false, &LIMITS);
            Ok(sample(live, "This case is still open.", Vec::new()))
        }));
        let asked = world.ask(PROBLEM, false, replies);
        assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Answered, 1), "told {is_told}");
    }
}

/// Before windows existed, nobody wrote down which item the question was.
#[test]
fn an_older_question_is_not_mistaken_for_what_was_added_to_it() {
    let mut world = World::new(NARROW);
    let asked = world.ask(
        PROBLEM,
        true,
        vec![
            then(|live| {
                live.add(OBJECTION);
                Ok(sample(live, &"Step 3 is fine. ".repeat(300), Vec::new()))
            }),
            unsent(),
        ],
    );
    assert!(asked.outcome.is_open);
    let sql = "UPDATE run SET work = json_remove(work, '$.question', '$.added')";
    world.look().execute(sql, []).unwrap();
    world.crowd();
    world.look().execute("UPDATE conversation SET tokens = 30000, open = '[]'", []).unwrap();
    let asked = world.resume(vec![then(|live| {
        holds_it(live);
        assert!(live.text().contains("Nobody has dealt with it yet"));
        Ok(sample(live, "Later.", vec![call("r", REPORT.name, json!({"status": "partial", "addressed": []}))]))
    })]);
    assert_eq!((asked.outcome.reason, asked.outcome.unaddressed), (Reason::Partial, 1));
}

/// Numbers that make no sense would switch the bound off, or block everything from then on.
#[test]
fn a_count_that_cannot_be_true_does_not_count() {
    for odd in [0, 1 << 50] {
        let mut world = World::new(NARROW);
        for _ in 0..12 {
            let asked = world.ask(
                &"Tell me more. ".repeat(100),
                false,
                vec![then(move |live| {
                    let usage = Some(Usage { input: odd, output: 0, ..Usage::default() });
                    Ok(Sample { usage, ..sample(live, &"lorem ipsum ".repeat(400), Vec::new()) })
                })],
            );
            assert_eq!(asked.outcome.reason, Reason::Answered, "{odd}");
        }
        assert!(world.script.sizes.iter().all(|size| *size < 40_000), "{odd}: {:?}", world.script.sizes);
    }
}

/// A question that barely fits must not begin a new window for every few words.
#[test]
fn a_long_question_keeps_its_window() {
    let mut world = World::new(NARROW);
    world.checker.1 = 1_500;
    let long = "Is this true? ".repeat(1_300);
    let mut replies: Vec<Reply> = (0..6)
        .map(|number| {
            let id: &'static str = format!("c{number}").leak();
            then(move |live| {
                let calls = vec![call(id, "check", json!(format!("bad {number}")))];
                let usage = Some(Usage { input: 19_950, output: 10, ..Usage::default() });
                Ok(Sample { usage, ..sample(live, "", calls) })
            })
        })
        .collect();
    replies.push(report("No.", json!({"status": "partial", "addressed": []})));
    let asked = world.ask(&long, true, replies);
    let rolled = asked.events.iter().filter(|event| event.starts_with("rolled")).count();
    assert_eq!(asked.outcome.reason, Reason::Partial);
    assert!(rolled <= 2, "{:?}", asked.events);
}

/// Where the question takes most of the room, a few pages are not worth a new window. A quarter of the usual size is.
#[test]
fn a_new_window_has_to_leave_out_something_worth_it() {
    let room = Room { context: 300_000, output: 32_000, base: 1_000, tools: true };
    let task =
        Task { question: 1, added: &[], findings: &[], persist: true, changes: false, served: &[], is_halfway: false };
    for (rest, expected) in [(12_000, false), (50_000, true)] {
        let mut conversation = Conversation::default();
        conversation.items.push(Item::User("x".repeat(240_000)));
        conversation.items.push(Item::User("y".repeat(rest)));
        assert_eq!(context::is_full(&conversation, &task, 0, &room, false), expected, "{rest}");
    }
}

#[test]
fn what_is_open_cannot_crowd_out_everything_else() {
    let mut world = World::new(NARROW);
    world.ask("First.", false, vec![say("Yes. ".repeat(1_500))]);
    let objections: Vec<String> = (0..30).map(|number| format!("Objection {number}. {}", "x".repeat(2_500))).collect();
    let look = world.look();
    for (at, text) in objections.iter().enumerate() {
        let values = params![at as i64 + 4, text];
        look.execute("INSERT INTO item (conversation, number, kind, body) VALUES (1, ?1, 'user', ?2)", values).unwrap();
    }
    let open: Vec<i64> = (4..34).collect();
    look.execute("UPDATE conversation SET items = 33, open = ?1", [json!(open).to_string()]).unwrap();
    world.crowd();
    world.look().execute("UPDATE conversation SET tokens = 30000", []).unwrap();
    world.ask(
        "And now?",
        false,
        vec![then(|live| {
            let text = live.text();
            assert!(text.contains("- item 33: Objection 29.") && text.contains("Nobody has dealt with item 4 either"));
            assert!(text.contains("item 5"), "each has at least its number");
            Ok(sample(live, "I see.", Vec::new()))
        })],
    );
    assert!(*world.script.sizes.last().unwrap() < 40_000, "{:?}", world.script.sizes);
}

// From here on: what is left once a run has ended without an answer, and how somebody goes on with it.

const FIRST: &str = "First: the case n = 1 holds, because both sides are 1.";
const SECOND: &str = "Second: suppose it holds for n. Then it holds for n + 1 unless n is even.";

fn failing(fate: Fate, reason: Reason, code: &'static str) -> Reply {
    then(move |_| Err(Failure { fate, ..Failure::new(reason, code) }))
}

/// A provider that finds the request itself wrong after it has begun to answer.
fn found_wrong(fate: Fate, code: &'static str, parameter: Option<&'static str>) -> Reply {
    then(move |_| {
        let kind = Some("invalid_request_error");
        let naming = if code == "unknown" { Naming::Unfamiliar } else { Naming::Known };
        let parameter = parameter.map(Into::into);
        let told = Told { event: Some("error"), code: naming, kind, parameter, cause: None };
        Err(Failure { fate, told: Some(Box::new(told)), ..Failure::new(Reason::Failed, code) })
    })
}

fn lost() -> Reply {
    failing(Fate::Unknown, Reason::Interrupted, "connection_lost")
}

fn complete(text: &'static str) -> Reply {
    report(text, json!({"status": "complete", "addressed": []}))
}

#[test]
fn work_outlives_whatever_ends_a_run() {
    type Ending = (&'static str, fn() -> Vec<Reply>, bool);
    let endings: Vec<Ending> = vec![
        ("an error of the provider", || vec![failing(Fate::Ended, Reason::Failed, "unknown")], true),
        ("an invalid request", || vec![found_wrong(Fate::Ended, "unknown", None)], false),
        ("a lost connection", || vec![lost()], true),
        ("no time left", || vec![failing(Fate::Unknown, Reason::Limit(Bound::Time), "time")], true),
        ("a cut reply", || vec![failing(Fate::Ended, Reason::Incomplete, "max_output_tokens")], true),
        ("no credit left", || vec![failing(Fate::Ended, Reason::Paused, "insufficient_quota")], true),
        ("a key that is not valid any more", || vec![failing(Fate::Rejected, Reason::Paused, "http_401")], true),
        ("an overloaded provider", || vec![failing(Fate::Unknown, Reason::Failed, "server_is_overloaded")], true),
        ("a gateway", || vec![failing(Fate::Unknown, Reason::Failed, "http_503")], true),
        ("a request that is wrong", || vec![failing(Fate::Rejected, Reason::Failed, "http_400")], false),
        ("a policy", || vec![failing(Fate::Ended, Reason::Failed, "cyber_policy")], false),
        ("a policy for this account", || vec![failing(Fate::Rejected, Reason::Paused, "cyber_policy")], false),
        ("a model that does not exist", || vec![found_wrong(Fate::Rejected, "model_not_found", None)], false),
        ("notes without end", || vec![note("n1"), note("n2"), note("n3"), note("n4"), note("n5")], false),
        (
            "a stop",
            || {
                vec![then(|live| {
                    live.stop();
                    Err(Failure::new(Reason::Stopped, "stopped"))
                })]
            },
            false,
        ),
    ];
    for (case, ending, is_open) in endings {
        for recovers in [true, false] {
            let mut world = World { recovers, ..World::new(NARROW) };
            let mut replies = vec![say(FIRST), say(SECOND)];
            replies.extend(ending());
            let outcome = world.ask(PROBLEM, true, replies).outcome;
            let draft = outcome.draft.map(|draft| (draft.attempt, draft.is_whole));
            assert_eq!(draft, Some((2, true)), "{case}");
            // Whoever comes next finds it as it was shown, and nobody is asked for that.
            let sent = world.script.seen.len();
            assert_eq!(world.draft(), Some((2, true, SECOND.into())), "{case}");
            assert_eq!(world.script.seen.len(), sent);
            // Only the account could wait before.
            let waits = is_open && recovers || case.starts_with("a key");
            assert_eq!(outcome.is_open, waits, "{case}, {recovers}");
        }
    }
}

#[test]
fn only_work_that_was_finished_and_shown_is_kept() {
    let long = "The sum telescopes, and each of its terms is at most one. ".repeat(9);
    let working = long.clone();
    let cut_short = then(|_| Err(Failure { fate: Fate::Unknown, ..Failure::new(Reason::Interrupted, "stream_ended") }));
    // Notes are for the model, and a remark next to them is about them.
    let mut world = World::recovering();
    world.ask(
        PROBLEM,
        true,
        vec![
            note("n1"),
            then(|live| {
                Ok(sample(live, "Noted.", vec![call("n2", NOTE.name, json!({"text": "The case n = 1 is easy."}))]))
            }),
            cut_short,
        ],
    );
    assert_eq!(world.draft(), None);
    // Work next to a call is worth something while there is nothing better, and says that it is not finished.
    let mut world = World::recovering();
    let next_to_a_check = then(move |live| {
        let reply = sample(live, &working, vec![call("c1", "check", json!("bad"))]);
        Ok(Sample { text: String::new(), remarks: working.len(), ..reply })
    });
    let outcome = world.ask(PROBLEM, true, vec![next_to_a_check, lost()]).outcome;
    assert_eq!(outcome.draft.map(|draft| (draft.attempt, draft.is_whole)), Some((1, false)));
    let (_, _, text) = world.draft().unwrap();
    assert_eq!(text, long);
    // Later remarks do not take the place of a finished attempt, and neither does a reply without a word.
    let remark = "It could also be done by induction on the degree, which I try now. ".repeat(9);
    let working = then(move |live| {
        let reply = sample(live, &remark, vec![call("c2", "check", json!("bad"))]);
        Ok(Sample { text: String::new(), remarks: remark.len(), ..reply })
    });
    let outcome = world.resume(vec![say(SECOND), working, note("n3"), lost()]).outcome;
    assert_eq!(outcome.draft.map(|draft| (draft.attempt, draft.is_whole)), Some((1, true)));
    assert_eq!(world.draft(), Some((1, true, format!("{long}\n\n{SECOND}"))));
}

#[test]
fn an_answer_is_not_provisional() {
    for (reply, reason) in [
        (complete("It holds for every n."), Reason::Answered),
        (report("It holds for odd n.", json!({"status": "partial", "addressed": []})), Reason::Partial),
        (report("It holds, I think.", json!({"status": "candidate", "addressed": []})), Reason::Unverified),
        (report("I need the paper.", json!({"status": "blocked", "addressed": []})), Reason::Blocked),
    ] {
        let mut world = World::recovering();
        let outcome = world.ask(PROBLEM, true, vec![say(FIRST), reply]).outcome;
        assert_eq!((outcome.reason, outcome.draft, world.draft()), (reason, None, None));
    }
    // What was found for an earlier question stays there after something else was asked.
    let mut world = World::recovering();
    world.ask(PROBLEM, true, vec![say(FIRST), lost()]);
    let mut store = world.open();
    let saved = world.saved.clone().unwrap();
    let run = store.unfinished(&saved).unwrap().remove(0);
    store.lapse(&run, &saved).unwrap();
    drop(store);
    world.ask("What is 1 + 1?", false, vec![say("2")]);
    assert_eq!(world.draft(), Some((1, true, FIRST.into())));
    let ended: String =
        world.look().query_row("SELECT reason || code FROM run ORDER BY key LIMIT 1", [], |row| row.get(0)).unwrap();
    assert_eq!(ended, "interruptedconnection_lost", "nobody has stopped it");
}

#[test]
fn going_on_is_another_request_that_repeats_no_work() {
    let mut world = World::recovering();
    let good = || calls("c1", "check", json!("good"));
    let first = world.ask(PROBLEM, true, vec![good(), say(FIRST), lost()]).outcome;
    assert_eq!((first.reason, first.is_open, first.requests, first.checks), (Reason::Interrupted, true, 3, 1));
    let before = (world.history(), world.script.seen[2].clone());
    let answer = complete("It holds for every n, see ev-good.");
    let second = world.resume(vec![answer]).outcome;
    assert_eq!((second.reason, second.requests, second.checks, second.attempts), (Reason::Supported, 4, 1, 2));
    assert_eq!(world.checker.0.load(Ordering::SeqCst), 1, "what was checked is not checked again");
    // It contains all that the lost one did, and says that nothing has come of that.
    let request = world.script.seen.last().unwrap();
    assert_eq!(request[..before.1.len()], before.1);
    assert_eq!(request.len(), before.1.len() + 1);
    assert!(request.last().unwrap().contains(&CUT_OFF[..60]), "{:?}", request.last());
    assert_eq!(world.history()[..before.0.len()], before.0);
    // The lost one stays what it was. Nobody has sent it again, and nobody has found out what it cost.
    let states: String = world
        .look()
        .query_row(
            "SELECT group_concat(number || state, ' ') FROM (SELECT * FROM dispatch ORDER BY number)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(states, "1answered 2answered 3unknown 4answered");
}

/// Whoever comes next cannot know whether the provider has declined to work on this. So it is over, and asking anything
/// else is up to a person.
#[test]
fn a_process_that_dies_over_a_request_ends_the_question() {
    for recovers in [true, false] {
        let mut world = World { recovers, ..World::new(NARROW) };
        let dies = then(|_| panic!("the process is gone"));
        let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            world.ask(PROBLEM, true, vec![say(FIRST), say(SECOND), dies]);
        }));
        assert!(died.is_err());
        assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'sent'"), 1);
        world.saved = Some(world.open().list(None, None, 1).unwrap().remove(0));
        world.is_over("interrupted", Some("request_unresolved"));
        assert_eq!(world.draft(), Some((2, true, SECOND.into())));
        assert_eq!(world.script.seen.len(), 3, "nothing is sent before somebody asks for it");
        assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'unknown'"), 1);
        // The next question knows what was found out, and the lost request stays what it was.
        assert_eq!(world.ask("Go on.", true, vec![complete("It holds.")]).outcome.reason, Reason::Answered);
        assert!(world.last_request().contains(FIRST) && world.last_request().contains(SECOND));
        assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'unknown'"), 1);
    }
}

/// The store can break at the worst moment: when a request has come back and before anybody has written that down.
#[test]
fn an_end_that_could_not_be_saved_is_still_the_end() {
    type Ending = (&'static str, fn() -> Vec<Reply>, &'static str);
    let endings: Vec<Ending> = vec![
        ("a refusal", || vec![then(|live| Ok(Sample { refused: true, ..sample(live, "No.", Vec::new()) }))], "refused"),
        ("a policy", || vec![failing(Fate::Ended, Reason::Failed, "cyber_policy")], "failed"),
        ("a policy for this account", || vec![failing(Fate::Rejected, Reason::Paused, "cyber_policy")], "failed"),
        ("a wrong request", || vec![failing(Fate::Rejected, Reason::Failed, "http_400")], "failed"),
        // Nobody has come to counting the last note.
        ("no progress", || vec![note("n1"), note("n2"), note("n3"), note("n4"), note("n5")], "paused"),
        (
            "a stop",
            || {
                vec![then(|live| {
                    live.stop();
                    Err(Failure::new(Reason::Stopped, "stopped"))
                })]
            },
            "stopped",
        ),
        // This one could have gone on. But then somebody would have to know.
        ("a lost connection", || vec![lost()], "interrupted"),
    ];
    for (case, ending, reason) in endings {
        for recovers in [true, false] {
            let mut world = World { recovers, ..World::new(NARROW) };
            let mut replies = vec![say(FIRST), say(SECOND)];
            replies.extend(ending());
            let last = replies.pop().unwrap();
            let path = world.scratch.path().join("home/cli/conversations.db");
            replies.push(then(move |live| {
                let broken = ["run", "dispatch", "item"].map(|table| {
                    let event = if table == "item" { "INSERT" } else { "UPDATE" };
                    format!(
                        "CREATE TRIGGER broken_{table} BEFORE {event} ON {table} BEGIN SELECT RAISE(ABORT, ''); END;"
                    )
                });
                Connection::open(path).unwrap().execute_batch(&broken.concat()).unwrap();
                last(live)
            }));
            let outcome = world.ask(PROBLEM, true, replies).outcome;
            assert!(outcome.is_lost && !outcome.is_open, "{case}: {outcome:?}");
            assert_eq!(lemma::store::word(outcome.reason), reason, "{case}");
            let sent = world.script.seen.len();
            let mend = "DROP TRIGGER broken_run; DROP TRIGGER broken_dispatch; DROP TRIGGER broken_item";
            world.look().execute_batch(mend).unwrap();
            match case {
                "a stop" => world.is_over("stopped", None),
                _ => world.is_over("interrupted", Some("request_unresolved")),
            }
            assert_eq!(world.number("SELECT count(*) FROM dispatch WHERE state = 'sent'"), 0, "{case}");
            assert_eq!(world.number("SELECT count(*) FROM dispatch"), sent as i64, "{case}");
            assert_eq!((world.draft(), world.script.seen.len()), (Some((2, true, SECOND.into())), sent), "{case}");
        }
    }
}

/// The last note was saved, but not that it was one too many. Whoever goes on comes to the same end and asks nobody.
#[test]
fn an_end_that_follows_from_what_is_saved_needs_no_request() {
    let mut world = World::recovering();
    let (path, last) = (world.scratch.path().join("home/cli/conversations.db"), note("n5"));
    let breaks = then(move |live| {
        let broken = "CREATE TRIGGER broken BEFORE UPDATE OF status ON run WHEN new.status = 'finished' \
            BEGIN SELECT RAISE(ABORT, ''); END";
        Connection::open(path).unwrap().execute_batch(broken).unwrap();
        last(live)
    });
    let outcome = world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), note("n4"), breaks]).outcome;
    assert_eq!((outcome.reason, outcome.is_lost, outcome.is_open), (Reason::Blocked, true, false));
    world.look().execute_batch("DROP TRIGGER broken").unwrap();
    let again = world.extend(&More { requests: Some(Count::Of(5)), ..More::default() }, Vec::new()).outcome;
    assert_eq!((again.reason, again.is_lost, again.requests), (Reason::Blocked, false, 5));
    assert_eq!(world.script.seen.len(), 5);
    world.is_over("blocked", Some("no_progress"));
}

/// Whatever is wrong with a history would be wrong again. The next request begins with a record instead.
#[test]
fn a_history_that_a_provider_finds_wrong_is_left_behind() {
    for (fate, code, parameter) in [
        (Fate::Ended, "invalid_encrypted_content", None),
        (Fate::Rejected, "invalid_encrypted_content", Some("input[3].encrypted_content")),
    ] {
        let mut world = World::recovering();
        let wrong = found_wrong(fate, code, parameter);
        let first = world.ask(PROBLEM, true, vec![say(FIRST), say(SECOND), wrong]).outcome;
        assert_eq!((first.reason, first.is_open), (Reason::Failed, true), "{code}");
        let asked = world.resume(vec![then(|live| {
            let replies = live.items.iter().filter(|item| matches!(item, Item::Model(_))).count();
            assert_eq!(replies, 0, "nothing of it goes back as it was");
            let text = live.text();
            assert!(text.contains(FIRST) && text.contains(SECOND) && text.contains(PROBLEM), "{text}");
            Err(Failure { fate: Fate::Unknown, ..Failure::new(Reason::Interrupted, "connection_lost") })
        })]);
        assert!(asked.events.iter().any(|event| event.starts_with("rolled")), "{:?}", asked.events);
        // Once is enough for that.
        let asked = world.resume(vec![say(FIRST), complete("It holds.")]);
        assert_eq!(asked.outcome.reason, Reason::Answered);
        assert!(!asked.events.iter().any(|event| event.starts_with("rolled")), "{:?}", asked.events);
    }
    // Something else is wrong, or there is nothing to leave behind. The same request would only be turned away again.
    for (before, code) in [(vec![say(FIRST)], "invalid_value"), (vec![], "invalid_encrypted_content")] {
        let mut world = World::recovering();
        let mut replies = before;
        replies.push(found_wrong(Fate::Rejected, code, Some("input[3].content")));
        assert!(!world.ask(PROBLEM, true, replies).outcome.is_open, "{code}");
    }
}

/// Whatever field a provider names next to a policy: it does not want to work on this. A new record of the same question
/// would only be a way around that.
#[test]
fn a_policy_is_never_answered_with_a_new_record() {
    let codes = ["invalid_prompt", "bio_policy", "cyber_policy", "content_policy_violation", "inference_hook_denied"];
    for code in codes.into_iter().chain(["misalignment_policy_violation"]) {
        for (fate, parameter) in [
            (Fate::Ended, Some("input")),
            (Fate::Ended, Some("input[3]")),
            (Fate::Rejected, Some("input[3].encrypted_content")),
            (Fate::Rejected, None),
        ] {
            let mut world = World::recovering();
            let declined = found_wrong(fate, code, parameter);
            let first = world.ask(PROBLEM, true, vec![say(FIRST), say(SECOND), declined]).outcome;
            assert_eq!(
                (first.reason, first.is_open, first.requests),
                (Reason::Failed, false, 3),
                "{code}, {parameter:?}"
            );
            assert_eq!(world.draft(), Some((2, true, SECOND.into())), "what was finished stays");
            // Somebody asks something else. What the model has said goes along as it was, and nothing in its place.
            let asked = world.ask(
                "What is 1 + 1?",
                false,
                vec![then(|live| {
                    assert_eq!(live.items.iter().filter(|item| matches!(item, Item::Model(_))).count(), 2);
                    Ok(sample(live, "2.", Vec::new()))
                })],
            );
            assert!(!asked.events.iter().any(|event| event.starts_with("rolled")), "{code}, {parameter:?}");
        }
    }
}

/// If nobody knows why a request was turned down, nobody knows either whether it may be sent in another form.
#[test]
fn a_request_that_was_turned_down_for_an_unknown_reason_stays_down() {
    for (code, parameter) in [("unknown", None), ("unknown", Some("input")), ("unknown", Some("input[3].content"))] {
        let mut world = World::recovering();
        let wrong = found_wrong(Fate::Ended, code, parameter);
        let first = world.ask(PROBLEM, true, vec![say(FIRST), say(SECOND), wrong]).outcome;
        assert_eq!((first.reason, first.is_open), (Reason::Failed, false), "{code}, {parameter:?}");
        assert_eq!(world.draft(), Some((2, true, SECOND.into())));
    }
}

/// Most errors within a stream do not say of which kind they are, and a 403 can be a policy or a permission.
#[test]
fn a_request_that_is_wrong_is_over_however_a_provider_says_so() {
    let invalid = Some("invalid_request_error");
    let (known, null, unfamiliar) = (Naming::Known, Naming::Null, Naming::Unfamiliar);
    let input = Some("input[2].content");
    for (fate, reason, code, naming, kind, parameter, is_open) in [
        (Fate::Ended, Reason::Failed, "invalid_value", known, None, input, false),
        (Fate::Ended, Reason::Failed, "unsupported_parameter", known, None, Some("tool_choice"), false),
        (Fate::Ended, Reason::Failed, "model_not_found", known, None, None, false),
        (Fate::Ended, Reason::Failed, "invalid_request_error", known, None, None, false),
        (Fate::Ended, Reason::Failed, "unknown", null, None, input, false),
        (Fate::Ended, Reason::Failed, "unknown", null, invalid, Some("input[2]"), false),
        (Fate::Rejected, Reason::Failed, "http_400", null, invalid, Some("input[2]"), false),
        (Fate::Rejected, Reason::Failed, "http_400", Naming::Missing, None, None, false),
        (Fate::Rejected, Reason::Paused, "forbidden", unfamiliar, invalid, None, false),
        (Fate::Rejected, Reason::Paused, "http_403", Naming::Missing, None, None, false),
        (Fate::Rejected, Reason::Paused, "invalid_value", known, invalid, None, false),
        (Fate::Rejected, Reason::Paused, "subscription_sharing_route_not_supported", known, None, None, false),
        // Something is in the way that has nothing to do with the request.
        (Fate::Ended, Reason::Failed, "unknown", null, None, None, true),
        (Fate::Ended, Reason::Failed, "server_error", known, Some("server_error"), None, true),
        (Fate::Ended, Reason::Failed, "unknown", null, Some("server_error"), input, true),
        (Fate::Ended, Reason::Failed, "server_is_overloaded", known, None, None, true),
        (Fate::Ended, Reason::Failed, "overloaded_error", known, None, None, true),
        (Fate::Ended, Reason::Failed, "policy_capacity_unavailable", known, None, None, true),
        (Fate::Rejected, Reason::Paused, "invalid_api_key", known, invalid, None, true),
        (Fate::Rejected, Reason::Paused, "http_401", unfamiliar, invalid, None, true),
        (Fate::Rejected, Reason::Paused, "http_429", unfamiliar, None, None, true),
        (Fate::Rejected, Reason::Paused, "chatpass_v2_scope_not_authorized", known, None, None, true),
    ] {
        for recovers in [true, false] {
            let mut world = if recovers { World::recovering() } else { World::new(Room::default()) };
            let wrong = then(move |_| {
                let told = Told { event: None, code: naming, kind, parameter: parameter.map(Into::into), cause: None };
                Err(Failure { fate, told: Some(Box::new(told)), ..Failure::new(reason, code) })
            });
            let first = world.ask(PROBLEM, true, vec![say(FIRST), say(SECOND), wrong]).outcome;
            // Without a way to go on after a failure, only what was turned away for now can wait.
            let is_open = is_open && (recovers || reason == Reason::Paused);
            let reason = if is_open { reason } else { Reason::Failed };
            assert_eq!((first.reason, first.is_open), (reason, is_open), "{code}, {naming:?}, {parameter:?}");
            assert_eq!(world.draft(), Some((2, true, SECOND.into())), "what was finished stays");
        }
    }
}

/// It names the setting, but that is not what it has against the request, or nobody can tell.
#[test]
fn a_policy_that_names_the_setting_is_not_asked_without_it() {
    for (code, naming, cause) in [
        ("invalid_prompt", Naming::Known, None),
        ("cyber_policy", Naming::Known, None),
        ("http_400", Naming::Unfamiliar, None),
        ("http_400", Naming::Null, Some(Cause::Unknown)),
        ("http_400", Naming::Null, Some(Cause::Policy)),
    ] {
        let mut world = World::new(Room { tools: true, ..Room::default() });
        let refused = then(move |_| {
            let (kind, parameter) = (Some("invalid_request_error"), Some("tool_choice".into()));
            let told = Told { event: None, code: naming, kind, parameter, cause };
            let failure = Failure::new(Reason::Failed, code);
            Err(Failure { fate: Fate::Rejected, told: Some(Box::new(told)), ..failure })
        });
        let asked = world.ask(PROBLEM, true, vec![note("n1"), note("n2"), note("n3"), refused]);
        assert_eq!((asked.outcome.code.as_deref(), asked.outcome.requests), (Some(code), 4));
    }
}

/// A provider calls a key that it does not accept an invalid request as well.
#[test]
fn a_key_that_is_turned_away_is_no_fault_of_the_history() {
    let mut world = World::recovering();
    let refused = then(|_| {
        let kind = Some("invalid_request_error");
        let told = Told { event: None, code: Naming::Known, kind, parameter: None, cause: None };
        let failure = Failure::new(Reason::Paused, "invalid_api_key");
        Err(Failure { fate: Fate::Rejected, told: Some(Box::new(told)), ..failure })
    });
    assert!(world.ask(PROBLEM, true, vec![say(FIRST), refused]).outcome.is_open);
    let asked = world.resume(vec![complete("It holds.")]);
    assert_eq!(asked.outcome.reason, Reason::Answered);
    assert!(!asked.events.iter().any(|event| event.starts_with("rolled")), "{:?}", asked.events);
}

/// Whoever asks something else, or the same thing once more, has the same history.
#[test]
fn a_history_that_was_found_wrong_does_not_go_out_with_the_next_question_either() {
    for (ends, prompt) in [("lapse", "What is 1 + 1?"), ("stop", "What is 1 + 1?"), ("lapse", "And for even n?")] {
        let mut world = World::recovering();
        world.ask(PROBLEM, false, vec![say(FIRST)]);
        let wrong = found_wrong(Fate::Rejected, "invalid_encrypted_content", None);
        assert!(world.ask("And for even n?", false, vec![wrong]).outcome.is_open);
        let mut store = world.open();
        let saved = world.saved.clone().unwrap();
        let run = store.unfinished(&saved).unwrap().remove(0);
        if ends == "stop" { store.end(&run, &saved, None) } else { store.lapse(&run, &saved) }.unwrap();
        drop(store);
        // Even if nothing comes of the first try.
        world.ask(prompt, false, vec![failing(Fate::Unsent, Reason::Failed, "unreachable")]);
        let asked = world.resume(vec![then(|live| {
            assert!(!live.items.iter().any(|item| matches!(item, Item::Model(_))), "{}", live.text());
            Ok(sample(live, "2", Vec::new()))
        })]);
        assert_eq!(asked.outcome.reason, Reason::Answered, "{ends}, {prompt}");
        let next = world.ask("What is 2 + 2?", false, vec![say("4")]);
        assert!(!next.events.iter().any(|event| event.starts_with("rolled")), "once is enough: {:?}", next.events);
    }
}

/// A question can be over at that moment for a reason of its own. The history is still wrong.
#[test]
fn what_ends_a_question_does_not_hide_that_its_history_is_wrong() {
    let tariff = Tariff {
        usual: Rates { input: 1, cached: 1, written: 1, output: 10 },
        long: None,
        regional: 100,
        search: SEARCH,
    };
    for ends in ["stopped", "too costly"] {
        let mut world = World::recovering();
        world.script.tariff = Some(tariff);
        world.ask(PROBLEM, false, vec![say(FIRST)]);
        let wrong = then(move |live| {
            if ends == "stopped" {
                live.stop();
            }
            let usage = (ends == "too costly").then(|| Box::new(Usage { input: 90_000_000, ..Usage::default() }));
            let failed = found_wrong(Fate::Ended, "invalid_encrypted_content", None)(live);
            failed.map_err(|failure| Failure { usage, ..failure })
        });
        let limits = Limits { cost: Some(100_000_000), ..LIMITS };
        assert!(!world.ask_within("And for even n?", false, limits, vec![wrong]).outcome.is_open, "{ends}");
        let next = world.ask("What is 1 + 1?", false, vec![say("2")]);
        assert!(next.events.iter().any(|event| event.starts_with("rolled")), "{ends}: {:?}", next.events);
    }
}

#[test]
fn a_first_request_that_is_wrong_does_not_go_out_again() {
    let mut world = World::recovering();
    assert!(!world.ask(PROBLEM, true, vec![found_wrong(Fate::Ended, "unknown", None)]).outcome.is_open);
}

/// Another program can hold on to the file for longer than Lemma waits for it.
#[test]
fn a_step_that_could_not_be_kept_at_once_leaves_the_question_open() {
    let mut world = World::recovering();
    let path = world.scratch.path().join("home/cli/conversations.db");
    // Without words there is only one thing to keep, so it waits once before this lets go.
    let notes = then(move |live| {
        let other = Connection::open(path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(7500));
            drop(other);
        });
        Ok(sample(live, "", vec![call("n1", NOTE.name, json!({"text": "The case n = 1 is easy."}))]))
    });
    let outcome = world.ask(PROBLEM, true, vec![say(FIRST), notes]).outcome;
    let code = outcome.code.as_deref();
    assert_eq!((outcome.reason, code, outcome.is_lost), (Reason::Paused, Some("history_busy"), false));
    assert_eq!((outcome.is_open, world.draft()), (true, Some((1, true, FIRST.into()))));
    assert_eq!(world.resume(vec![complete("It holds.")]).outcome.reason, Reason::Answered);
    assert!(world.last_request().contains("The case n = 1 is easy."), "what was kept late is there");
}

/// Then nothing was on its way, and what is there is worth as much.
#[test]
fn a_process_that_dies_between_requests_says_what_there_is() {
    for recovers in [true, false] {
        let mut world = World { recovers, ..World::new(NARROW) };
        world.ask(PROBLEM, true, vec![say(FIRST), failing(Fate::Unsent, Reason::Failed, "unreachable")]);
        // As if it had not come to pausing.
        world.look().execute("UPDATE run SET status = 'active', reason = NULL, code = NULL", []).unwrap();
        let mut store = world.open();
        let saved = world.saved.clone().unwrap();
        let held = store.hold(&saved.id).unwrap();
        store.recover(&saved, &held).unwrap();
        let last: String = world
            .look()
            .query_row("SELECT body FROM event ORDER BY run DESC, seq DESC LIMIT 1", [], |row| row.get(0))
            .unwrap();
        let last: Value = serde_json::from_str(&last).unwrap();
        assert_eq!((&last["event"], &last["code"]), (&json!("paused"), &json!("interrupted")));
        let provisional = if recovers { json!({"attempt": 1, "complete": true}) } else { Value::Null };
        assert_eq!(last["provisional"], provisional);
    }
}

#[test]
fn a_limit_only_moves_if_somebody_says_how_far() {
    let mut world = World::recovering();
    let limits = Limits { requests: Some(2), ..LIMITS };
    let first = world.ask_within(PROBLEM, true, limits, vec![say(FIRST), say(SECOND)]).outcome;
    assert_eq!((first.reason, first.is_open), (Reason::Limit(Bound::Requests), true));
    // Going on alone changes nothing about it, and costs nothing.
    for _ in 0..3 {
        let again = world.resume(Vec::new()).outcome;
        assert_eq!((again.reason, again.is_open, again.requests), (Reason::Limit(Bound::Requests), true, 2));
    }
    let more = More { requests: Some(Count::Of(1)), ..More::default() };
    let third = world.extend(&more, vec![say("Third: n even is a different case.")]).outcome;
    assert_eq!((third.reason, third.requests, third.attempts), (Reason::Limit(Bound::Requests), 3, 3));
    assert_eq!(world.number("SELECT max_requests FROM run"), 3);

    // The time that has passed is gone, so what is added begins now.
    world.look().execute("UPDATE run SET deadline = seen - 60000", []).unwrap();
    let more = More { requests: Some(Count::Of(5)), ..More::default() };
    assert_eq!(world.extend(&more, Vec::new()).outcome.reason, Reason::Limit(Bound::Time));
    let more = More { time: Some(Duration::from_secs(600)), ..More::default() };
    let blocked = report("Nothing holds.", json!({"status": "blocked", "addressed": []}));
    assert_eq!(world.extend(&more, vec![blocked]).outcome.reason, Reason::Blocked);
    assert_eq!(world.number("SELECT (deadline - seen) / 60000 BETWEEN 9 AND 10 FROM run"), 1);

    // Forever is a very long time, and still a number.
    let mut world = World::recovering();
    world.ask(PROBLEM, true, vec![lost()]);
    let more =
        More { time: Some(Duration::from_secs(u64::MAX)), requests: Some(Count::Of(u32::MAX)), ..More::default() };
    let blocked = report("Nothing holds.", json!({"status": "blocked", "addressed": []}));
    assert_eq!(world.extend(&more, vec![blocked]).outcome.reason, Reason::Blocked);

    // Nobody can add to a limit that there is not, and then nothing has changed.
    let mut world = World::recovering();
    world.ask_within(PROBLEM, false, Limits { time: None, ..LIMITS }, vec![lost()]);
    let mut store = world.open();
    let saved = world.saved.clone().unwrap();
    let run = store.unfinished(&saved).unwrap().remove(0);
    for more in
        [More { cost: Some(5), ..More::default() }, More { time: Some(Duration::from_secs(5)), ..More::default() }]
    {
        let refused = store.extend(&run, &saved, None, None, None, &more).err();
        assert_eq!((refused, store.latest(&saved).unwrap().unwrap().status), (Some("no_such_limit"), Status::Paused));
    }
}

/// However often somebody interrupts it, and whether or not it is to go on by itself.
#[test]
fn a_question_without_a_count_goes_on_past_every_number() {
    let free = Limits { requests: None, ..LIMITS };
    let asks = |from: usize, to: usize| {
        (from..to).map(|number| {
            let id: &'static str = format!("c{number}").leak();
            let checks = calls(id, "check", json!(format!("bad {number}")));
            then(move |live| {
                // Nothing ever says that this is the last one, or how many are left.
                let text = live.text();
                assert!(!text.contains("last request") && !text.contains("Requests left"), "{number}: {text}");
                checks(live)
            })
        })
    };
    for persist in [false, true] {
        let mut world = World::recovering();
        world.checker.1 = 4_000;
        let first = world.ask_within(PROBLEM, persist, free, asks(0, 23).chain([lost()]).collect()).outcome;
        assert_eq!((first.reason, first.is_open, first.requests), (Reason::Interrupted, true, 24), "{persist}");
        let second = world.resume(asks(23, 60).chain([lost()]).collect()).outcome;
        assert_eq!((second.reason, second.is_open, second.requests), (Reason::Interrupted, true, 62));
        let blocked = report("Nothing holds.", json!({"status": "blocked", "addressed": []}));
        let end = if persist { blocked } else { say("Nothing holds.") };
        let last = world.resume(asks(60, 64).chain([end]).collect());
        assert_eq!(last.outcome.reason, if persist { Reason::Blocked } else { Reason::Unverified });
        assert_eq!(last.outcome.requests, 67);
        assert_eq!(world.checker.0.load(Ordering::SeqCst), 64, "nothing is checked twice");
        assert!(world.number("SELECT max(window) FROM conversation") > 0, "it was compacted on the way");
        assert_eq!(world.number("SELECT unlimited FROM run"), 1);
    }
}

/// A limit can go away while a question waits. It never comes back by itself, and nobody can add to what nobody counts.
#[test]
fn whoever_lifts_a_limit_says_so() {
    let mut world = World::recovering();
    let limits = Limits { requests: Some(2), ..LIMITS };
    let first = world.ask_within(PROBLEM, true, limits, vec![say(FIRST), calls("c1", "check", json!("bad"))]).outcome;
    assert_eq!((first.reason, first.is_open), (Reason::Limit(Bound::Requests), true));
    let lifted = More { requests: Some(Count::Unlimited), ..More::default() };
    let next = then(|live| {
        let text = live.text();
        assert!(text.contains("may use more requests again") && text.contains("including this one: no fixed number."));

        Ok(sample(live, "Third.", Vec::new()))
    });
    let second = world.extend(&lifted, vec![next, say("Fourth."), lost()]).outcome;
    assert_eq!((second.reason, second.requests), (Reason::Interrupted, 5));
    let resumed = world.number("SELECT count(*) FROM event WHERE body LIKE '%\"resumed\"%\"requests\":\"unlimited\"%'");
    assert_eq!(resumed, 1);

    let mut store = world.open();
    let saved = world.saved.clone().unwrap();
    let run = store.unfinished(&saved).unwrap().remove(0);
    assert_eq!(run.limits.requests, None);
    let more = More { requests: Some(Count::Of(5)), ..More::default() };
    assert_eq!(store.extend(&run, &saved, None, None, None, &more).err(), Some("no_such_limit"));
    assert_eq!(store.latest(&saved).unwrap().unwrap().status, Status::Paused);
    drop(store);
    // Everything else still ends it.
    world.look().execute("UPDATE run SET deadline = seen - 60000", []).unwrap();
    assert_eq!(world.extend(&lifted, Vec::new()).outcome.reason, Reason::Limit(Bound::Time));
    let more = More { time: Some(Duration::from_secs(600)), ..More::default() };
    let blocked = report("Nothing holds.", json!({"status": "blocked", "addressed": []}));
    assert_eq!(world.extend(&more, vec![blocked]).outcome.reason, Reason::Blocked);
}

/// A model that brings nothing new comes to its end without a count as well.
#[test]
fn nobody_goes_in_circles_for_want_of_a_limit() {
    let mut world = World::new(NARROW);
    let free = Limits { requests: None, ..LIMITS };
    let mut replies: Vec<Reply> = Vec::new();
    for number in 0..5 {
        let id: &'static str = format!("c{number}").leak();
        replies.push(calls(id, NOTE.name, json!({"text": "The same."})));
    }

    let asked = world.ask_within(PROBLEM, true, free, replies);
    assert_eq!((asked.outcome.reason, asked.outcome.code.as_deref()), (Reason::Blocked, Some("no_progress")));
    assert_eq!(asked.outcome.requests, 5);
}

/// What nobody knows counts as if it had cost the most that it could.
#[test]
fn a_lost_request_still_counts_toward_the_amount() {
    let tariff = Tariff {
        usual: Rates { input: 1, cached: 1, written: 1, output: 10 },
        long: None,
        regional: 100,
        search: SEARCH,
    };
    let mut world = World::recovering();
    world.script.tariff = Some(tariff);
    let cap = 120_000;
    let first = world.ask_within(PROBLEM, true, Limits { cost: Some(cap), ..LIMITS }, vec![say(FIRST), lost()]).outcome;
    assert!(first.is_open);
    let reserved = world.number("SELECT reserved FROM dispatch WHERE number = 2");
    let spent = world.number("SELECT cost FROM dispatch WHERE number = 1");
    assert_eq!(first.cost, Some(spent + reserved));
    let second = world.resume(vec![lost()]).outcome;
    assert!(second.is_open && second.cost.unwrap() > first.cost.unwrap() && second.cost.unwrap() <= cap, "{second:?}");
    // Two of them may have cost so much that a third one could go beyond it.
    let stuck = world.resume(Vec::new()).outcome;
    assert_eq!((stuck.reason, stuck.is_open, stuck.requests), (Reason::Limit(Bound::Cost), true, 3));
    assert_eq!(world.number("SELECT count(*) FROM dispatch"), 3);
    let taken = world.number("SELECT sum(coalesce(cost, reserved)) FROM dispatch");
    let more = More { cost: Some(60_000), ..More::default() };
    let outcome = world.extend(&more, vec![complete("It holds.")]).outcome;
    assert_eq!(outcome.reason, Reason::Answered);
    assert_eq!(world.number("SELECT cap FROM run"), taken.max(cap) + 60_000);
    assert_eq!(outcome.cost.unwrap(), world.number("SELECT sum(coalesce(cost, reserved)) FROM dispatch"));
}

/// What was looked up in an earlier window is no use to anybody, so nothing has to remember it.
#[test]
fn calls_of_earlier_windows_are_forgotten() {
    let mut world = World { recovers: true, ..World::new(Room { context: 200_000, ..NARROW }) };
    let work = |name: &str| say(format!("Attempt {name}: {}", "so it follows, ".repeat(3_000)));
    let limits = Limits { requests: Some(100), ..LIMITS };
    world.ask_within(PROBLEM, true, limits, vec![work("a"), lost()]);
    for id in ["r1", "r2", "r3", "r4", "r5"] {
        world.crowd();
        let looks = calls(id, RECALL.name, json!({"first": 1}));
        let asked = world.resume(vec![looks, work(id), lost()]);
        assert!(asked.events.iter().any(|event| event.starts_with("rolled")), "{id}: {:?}", asked.events);
        assert_eq!(world.number("SELECT json_array_length(work, '$.handled') FROM run"), 1, "{id}");
    }
}

/// Then nobody knows what a request can cost, so more money is no way to go on.
#[test]
fn a_request_that_has_cost_too_much_is_the_last_one() {
    let tariff = Tariff {
        usual: Rates { input: 1, cached: 1, written: 1, output: 10 },
        long: None,
        regional: 100,
        search: SEARCH,
    };
    let mut world = World::recovering();
    world.script.tariff = Some(tariff);
    let costly = then(|live| {
        let reply = sample(live, FIRST, Vec::new());
        Ok(Sample { usage: Some(Usage { input: 90_000_000, ..Usage::default() }), ..reply })
    });
    let limits = Limits { cost: Some(100_000_000), ..LIMITS };
    let outcome = world.ask_within(PROBLEM, true, limits, vec![costly]).outcome;
    assert_eq!((outcome.reason, outcome.is_open), (Reason::Limit(Bound::Cost), false), "{outcome:?}");
    assert_eq!(world.draft(), Some((1, true, FIRST.into())));
    // Another limit does not make it better.
    let mut world = World::recovering();
    world.script.tariff = Some(tariff);
    let costly = then(|live| {
        let reply = sample(live, FIRST, Vec::new());
        Ok(Sample { usage: Some(Usage { input: 90_000_000, ..Usage::default() }), ..reply })
    });
    let outcome = world.ask_within(PROBLEM, true, Limits { requests: Some(1), ..limits }, vec![costly]).outcome;
    assert_eq!((outcome.reason, outcome.is_open), (Reason::Limit(Bound::Requests), false), "{outcome:?}");
}

/// Somebody can want to spend less than what is gone already. What comes on top of that is still more.
#[test]
fn more_money_is_more_than_what_has_been_spent() {
    let tariff = Tariff {
        usual: Rates { input: 1, cached: 1, written: 1, output: 10 },
        long: None,
        regional: 100,
        search: SEARCH,
    };
    let mut world = World::recovering();
    world.script.tariff = Some(tariff);
    world.ask_within(PROBLEM, true, Limits { cost: Some(120_000), ..LIMITS }, vec![say(FIRST), lost()]);
    let mut store = world.open();
    let run = store.unfinished(world.saved.as_ref().unwrap()).unwrap().remove(0);
    store.set_persist(&run, true, &Limits { cost: Some(10), ..LIMITS }, None).unwrap();
    drop(store);
    let taken = world.number("SELECT sum(coalesce(cost, reserved)) FROM dispatch");
    assert!(world.number("SELECT cap FROM run") < taken);
    let more = More { cost: Some(60_000), ..More::default() };
    let blocked = report("Nothing holds.", json!({"status": "blocked", "addressed": []}));
    assert_eq!(world.extend(&more, vec![blocked]).outcome.reason, Reason::Blocked);
    assert_eq!(world.number("SELECT cap FROM run"), taken + 60_000);
}

#[test]
fn going_on_again_and_again_adds_next_to_nothing() {
    let mut world = World::recovering();
    let text = format!("{FIRST} {}", "This is a long proof. ".repeat(200));
    let limits = Limits { requests: Some(100), ..LIMITS };
    world.ask_within(PROBLEM, true, limits, vec![say(text.clone()), lost()]);
    let size = |world: &World| {
        let bytes = "SELECT (SELECT sum(length(body)) FROM item) + (SELECT length(work) FROM run)";
        (world.number_of_items(), world.number(bytes))
    };
    let before = size(&world);
    let largest = world.script.sizes.iter().max().copied().unwrap();
    for _ in 0..20 {
        world.resume(vec![lost()]);
    }
    let after = size(&world);
    assert_eq!(after.0 - before.0, 20, "one note for each");
    assert!(after.1 - before.1 < 20 * 300, "{before:?} {after:?}");
    assert!(world.script.sizes.iter().max().unwrap() - largest < 20 * 300);
    let copies = world.look();
    let copies: i64 = copies
        .query_row("SELECT count(*) FROM item WHERE instr(body, 'This is a long proof') > 0", [], |row| row.get(0))
        .unwrap();
    assert_eq!(copies, 1);
    assert_eq!(world.draft(), Some((1, true, text)));
}
