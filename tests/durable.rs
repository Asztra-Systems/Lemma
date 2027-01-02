//! Saved conversations over the line protocol: processes that die, hosts that come back, and two of them at once.

#[macro_use]
mod support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lemma::cancel::{Cancel, lock};
use lemma::connect::Connection;
use lemma::demo::{QUESTION, Script, SquareZero};
use lemma::engine::{Checked, Checker, Failure, Item, Provider, Request, Sample, Show, Tool, Usage};
use lemma::stdio::{self, Host};
use lemma::store::{self, Store};
use rusqlite::Connection as Database;
use serde_json::{Value, json};
use support::fixture::{self, Gates, child, hold};
use support::{Host as Child, PATIENCE, Scratch};

fn main() {
    std::process::exit(match fixture::role().as_deref() {
        Some("serve") => serve(),
        Some("update") => update(),
        Some(role) => panic!("{role}"),
        None => fixture::run(tests![
            a_host_that_asks_for_it_gets_saved_conversations,
            a_host_comes_back_and_goes_on,
            a_lost_acknowledgement_costs_nothing,
            a_failed_commit_accepts_nothing,
            what_was_not_sent_goes_on_once,
            what_may_have_been_sent_is_never_sent_again,
            a_saved_check_is_not_run_again,
            only_one_process_works_on_a_conversation,
            a_cursor_begins_where_it_says,
            a_host_that_does_not_read_can_still_stop,
            what_is_queued_follows_once,
            after_the_end_nothing_follows_by_itself,
            nothing_overtakes_a_question_that_is_held,
            a_resume_during_a_pause_comes_too_early,
            absence_holds_once_it_is_confirmed,
            a_session_closes_its_store,
            an_addition_reaches_the_model_once,
            a_pause_outlives_its_process,
            a_stop_is_the_end,
            a_stop_outlives_a_busy_store_and_its_process,
            a_stop_while_the_store_is_busy_lets_nothing_begin,
            a_stop_that_was_only_noted_is_announced,
            a_stop_counts_before_its_run_goes_on,
            a_stop_that_failed_still_holds,
            a_stop_that_was_turned_away_gives_way_to_a_resume,
            persist_off_outlives_its_process,
            nobody_there_means_nothing_new,
            consent_ends_when_it_should,
            a_repeated_command_changes_nothing,
            a_clock_that_goes_back_gives_no_time,
            a_panic_leaves_a_conversation_behind,
            a_store_that_cannot_be_read_is_left_alone,
            a_store_that_is_busy_is_worth_another_try,
            a_command_reaches_a_run_that_begins_meanwhile,
            a_command_that_could_not_be_kept_counts_once,
            a_pause_holds_what_is_queued,
            attaching_again_begins_again,
            a_run_that_ends_says_so,
            whoever_watches_hears_about_a_dead_process,
            two_that_say_the_same_at_once_get_one_run,
            a_host_that_leaves_interrupts_its_run,
            whoever_dies_during_an_update_loses_nothing,
            #[cfg(windows)]
            a_long_conversation_is_only_read_where_somebody_looks,
        ]),
    });
}

static REQUESTS: AtomicU32 = AtomicU32::new(0);
static CHECKS: AtomicU32 = AtomicU32::new(0);
static LOOKS: AtomicU32 = AtomicU32::new(0);
static PARTIES: AtomicU32 = AtomicU32::new(0);

/// Waits at this point if a test has asked for that. `HOLD` can name several, separated by commas.
fn gate(kind: &str, number: u32) {
    let point = format!("{kind} {number}");
    if std::env::var("HOLD").unwrap_or_default().split(',').any(|target| target == point) {
        hold(&point);
    }
}

/// The scripted provider. `HOLD` names the point where it waits: `before 2` is when the second request has just been
/// sent, `during 2` is inside its reply, and `after 2` is when that is complete and nobody has decided what it means.
struct Gated;

impl Provider for Gated {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        text: &mut dyn FnMut(Show<'_>),
    ) -> Result<Sample, Failure> {
        let number = REQUESTS.fetch_add(1, Ordering::SeqCst) + 1;
        let users = request.items.iter().filter(|item| matches!(item, Item::User(_))).count();
        eprintln!("request {number}: {} items, {users} from the user", request.items.len());
        gate("before", number);
        match request.items.last() {
            Some(Item::User(prompt)) if prompt == "panic" => panic!("private words"),
            Some(Item::User(prompt)) if prompt == "flood" => {
                for number in 0.. {
                    if cancel.tripped() {
                        break;
                    }
                    if number == 64 {
                        hold("flooding");
                    }
                    text(Show::Text(&"x".repeat(16_000)));
                }
            }
            _ => {}
        }
        let mut pieces = 0;
        let sample = Script.sample(request, cancel, &mut |piece| {
            text(piece);
            pieces += 1;
            if pieces == 1 {
                gate("during", number);
            }
        });
        gate("after", number);
        let usage = Usage { input: 100, cached: Some(40), written: None, output: 10, ..Usage::default() };
        sample.map(|sample| Sample { usage: Some(usage), ..sample })
    }
}

struct Counted;

impl Checker for Counted {
    fn tool(&self) -> Tool {
        SquareZero.tool()
    }

    fn check(&self, arguments: &str) -> Checked {
        CHECKS.fetch_add(1, Ordering::SeqCst);
        eprintln!("check");
        LOOKS.store(0, Ordering::SeqCst);
        SquareZero.check(arguments)
    }
}

fn serve() -> i32 {
    lemma::cli::quiet_panics();
    let shift = std::env::var("WALL").map_or(0, |shift| shift.parse().unwrap());
    let real = store::wall();
    let wall: store::Wall = Arc::new(move || real() + shift);
    let host = Host {
        demo: true,
        auth_methods: &[],
        provider: None,
        vendor: None,
        executes: Box::new(|| false),
        open: Box::new(|_| {
            let provider = Box::new(Gated);
            Ok(Connection { provider, checker: Some(&Counted), ..lemma::connect::demo() })
        }),
        party: Box::new(|_| {
            // Whatever could cost something asks who pays before it looks at anything.
            gate("party", PARTIES.fetch_add(1, Ordering::SeqCst) + 1);
            let mut party = lemma::connect::demo().party.ok_or("internal")?;
            // Another key, as far as the store can tell.
            party.payer = std::env::var("PAYER").unwrap_or(party.payer);
            Ok(party)
        }),
        place: Box::new(|| None),
        accounts: None,
        store: Box::new(move || {
            let home = PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap());
            Store::open(&home, "demo-host", wall.clone())
        }),
        clock: Arc::new(|| {
            // Looks at the clock surround every decision. `look 2` is the second one of the process: the run has been
            // accepted, and nothing has been decided. `checked 2` is the decision after the second check was kept.
            let look = LOOKS.fetch_add(1, Ordering::SeqCst) + 1;
            let checks = CHECKS.load(Ordering::SeqCst);
            if checks == 0 {
                gate("look", look);
            } else if look == 2 {
                gate("checked", checks);
            }
            Instant::now()
        }),
        give_up: || std::process::exit(1),
    };
    stdio::serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout(), host)
}

/// Opens the store and nothing else.
fn update() -> i32 {
    let home = PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap());
    i32::from(Store::open(&home, "demo-host", store::wall()).is_err())
}

fn whoever_dies_during_an_update_loses_nothing() {
    let sums = |db: &Database| {
        let sql = "SELECT (SELECT count(*) || total(length(title)) || total(length(body)) FROM conversation, item), \
            (SELECT integrity_check FROM pragma_integrity_check)";
        db.query_row(sql, [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).unwrap()
    };
    let version = |db: &Database| db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for turn in 0..12u64 {
        let world = World::new();
        drop(world.desk(&[]));
        let folder = world.scratch.path().join("home/demo-host");
        let db = world.database();
        let steps = "ALTER TABLE run DROP COLUMN unlimited; DROP TABLE picture; DROP TRIGGER helper_ends; DROP TABLE objection; DROP TABLE helper; DROP TRIGGER unsearched;
            ALTER TABLE dispatch DROP COLUMN web; ALTER TABLE dispatch DROP COLUMN looked;
            ALTER TABLE conversation DROP COLUMN sealed; PRAGMA user_version = 5; PRAGMA wal_autocheckpoint = 0;
            INSERT INTO conversation (key, id, payer, provider, model, label, title, created, updated, items)
                VALUES (7, 'c1', 'p', 'demo', 'm', 'M', '∀ε>0 数学', 1, 1, 3000);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
                INSERT INTO item SELECT 7, i, 'user', NULL, hex(randomblob(2000)) FROM n;";
        db.execute_batch(steps).unwrap();
        let before = sums(&db);
        let copies = || {
            let files = std::fs::read_dir(&folder).unwrap().map(|file| file.unwrap().path());
            files.filter(|path| path.to_str().unwrap().contains("conversations.v5")).collect::<Vec<_>>()
        };
        let mut one = child(&world.scratch, "update").spawn().unwrap();
        // While it copies, once it has a copy, or whenever it happens.
        let start = Instant::now();
        while one.try_wait().unwrap().is_none() && start.elapsed() < PATIENCE {
            let is_time = match turn % 4 {
                0 => folder.join("conversations.part").exists(),
                1 => folder.join("conversations.ready").exists(),
                2 => !copies().is_empty(),
                _ => start.elapsed() > Duration::from_millis(turn * 7),
            };
            if is_time {
                let _ = one.kill();
                break;
            }
            std::hint::spin_loop();
        }
        one.wait().unwrap();
        let (now, kept) = (version(&db), copies());
        seen.insert((now, kept.len()));
        // It is one or the other, and never without a whole copy of what it was. Only its last name can be missing.
        let has_copy = kept.len() == 1 || folder.join("conversations.ready").exists();
        assert!(now == 5 && kept.is_empty() || now == 8 && has_copy, "{now} {kept:?}");
        assert_eq!(sums(&db), before);
        assert!(child(&world.scratch, "update").status().unwrap().success());
        assert_eq!((version(&db), sums(&db)), (8, before.clone()));
        let has_rest = ["part", "ready"].iter().any(|end| folder.join(format!("conversations.{end}")).exists());
        assert!(copies().len() == 1 && !has_rest);
        for copy in copies() {
            let copy = Database::open(copy).unwrap();
            assert_eq!((version(&copy), sums(&copy)), (5, before.clone()));
        }
    }
    assert!(seen.contains(&(5, 0)), "nobody has died before there was a copy: {seen:?}");
}

/// The things on the disk that several processes in a row, or at once, have in common.
struct World {
    scratch: Scratch,
    gates: Gates,
    log: Mutex<Vec<String>>,
}

/// One process, and everything it has said so far that was no reply.
struct Desk<'a> {
    world: &'a World,
    host: Child,
    events: Vec<Value>,
}

const HELLO: &str = r#"{"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}"#;

impl World {
    fn new() -> Self {
        Self { scratch: Scratch::new(), gates: Gates::new(), log: Mutex::default() }
    }

    fn start(&self, environment: &[(&str, &str)]) -> Child {
        let mut command = child(&self.scratch, "serve");
        Child::start(command.env("GATES", self.gates.address()).envs(environment.iter().copied()))
    }

    fn desk(&self, environment: &[(&str, &str)]) -> Desk<'_> {
        let mut host = self.start(environment);
        host.send(HELLO);
        let ready = host.event();
        assert_eq!((&ready["event"], &ready["durable"]), (&json!("ready"), &json!(true)), "{ready}");
        Desk { world: self, host, events: Vec::new() }
    }

    fn database(&self) -> Database {
        Database::open(self.scratch.path().join("home/demo-host/conversations.db")).unwrap()
    }

    fn ask(&self, sql: &str) -> i64 {
        self.database().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn until(&self, sql: &str, expected: i64) {
        let start = Instant::now();
        while self.ask(sql) != expected {
            assert!(start.elapsed() < PATIENCE, "{sql} is {}", self.ask(sql));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What all processes that have ended so far have sent and checked.
    fn effects(&self) -> (usize, usize) {
        let log = lock(&self.log);
        let count = |kind: &str| log.iter().filter(|line| line.starts_with(kind)).count();
        (count("request"), count("check"))
    }
}

impl Desk<'_> {
    /// Sends a command and returns the reply to it.
    fn call(&mut self, command: Value) -> Value {
        let mut command = command;
        command["v"] = 1.into();
        self.host.send(&command.to_string());
        loop {
            let event = self.host.event();
            if event.get("id") == command.get("id") {
                return event;
            }
            self.events.push(event);
        }
    }

    fn ask(&mut self, id: &str, prompt: &str, persist: bool) -> (String, String) {
        let accepted = self.call(json!({"op": "start", "id": id, "prompt": prompt, "persist": persist}));
        assert_eq!((&accepted["event"], &accepted["seq"]), (&json!("accepted"), &json!(1)), "{accepted}");
        (string(&accepted["run"]), string(&accepted["conversation"]))
    }

    /// Everything about this run up to an event of this kind, which has to come next or has come already.
    fn until(&mut self, run: &str, kind: &str) -> Vec<Value> {
        loop {
            let ours: Vec<_> = self.events.iter().filter(|event| event["run"] == run).cloned().collect();
            if ours.iter().any(|event| event["event"] == kind) {
                return ours;
            }
            let event = self.host.event();
            self.events.push(event);
        }
    }

    fn acts(&mut self, id: &str, op: &str, run: &str) -> Value {
        self.call(json!({"op": op, "id": id, "run": run}))
    }

    /// Ends the process as if the computer had lost power.
    fn kill(mut self) {
        self.host.child.kill().unwrap();
        self.note();
    }

    fn leave(mut self) {
        assert_eq!(self.call(json!({"op": "shutdown", "id": "bye"}))["state"], "closing");
        assert_eq!(self.note(), Some(0));
    }

    /// Waits for the end, and writes down what the process has done.
    fn note(&mut self) -> Option<i32> {
        drop(self.host.stdin.take());
        self.events.extend(self.host.rest());
        let (status, log) = self.host.end();
        lock(&self.world.log).extend(log.lines().map(str::to_owned));
        status.code()
    }
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_else(|| panic!("{value}")).to_owned()
}

fn code(reply: &Value) -> &str {
    assert_eq!(reply["event"], "error", "{reply}");
    reply["code"].as_str().unwrap()
}

/// The kinds of the events, with text in one piece, after making sure that nothing is missing or repeated.
fn kinds(events: &[Value], first: u64) -> Vec<&str> {
    let mut kinds: Vec<&str> = Vec::new();
    for (event, seq) in events.iter().zip(first..) {
        assert_eq!(event["seq"], seq, "{events:?}");
        let kind = event["event"].as_str().unwrap();
        if kind != "text" || kinds.last() != Some(&"text") {
            kinds.push(kind);
        }
    }
    kinds
}

fn a_host_that_asks_for_it_gets_saved_conversations() {
    let world = World::new();
    let mut host = world.start(&[]);
    host.send(HELLO);
    assert_eq!(
        host.line(),
        r#"{"v":1,"event":"ready","id":"h1","demo":true,"durable":true,"auth_methods":[],"capabilities":["start","stop","shutdown","durable","attach","history","usage","control","cost_limit"]}"#
    );
    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
    let accepted = host.event();
    let run = string(&accepted["run"]);
    let expected = json!({"v": 1, "event": "accepted", "id": "s1", "run": run, "seq": 1,
        "conversation": accepted["conversation"]});
    assert_eq!(accepted, expected);
    assert_eq!(host.event(), json!({"v": 1, "event": "text", "run": run, "seq": 2, "delta": "Hello!"}));
    let end = json!({"v": 1, "event": "finished", "run": run, "seq": 3, "reason": "answered", "requests": 1,
        "checks": 0, "attempts": 1});
    assert_eq!(host.event(), end);
    for (frame, code) in [
        (json!({"op": "start", "id": "a", "prompt": " "}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": "x", "effort": "high"}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": "x", "run": run}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": "x", "persist": "yes"}), "invalid_request"),
        (json!({"op": "start", "id": "a"}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": null}), "invalid_request"),
        (json!({"op": "stop", "id": "a", "run": "r1", "prompt": null}), "unknown_run"),
        (json!({"op": "stop", "id": "a", "run": "r1", "prompt": "x"}), "invalid_request"),
        (json!({"op": "history", "id": "a", "conversation": "c1", "before": "c1"}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": "x", "limits": {"requests": 0}}), "invalid_request"),
        (json!({"op": "start", "id": "a", "prompt": "x", "auth": "chatgpt"}), "auth_not_allowed"),
        (json!({"op": "start", "id": "a", "prompt": "x", "conversation": "c1"}), "unknown_conversation"),
        (json!({"op": "status", "id": "a", "run": "r1"}), "unknown_run"),
        (json!({"op": "usage", "id": "a"}), "invalid_request"),
        (json!({"op": "list", "id": "a", "limit": 201}), "invalid_request"),
        (json!({"op": "list", "id": "a", "limit": 0}), "invalid_request"),
        (json!({"op": "list", "id": "a", "before": "c1"}), "unknown_conversation"),
        (json!({"op": "attach", "id": "a", "run": run, "after_seq": 4}), "invalid_cursor"),
        (json!({"op": "attach", "id": "a", "run": run, "after_seq": u64::MAX}), "invalid_cursor"),
        (json!({"op": "attach", "id": "a", "run": run, "after_seq": -1}), "invalid_request"),
        (json!({"op": "steer", "id": "a", "run": run, "prompt": "more"}), "not_active"),
        (json!({"op": "allow_background", "id": "a", "run": run, "seconds": 86_401}), "invalid_request"),
        (json!({"op": "fork", "id": "a", "run": run}), "unsupported_operation"),
    ] {
        let mut frame = frame;
        frame["v"] = 1.into();
        host.send(&frame.to_string());
        assert_eq!(host.event(), json!({"v": 1, "event": "error", "id": "a", "code": code, "retryable": false}));
    }
    // The way it was before stays the way it is, and leaves nothing behind.
    let world = World::new();
    let mut old = world.start(&[]);
    old.send(r#"{"v":1,"op":"hello","id":"h1","capabilities":["attach","history"]}"#);
    assert!(
        old.line()
            .contains(r#""durable":false,"auth_methods":[],"capabilities":["start","stop","shutdown","cost_limit"]}"#)
    );
    for (frame, code) in [
        (r#"{"v":1,"op":"list","id":"a"}"#, "unsupported_operation"),
        (r#"{"v":1,"op":"start","id":"a","prompt":"x","conversation":"c1"}"#, "invalid_request"),
    ] {
        old.send(frame);
        assert_eq!(code, self::code(&old.event()));
    }
    old.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
    assert_eq!(old.line(), r#"{"v":1,"event":"accepted","id":"s1","run":"r1","seq":1}"#);
    old.until("finished");
    assert!(!world.scratch.path().join("home").exists());
}

fn a_host_comes_back_and_goes_on() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (first, conversation) = desk.ask("s1", "Let t be the class of x modulo x².", false);
    let events = desk.until(&first, "finished");
    let (other, _) = desk.ask("other", "hello", false);
    desk.until(&other, "finished");
    desk.leave();

    let mut desk = world.desk(&[]);
    let list = desk.call(json!({"op": "list", "id": "l1"}));
    let titles: Vec<_> = list["conversations"].as_array().unwrap().iter().map(|one| &one["title"]).collect();
    assert_eq!((json!(titles), &list["more"]), (json!(["hello", "Let t be the class of x modulo x²."]), &json!(false)));
    let page = desk.call(json!({"op": "list", "id": "l2", "limit": 1}));
    assert_eq!(page["more"], true);
    let next = desk.call(json!({"op": "list", "id": "l3", "before": page["conversations"][0]["id"]}));
    assert_eq!(next["conversations"], json!([list["conversations"][1]]));

    let history = desk.call(json!({"op": "history", "id": "h2", "conversation": conversation}));
    let shown = history["events"].as_array().unwrap();
    assert_eq!(shown[0]["prompt"], "Let t be the class of x modulo x².");
    assert_eq!((&history["more"], &history["open"]), (&json!(false), &json!([])));
    let text = |events: &[Value]| events.iter().filter_map(|event| event["delta"].as_str()).collect::<String>();
    assert_eq!((kinds(shown, 1), text(shown)), (vec!["accepted", "text", "finished"], text(&events)));
    // Page by page it is the same.
    let (mut pages, mut before) = (Vec::new(), Value::Null);
    loop {
        let mut ask = json!({"op": "history", "id": "h3", "conversation": conversation, "limit": 1});
        if !before.is_null() {
            ask["before"] = before;
        }
        let page = desk.call(ask);
        before = json!({"run": page["events"][0]["run"], "seq": page["events"][0]["seq"]});
        pages.insert(0, page["events"][0].clone());
        if page["more"] == false {
            break;
        }
    }
    assert_eq!(pages, *shown);

    let start = json!({"op": "start", "id": "s2", "conversation": conversation, "prompt": "What is t²?"});
    let accepted = desk.call(start);
    let second = string(&accepted["run"]);
    assert_eq!((&accepted["conversation"], second != first), (&json!(conversation), true));
    desk.until(&second, "finished");
    let usage = desk.call(json!({"op": "usage", "id": "u1", "conversation": conversation}));
    let expected = json!({"v": 1, "event": "usage", "id": "u1", "conversation": conversation, "runs": 2, "requests": 2,
        "attempts": 2, "checks": 0, "active_ms": usage["active_ms"], "unresolved": 0,
        "tokens": {"input": 200, "cached": 80, "cache_written": 0, "output": 20, "reasoning": 0},
        "unknown": {"requests": 0, "cached": 0, "cache_written": 2, "reasoning": 2},
        "payers": [{"payer": "demo", "runs": 2, "requests": 2, "unresolved": 0}]});
    assert_eq!(usage, expected);
    let one = desk.call(json!({"op": "usage", "id": "u2", "run": second}));
    assert_eq!((&one["runs"], &one["tokens"]["input"], &one["run"]), (&json!(1), &json!(100), &json!(second)));
    desk.leave();
    // Looking has asked nobody, and the second question contained the first exchange once.
    assert_eq!(world.effects().0, 3);
    let contained = lock(&world.log).last().cloned();
    assert_eq!(contained.as_deref(), Some("request 1: 4 items, 2 from the user"));
}

fn a_lost_acknowledgement_costs_nothing() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let start = |prompt: &str, more: Value| {
        let mut start = json!({"v": 1, "op": "start", "id": "s1", "prompt": prompt});
        start.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        start
    };
    desk.host.send(&start("hello", json!({})).to_string());
    let held = world.gates.reached("look 2");
    // It is accepted, and nobody will ever hear about that.
    assert_eq!(world.ask("SELECT count(*) FROM run WHERE status = 'active'"), 1);
    desk.kill();
    drop(held);
    assert_eq!(world.effects(), (0, 0));

    let mut desk = world.desk(&[]);
    for _ in 0..2 {
        let again = desk.call(start("hello", json!({"persist": false, "limits": {"requests": 24}})));
        assert_eq!(
            (&again["event"], &again["state"], &again["reason"]),
            (&json!("accepted"), &json!("paused"), &json!("paused"))
        );
    }
    for other in [
        start("Hello", json!({})),
        start("hello", json!({"persist": true})),
        start("hello", json!({"limits": {"requests": 23}})),
        start("hello", json!({"limits": {"seconds": 60}})),
        json!({"op": "queue", "id": "s1", "prompt": "hello", "conversation": desk.call(json!({"op": "list", "id": "l"}))["conversations"][0]["id"]}),
    ] {
        assert_eq!(code(&desk.call(other)), "conflict");
    }
    assert_eq!(world.ask("SELECT count(*) FROM run"), 1);
    // With another key it is still the same question. It neither begins again nor goes on.
    let mut other = world.desk(&[("PAYER", "somebody-else")]);
    assert_eq!(other.call(start("hello", json!({})))["state"], "paused");
    let list = other.call(json!({"op": "list", "id": "l1"}));
    assert_eq!((&list["payer"], &list["conversations"][0]["payer"]), (&json!("somebody-else"), &json!("demo")));
    other.leave();
    // The same words under another name are another question.
    let (run, _) = desk.ask("s2", "hello", false);
    desk.until(&run, "finished");
    desk.leave();
    assert_eq!((world.ask("SELECT count(*) FROM run"), world.effects().0), (2, 1));
}

fn a_failed_commit_accepts_nothing() {
    let world = World::new();
    world.desk(&[]).leave();
    for table in ["run", "conversation", "item", "event"] {
        let sql =
            format!("CREATE TRIGGER refuse BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT, 'private words'); END");
        world.database().execute_batch(&sql).unwrap();
        let mut desk = world.desk(&[]);
        let start = json!({"op": "start", "id": "s1", "prompt": "hello"});
        assert_eq!(code(&desk.call(start.clone())), "history_unavailable", "{table}");
        world.database().execute_batch("DROP TRIGGER refuse").unwrap();
        for table in ["run", "conversation", "item", "event"] {
            assert_eq!(world.ask(&format!("SELECT count(*) FROM {table}")), 0);
        }
        desk.leave();
        assert_eq!(world.effects(), (0, 0));
    }
    let mut desk = world.desk(&[]);
    let (run, _) = desk.ask("s1", "hello", false);
    desk.until(&run, "finished");
    desk.leave();
}

fn what_was_not_sent_goes_on_once() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let (run, _) = desk.ask("s1", "hello", true);
    let held = world.gates.reached("look 2");
    let deadline = world.ask("SELECT deadline FROM run");
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[]);
    let status = desk.acts("t1", "status", &run);
    let state = |status: &Value| (string(&status["state"]), status["code"].as_str().map(str::to_owned));
    assert_eq!(state(&status), ("paused".into(), Some("interrupted".into())));
    assert_eq!(status["deadline"], deadline);
    // Looking at it does not begin anything.
    let attached = desk.call(json!({"op": "attach", "id": "a1", "run": run}));
    assert_eq!((&attached["event"], &attached["state"]), (&json!("attached"), &json!("paused")));
    assert_eq!(kinds(&desk.until(&run, "paused"), 1), ["accepted", "paused"]);
    assert_eq!(world.ask("SELECT count(*) FROM dispatch"), 0);
    assert_eq!(desk.acts("c1", "resume", &run)["state"], "active");
    let events = desk.until(&run, "finished");
    assert_eq!(kinds(&events, 1), ["accepted", "paused", "resumed", "text", "finished"]);
    assert_eq!(desk.acts("c1", "resume", &run)["state"], "active");
    assert_eq!(desk.acts("c2", "resume", &run)["state"], "finished");
    assert_eq!(world.ask("SELECT deadline FROM run"), deadline);
    desk.leave();
    assert_eq!(world.effects(), (1, 0));
}

fn what_may_have_been_sent_is_never_sent_again() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "before 1")]);
    let (run, conversation) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("before 1");
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[]);
    let status = desk.acts("t1", "status", &run);
    let end = (&status["state"], &status["reason"], &status["code"]);
    assert_eq!(end, (&json!("finished"), &json!("interrupted"), &json!("request_unresolved")));
    assert_eq!(desk.acts("c1", "resume", &run)["state"], "finished");
    let again = desk.call(json!({"op": "start", "id": "s1", "prompt": "hello"}));
    assert_eq!((&again["state"], &again["reason"]), (&json!("finished"), &json!("interrupted")));
    let usage = desk.acts("u1", "usage", &run);
    let counts = (&usage["requests"], &usage["unresolved"], &usage["unknown"]["requests"], &usage["tokens"]["input"]);
    assert_eq!(counts, (&json!(1), &json!(1), &json!(1), &json!(0)));
    assert_eq!(world.effects().0, 1);
    // Somebody can ask something else, and that is one new request.
    let next = desk.call(json!({"op": "start", "id": "s2", "prompt": "hi", "conversation": conversation}));
    desk.until(&string(&next["run"]), "finished");
    desk.leave();
    assert_eq!(world.effects().0, 2);
}

fn a_saved_check_is_not_run_again() {
    for persist in [true, false] {
        let world = World::new();
        let gate = if persist { "checked 2" } else { "checked 1" };
        let mut desk = world.desk(&[("HOLD", gate)]);
        let (run, _) = desk.ask("s1", QUESTION, persist);
        let held = world.gates.reached(gate);
        let checks = if persist { 2 } else { 1 };
        assert_eq!(world.ask("SELECT checks FROM run"), checks);
        assert_eq!(world.ask("SELECT count(*) FROM item WHERE kind = 'result'"), checks);
        desk.kill();
        drop(held);
        let mut desk = world.desk(&[]);
        assert_eq!(desk.acts("c1", "resume", &run)["state"], "active");
        desk.call(json!({"op": "attach", "id": "a1", "run": run}));
        desk.events.clear();
        desk.call(json!({"op": "attach", "id": "a2", "run": run}));
        desk.until(&run, "finished");
        let end = desk.events.iter().rfind(|event| event["event"] == "finished").unwrap().clone();
        let expected = if persist { json!(["supported", 4, 2, 2]) } else { json!(["unverified", 2, 1, 1]) };
        assert_eq!(json!([end["reason"], end["requests"], end["checks"], end["attempts"]]), expected);
        if persist {
            assert_eq!(end["evidence"], "qx2-square-zero(0,1)");
        }
        desk.leave();
        assert_eq!(world.effects(), if persist { (4, 2) } else { (2, 1) });
    }
}

fn only_one_process_works_on_a_conversation() {
    let world = World::new();
    let mut first = world.desk(&[("HOLD", "during 1")]);
    let (run, conversation) = first.ask("s1", "hello", false);
    let held = world.gates.reached("during 1");
    world.until("SELECT seq FROM run", 2);
    let mut second = world.desk(&[]);
    let follow_up = |id: &str| json!({"op": "start", "id": id, "prompt": "hi", "conversation": conversation});
    let refused = second.call(follow_up("s2"));
    assert_eq!((code(&refused), &refused["retryable"]), ("conversation_busy", &json!(true)));
    for (id, op) in [("c1", "stop"), ("c2", "resume"), ("c3", "pause")] {
        assert_eq!(code(&second.acts(id, op, &run)), "conversation_busy");
    }
    assert_eq!(code(&second.call(json!({"op": "steer", "id": "c4", "run": run, "prompt": "x"}))), "conversation_busy");
    // It can watch, and it sees the same.
    let attached = second.call(json!({"op": "attach", "id": "a1", "run": run}));
    assert_eq!((&attached["state"], &attached["seq"]), (&json!("active"), &json!(2)));
    second.until(&run, "text");
    held.release();
    let ours = first.until(&run, "finished");
    let theirs = second.until(&run, "finished");
    assert_eq!((kinds(&theirs, 1), &theirs[1..]), (vec!["accepted", "text", "finished"], &ours[..]));
    // Both at once. One of them is told to wait or has nothing left to do.
    for round in 0..10 {
        let (mut one, mut two) = (follow_up(&format!("a{round}")), follow_up(&format!("b{round}")));
        (one["v"], two["v"]) = (1.into(), 1.into());
        first.host.send(&one.to_string());
        second.host.send(&two.to_string());
        let (one, two) = (settle(&mut first, &one["id"]), settle(&mut second, &two["id"]));
        assert!(one || two);
    }
    let runs = world.ask("SELECT count(*) FROM run");
    let overlaps = "SELECT count(*) FROM item a JOIN item b USING (conversation) \
        WHERE a.kind = 'user' AND b.kind = 'user' AND b.number = a.number + 1";
    assert_eq!((world.ask("SELECT count(*) FROM dispatch"), world.ask(overlaps)), (runs, 0));
    first.leave();
    second.leave();
    assert_eq!(world.effects().0 as i64, runs);
}

/// Waits for the reply to a start and for the end of its run. Returns whether there was one.
fn settle(desk: &mut Desk, id: &Value) -> bool {
    let reply = loop {
        let event = desk.host.event();
        if event["id"] == *id {
            break event;
        }
        desk.events.push(event);
    };
    if reply["event"] == "error" {
        assert!(["conversation_busy", "run_open"].contains(&code(&reply)), "{reply}");
        return false;
    }
    desk.until(&string(&reply["run"]), "finished");
    true
}

fn a_cursor_begins_where_it_says() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    desk.until(&run, "finished");
    desk.leave();
    let mut desk = world.desk(&[]);
    desk.call(json!({"op": "attach", "id": "a", "run": run}));
    let all = desk.until(&run, "finished");
    let last = all.len() as u64;
    assert_eq!(kinds(&all, 1).iter().filter(|kind| **kind == "finished").count(), 1);
    for after in [1, last / 2, last - 1] {
        desk.events.clear();
        let attached = desk.call(json!({"op": "attach", "id": "a", "run": run, "after_seq": after}));
        assert_eq!(attached["seq"], last);
        assert_eq!(desk.until(&run, "finished"), all[after as usize..]);
    }
    // At the end there is nothing left to send.
    desk.events.clear();
    desk.call(json!({"op": "attach", "id": "a", "run": run, "after_seq": last}));
    desk.call(json!({"op": "presence", "id": "p", "present": true}));
    std::thread::sleep(Duration::from_millis(50));
    desk.leave();
    assert_eq!(world.effects(), (4, 2));
}

fn a_host_that_does_not_read_can_still_stop() {
    let world = World::new();
    let mut command = child(&world.scratch, "serve");
    let mut host = Child::start_unread(command.env("GATES", world.gates.address()));
    host.send(HELLO);
    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"flood"}"#);
    let held = world.gates.reached("flooding");
    let run: String = world.database().query_row("SELECT id FROM run", [], |row| row.get(0)).unwrap();
    let start = Instant::now();
    host.send(&json!({"v": 1, "op": "stop", "id": "c1", "run": run}).to_string());
    held.release();
    world.until("SELECT count(*) FROM run WHERE status = 'finished' AND reason = 'stopped'", 1);
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    host.read();
    let events = host.until("finished");
    let ack = events.iter().find(|event| event["id"] == "c1").unwrap();
    // It may have ended before the clerk got around to it.
    assert!(ack["event"] == "ack" && (ack["state"] == "stopping" || ack["reason"] == "stopped"), "{ack}");
    let of_run: Vec<_> = events.into_iter().filter(|event| event["seq"].is_number()).collect();
    assert_eq!(kinds(&of_run, 1), ["accepted", "text", "finished"]);
    assert_eq!(of_run.last().unwrap()["reason"], "stopped");
}

fn what_is_queued_follows_once() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (first, conversation) = desk.ask("s1", "hello", true);
    let held = world.gates.reached("after 1");
    let queue =
        |id: &str, prompt: &str| json!({"op": "queue", "id": id, "conversation": conversation, "prompt": prompt});
    let queued = desk.call(queue("q1", QUESTION));
    assert_eq!((&queued["event"], &queued["state"]), (&json!("ack"), &json!("queued")));
    let second = string(&queued["run"]);
    assert_eq!(desk.call(queue("q1", QUESTION))["run"], json!(second));
    assert_eq!(code(&desk.call(queue("q1", "something else"))), "conflict");
    assert_eq!(
        code(&desk.call(json!({"op": "start", "id": "s2", "conversation": conversation, "prompt": "hi"}))),
        "busy"
    );
    held.release();
    desk.until(&first, "finished");
    let events = desk.until(&second, "finished");
    // Persist was for the first question only.
    assert_eq!(kinds(&events, 1), ["accepted", "check", "text", "finished"]);
    assert_eq!((&events[0]["prompt"], &events.last().unwrap()["reason"]), (&json!(QUESTION), &json!("unverified")));
    // With nothing going on, a question waits until somebody sends it.
    let held = desk.call(queue("q2", "hi"));
    assert_eq!(held["state"], "held");
    let third = string(&held["run"]);
    assert_eq!(
        code(&desk.call(json!({"op": "start", "id": "s3", "conversation": conversation, "prompt": "hi"}))),
        "run_open"
    );
    desk.leave();
    assert_eq!(world.effects(), (3, 1));
    let mut desk = world.desk(&[]);
    let open = desk.call(json!({"op": "history", "id": "h1", "conversation": conversation}))["open"].clone();
    assert_eq!(open, json!([{"run": third, "state": "held"}]));
    assert_eq!(desk.acts("c1", "resume", &third)["state"], "active");
    assert_eq!(kinds(&desk.until(&third, "finished"), 1), ["accepted", "text", "finished"]);
    desk.leave();
    assert_eq!(world.effects(), (4, 1));

    // What was queued behind a run that dies is held.
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "during 1")]);
    let (_, conversation) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("during 1");
    let queued = desk.call(json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "hi"}));
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[]);
    let first = string(&queued["run"]);
    assert_eq!(desk.acts("t1", "status", &first)["state"], "held");
    // Questions are asked in their order. Whoever wants the later one drops the earlier one.
    let later = desk.call(json!({"op": "queue", "id": "q2", "conversation": conversation, "prompt": "hey"}));
    let later = string(&later["run"]);
    assert_eq!(code(&desk.acts("c1", "resume", &later)), "run_open");
    assert_eq!(desk.acts("c2", "stop", &first)["reason"], "stopped");
    assert_eq!(world.ask("SELECT count(*) FROM dispatch"), 1);
    desk.leave();
    assert_eq!(world.effects().0, 1);
}

/// The worker is still busy with leaving when the host sees the end. That makes no difference.
fn after_the_end_nothing_follows_by_itself() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    for number in 0..50 {
        let (run, conversation) = desk.ask(&format!("s{number}"), "hello", false);
        desk.until(&run, "finished");
        let queued = desk.call(json!({"op": "queue", "id": format!("q{number}"), "conversation": conversation,
            "prompt": "hello"}));
        assert_eq!(queued["state"], "held", "{number}");
        desk.events.clear();
    }
    desk.leave();
    assert_eq!(world.effects(), (50, 0));
}

fn nothing_overtakes_a_question_that_is_held() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1,after 2")]);
    let (first, conversation) = desk.ask("s1", QUESTION, false);
    let held = world.gates.reached("after 1");
    let queue = |id: &str| json!({"op": "queue", "id": id, "conversation": conversation, "prompt": "hello"});
    let second = desk.call(queue("q1"));
    assert_eq!(second["state"], "queued");
    desk.acts("c1", "pause", &first);
    held.release();
    desk.until(&first, "paused");
    assert_eq!(desk.acts("c2", "resume", &first)["state"], "active");
    let held = world.gates.reached("after 2");
    let third = desk.call(queue("q2"));
    assert_eq!(third["state"], "held");
    // This comes too early, and it still works once its time has come.
    assert_eq!(code(&desk.acts("c4", "resume", &string(&second["run"]))), "run_open");
    held.release();
    desk.until(&first, "finished");
    let [second, third] = [second, third].map(|queued| string(&queued["run"]));
    for (id, run) in [("t1", &second), ("t2", &third)] {
        assert_eq!(desk.acts(id, "status", run)["state"], "held");
    }
    assert_eq!(code(&desk.acts("c3", "resume", &third)), "run_open");
    for (id, run) in [("c4", &second), ("c5", &third)] {
        assert_eq!(desk.acts(id, "resume", run)["state"], "active");
        desk.until(run, "finished");
    }
    desk.leave();
    assert_eq!(world.effects(), (4, 1));
}

fn a_resume_during_a_pause_comes_too_early() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", QUESTION, false);
    let held = world.gates.reached("after 1");
    desk.acts("c1", "pause", &run);
    let early = desk.acts("c2", "resume", &run);
    assert_eq!((code(&early), &early["retryable"]), ("busy", &json!(true)));
    held.release();
    desk.until(&run, "paused");
    // The same command works once there is something to resume.
    assert_eq!(desk.acts("c2", "resume", &run)["state"], "active");
    desk.until(&run, "finished");
    desk.leave();
    assert_eq!(world.effects(), (2, 1));
}

/// A request that was allowed before is on record by then, and no other one leaves.
fn absence_holds_once_it_is_confirmed() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let (run, _) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("look 2");
    let database = world.database();
    database.execute_batch("BEGIN IMMEDIATE").unwrap();
    held.release();
    // Long enough for the run to be allowed its request and to wait for the database with it.
    std::thread::sleep(Duration::from_millis(300));
    let (sent, answer) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = answer.recv_timeout(Duration::from_millis(700));
            database.execute_batch("ROLLBACK").unwrap();
        });
        assert_eq!(desk.call(json!({"op": "presence", "id": "p1", "present": false}))["state"], "absent");
        let recorded = world.ask("SELECT count(*) FROM dispatch");
        assert_eq!(recorded, 1);
        // By now that thread is done, unless the reply came too early.
        let _ = sent.send(());
        world.until("SELECT status IN ('paused', 'finished') FROM run", 1);
        desk.acts("t1", "status", &run);
        desk.leave();
        // It was on record, but it had not left yet, and nobody has agreed to it any more.
        assert_eq!((world.effects().0, world.ask("SELECT count(*) FROM dispatch WHERE state = 'unsent'")), (0, 1));
    });
}

/// Otherwise the next process would have to read the log first, and what somebody deletes would stay in there.
fn a_session_closes_its_store() {
    let world = World::new();
    let folder = world.scratch.path().join("home/demo-host");
    for (number, prompt) in ["hello", "wait"].into_iter().enumerate() {
        let mut desk = world.desk(&[]);
        let (run, _) = desk.ask(&format!("s{number}"), prompt, false);
        desk.until(&run, "text");
        desk.leave();
        assert!(folder.join("conversations.db").exists() && !folder.join("conversations.db-wal").exists(), "{prompt}");
    }
}

fn an_addition_reaches_the_model_once() {
    let steer = |run: &str| json!({"op": "steer", "id": "c1", "run": run, "prompt": "only over the rationals"});
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("after 1");
    for _ in 0..2 {
        assert_eq!(desk.call(steer(&run))["state"], "amended");
    }
    // It is kept before anybody confirms it.
    assert_eq!(world.ask("SELECT count(*) FROM amendment WHERE dispatch IS NULL"), 1);
    held.release();
    let events = desk.until(&run, "finished");
    assert_eq!(kinds(&events, 2), ["text", "amended", "text", "finished"]);
    assert_eq!(events.iter().find(|event| event["event"] == "amended").unwrap()["text"], "only over the rationals");
    assert_eq!(desk.acts("t1", "status", &run)["amendments"], 1);
    desk.leave();
    assert_eq!(world.effects().0, 2);

    // If the process dies first, the addition does not.
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let (run, _) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("look 2");
    desk.call(steer(&run));
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[]);
    assert_eq!(desk.call(steer(&run))["state"], "amended");
    let more = json!({"op": "steer", "id": "c2", "run": run, "prompt": "and check it"});
    assert_eq!(desk.call(more)["state"], "amended");
    assert_eq!(desk.acts("c3", "resume", &run)["state"], "active");
    desk.until(&run, "finished");
    desk.leave();
    assert_eq!(world.ask("SELECT group_concat(dispatch, '') = '11' FROM amendment"), 1);
    assert_eq!(lock(&world.log).join("\n"), "request 1: 6 items, 3 from the user");
}

fn a_pause_outlives_its_process() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 2")]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    let held = world.gates.reached("after 2");
    assert_eq!(desk.acts("c1", "pause", &run)["state"], "pausing");
    held.release();
    let events = desk.until(&run, "paused");
    assert_eq!(events.last().unwrap()["code"], "held");
    assert!(events.iter().all(|event| event["event"] != "attempt"));
    desk.leave();
    let deadline = world.ask("SELECT deadline FROM run");
    let mut desk = world.desk(&[]);
    desk.call(json!({"op": "attach", "id": "a1", "run": run}));
    desk.until(&run, "paused");
    assert_eq!(world.effects(), (2, 1));
    assert_eq!(desk.acts("c2", "resume", &run)["state"], "active");
    let events = desk.until(&run, "finished");
    kinds(&events, 1);
    let end = events.last().unwrap();
    assert_eq!(json!([end["reason"], end["requests"], end["attempts"]]), json!(["supported", 4, 2]));
    desk.leave();
    assert_eq!((world.effects(), world.ask("SELECT deadline FROM run")), ((4, 2), deadline));
}

fn a_stop_is_the_end() {
    // Right before the next attempt, and then the process dies before it can say so.
    for dies in [false, true] {
        let world = World::new();
        let mut desk = world.desk(&[("HOLD", "after 2")]);
        let (run, conversation) = desk.ask("s1", QUESTION, true);
        let held = world.gates.reached("after 2");
        let queue = json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "hi"});
        let queued = string(&desk.call(queue)["run"]);
        assert_eq!(desk.acts("c1", "stop", &run)["state"], "stopping");
        if dies {
            desk.kill();
            drop(held);
            desk = world.desk(&[]);
        } else {
            held.release();
            desk.until(&run, "finished");
        }
        let status = desk.acts("t1", "status", &run);
        assert_eq!((&status["state"], &status["reason"]), (&json!("finished"), &json!("stopped")));
        assert_eq!(desk.acts("t2", "status", &queued)["state"], "held");
        assert_eq!(desk.acts("c2", "resume", &run)["state"], "finished");
        let dropped = desk.acts("c3", "stop", &queued);
        assert_eq!((&dropped["state"], &dropped["reason"]), (&json!("finished"), &json!("stopped")));
        desk.leave();
        assert_eq!(world.effects(), (2, 1));
    }
}

/// Nobody who has stopped a run finds it waiting later, even if the store could not take that down.
fn a_stop_outlives_a_busy_store_and_its_process() {
    // Nothing has been sent, or nobody knows what has become of it, or it waits for somebody.
    for (point, sent, is_paused) in [("look 2", 0, false), ("after 1", 1, false), ("after 1", 1, true)] {
        let world = World::new();
        let mut desk = world.desk(&[("HOLD", point)]);
        let (run, _) = desk.ask("s1", QUESTION, true);
        let mut held = Some(world.gates.reached(point));
        if is_paused {
            desk.acts("p1", "pause", &run);
            held.take().unwrap().release();
            desk.until(&run, "paused");
        }
        let other = world.database();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        if is_paused {
            assert_eq!(code(&desk.acts("c1", "stop", &run)), "history_busy");
        } else {
            desk.host.send(&json!({"v": 1, "op": "stop", "id": "c1", "run": run}).to_string());
            // Commands are read one after the other, so the stop has arrived by now.
            assert_eq!(code(&desk.acts("x1", "fork", &run)), "unsupported_operation");
        }
        desk.kill();
        drop(held);
        other.execute_batch("ROLLBACK").unwrap();

        let mut desk = world.desk(&[]);
        let after = desk.acts("c2", "resume", &run);
        assert_eq!((&after["state"], &after["reason"]), (&json!("finished"), &json!("stopped")), "{point}");
        let usage = desk.acts("u1", "usage", &run);
        let unresolved = if is_paused { 0 } else { sent };
        assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(sent), &json!(unresolved)));
        desk.leave();
        assert_eq!(world.effects(), (sent, 0));
    }
}

/// The store can be busy for a moment, or for longer than anybody waits for it.
fn a_stop_while_the_store_is_busy_lets_nothing_begin() {
    for is_long in [false, true] {
        let world = World::new();
        let mut desk = world.desk(&[("HOLD", "look 2")]);
        let (run, conversation) = desk.ask("s1", "hello", true);
        let held = world.gates.reached("look 2");
        let queue = json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "hi"});
        let queued = string(&desk.call(queue)["run"]);
        let other = world.database();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        held.release();
        // By now the worker waits to save its first request.
        std::thread::sleep(Duration::from_millis(300));
        desk.host.send(&json!({"v": 1, "op": "stop", "id": "c1", "run": run}).to_string());
        assert_eq!(code(&desk.acts("x1", "fork", &run)), "unsupported_operation");
        // The request, the end of the run and clearing up after it wait for five seconds each.
        std::thread::sleep(if is_long { Duration::from_secs(17) } else { Duration::ZERO });
        other.execute_batch("ROLLBACK").unwrap();
        let end = desk.until(&run, "finished").pop().unwrap();
        assert_eq!(end["reason"], "stopped");
        assert_eq!(desk.acts("c2", "resume", &run)["state"], "finished");
        assert_eq!(desk.acts("t1", "status", &queued)["state"], "held");
        desk.leave();
        assert_eq!(world.effects(), (0, 0));
        assert_eq!(world.ask("SELECT count(*) FROM dispatch WHERE state IN ('sent', 'unknown')"), 0);
    }
}

/// The run was paused when somebody stopped it, and the store has not heard of that yet. Whatever the host does next, it
/// learns that this is over, and it learns that once.
fn a_stop_that_was_only_noted_is_announced() {
    for op in ["stop", "resume", "steer", "start", "queue"] {
        let world = World::new();
        let mut desk = world.desk(&[("HOLD", "after 1")]);
        let (run, conversation) = desk.ask("s1", QUESTION, false);
        let held = world.gates.reached("after 1");
        desk.acts("c1", "pause", &run);
        held.release();
        desk.until(&run, "paused");
        desk.leave();
        let note = world.scratch.path().join("home/demo-host/open").join(&conversation).with_extension("lock");
        std::fs::write(note, world.ask("SELECT key FROM run").to_be_bytes()).unwrap();

        let mut desk = world.desk(&[]);
        let mut command = json!({"op": op, "id": "c2"});
        if let "start" | "queue" = op {
            command["conversation"] = conversation.as_str().into();
        } else {
            command["run"] = run.as_str().into();
        }
        if let "start" | "queue" | "steer" = op {
            command["prompt"] = "hello".into();
        }
        let reply = desk.call(command);
        match op {
            "stop" | "resume" => {
                assert_eq!((&reply["state"], &reply["reason"]), (&json!("finished"), &json!("stopped")));
            }
            "steer" => assert_eq!(code(&reply), "not_active"),
            "start" => assert_eq!(reply["event"], "accepted"),
            _ => assert_eq!(reply["state"], "held"),
        }
        let events = desk.until(&run, "finished");
        assert_eq!((kinds(&events, 3), &events[0]["reason"]), (vec!["finished"], &json!("stopped")), "{op}");
        assert_eq!(desk.acts("c3", "stop", &run)["state"], "finished");
        desk.acts("t1", "status", &run);
        assert_eq!(desk.until(&run, "finished").len(), 1, "{op}");
        if op == "start" {
            // Whoever leaves right away can be faster than its request.
            desk.until(reply["run"].as_str().unwrap(), "finished");
        }
        desk.leave();
        assert_eq!(world.effects().0, if op == "start" { 2 } else { 1 });
    }
}

/// The clerk is still busy with the command that lets the run go on when the next one says that it must not.
fn a_stop_counts_before_its_run_goes_on() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    let held = world.gates.reached("after 1");
    desk.acts("c1", "pause", &run);
    held.release();
    desk.until(&run, "paused");
    desk.leave();

    // A resume asks twice who pays, and the next command does so before it does anything else.
    let mut desk = world.desk(&[("HOLD", "party 2,party 3")]);
    let command = |op: &str, id: &str| json!({"v": 1, "op": op, "id": id, "run": run}).to_string();
    desk.host.send(&command("resume", "c2"));
    let resuming = world.gates.reached("party 2");
    desk.host.send(r#"{"v":1,"op":"list","id":"l1"}"#);
    desk.host.send(&command("stop", "c3"));
    assert_eq!(code(&desk.acts("x1", "fork", &run)), "unsupported_operation");
    resuming.release();
    let looking = world.gates.reached("party 3");
    let end = desk.until(&run, "finished").pop().unwrap();
    assert_eq!((&end["reason"], &end["requests"]), (&json!("stopped"), &json!(1)));
    looking.release();
    assert_eq!(desk.acts("c4", "stop", &run)["reason"], "stopped");
    // It was about this one time. Nothing of it is left for whatever comes next.
    let (next, _) = desk.ask("s2", "hello", false);
    assert_eq!(desk.until(&next, "finished").pop().unwrap()["reason"], "answered");
    desk.leave();
    assert_eq!(world.effects(), (2, 0));
}

/// The question before it is answered, and then it would be its turn.
fn a_stop_that_failed_still_holds() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, conversation) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("after 1");
    let queue = json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "hi"});
    let queued = string(&desk.call(queue)["run"]);
    let other = world.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(code(&desk.acts("c1", "stop", &queued)), "history_busy");
    other.execute_batch("ROLLBACK").unwrap();
    held.release();
    assert_eq!(desk.until(&run, "finished").pop().unwrap()["reason"], "answered");
    assert_eq!(desk.until(&queued, "finished").pop().unwrap()["reason"], "stopped");
    desk.leave();
    assert_eq!(world.effects(), (1, 0));
}

/// Whoever hears that a stop was turned away can decide something else.
fn a_stop_that_was_turned_away_gives_way_to_a_resume() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    let held = world.gates.reached("after 1");
    desk.acts("c1", "pause", &run);
    held.release();
    desk.until(&run, "paused");
    desk.leave();

    let mut desk = world.desk(&[("HOLD", "party 1")]);
    let list = |number: u32| json!({"v": 1, "op": "list", "id": format!("t{number}")}).to_string();
    desk.host.send(&list(0));
    let busy = world.gates.reached("party 1");
    (1..=16).for_each(|number| desk.host.send(&list(number)));
    assert_eq!(code(&desk.acts("c2", "stop", &run)), "busy");
    busy.release();
    while desk.host.event()["id"] != "t16" {}
    desk.acts("c3", "resume", &run);
    assert_eq!(desk.until(&run, "finished").pop().unwrap()["reason"], "supported");
    desk.leave();
}

fn persist_off_outlives_its_process() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "checked 1")]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    let held = world.gates.reached("checked 1");
    let off = json!({"op": "set_persist", "id": "c1", "run": run, "on": false});
    assert_eq!(desk.call(off.clone())["state"], "active");
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[]);
    assert_eq!(desk.acts("t1", "status", &run)["persist"], false);
    // Whoever turns it on again gets no more time than there was.
    let deadline = world.ask("SELECT deadline FROM run");
    assert_eq!(desk.call(json!({"op": "set_persist", "id": "c2", "run": run, "on": true}))["state"], "paused");
    assert_eq!(world.ask("SELECT deadline FROM run"), deadline);
    assert_eq!(desk.call(off)["state"], "active");
    assert_eq!(desk.acts("t2", "status", &run)["persist"], true, "an old command has been carried out again");
    assert_eq!(desk.call(json!({"op": "set_persist", "id": "c3", "run": run, "on": false}))["state"], "paused");
    desk.acts("c4", "resume", &run);
    let end = desk.until(&run, "finished").pop().unwrap();
    assert_eq!(json!([end["reason"], end["requests"], end["attempts"]]), json!(["unverified", 2, 1]));
    desk.leave();
    assert_eq!(world.effects(), (2, 1));
}

fn nobody_there_means_nothing_new() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 2")]);
    let (run, _) = desk.ask("s1", QUESTION, true);
    let held = world.gates.reached("after 2");
    assert_eq!(desk.call(json!({"op": "presence", "id": "p1", "present": false}))["state"], "absent");
    held.release();
    let paused = desk.until(&run, "paused").pop().unwrap();
    assert_eq!(paused["code"], "consent_required");
    // Resuming is not the same as agreeing to that.
    assert_eq!(desk.acts("c1", "resume", &run)["state"], "active");
    desk.events.clear();
    assert_eq!(desk.until(&run, "paused").pop().unwrap()["code"], "consent_required");
    let allow = json!({"op": "allow_background", "id": "c2", "run": run, "seconds": 600});
    assert_eq!(desk.call(allow)["state"], "allowed");
    assert!(desk.acts("t1", "status", &run)["background_until"].is_number());
    desk.leave();
    assert_eq!(world.effects(), (2, 1));
    // The next process has to be told that nobody is there, and it knows about the permission.
    let mut desk = world.desk(&[]);
    desk.call(json!({"op": "presence", "id": "p1", "present": false}));
    desk.acts("c3", "resume", &run);
    assert_eq!(desk.until(&run, "finished").pop().unwrap()["reason"], "supported");
    // It was for that question. The next one needs its own.
    let (next, _) = desk.ask("s2", "hello", false);
    assert_eq!(desk.until(&next, "paused").pop().unwrap()["code"], "consent_required");
    desk.call(json!({"op": "presence", "id": "p2", "present": true}));
    desk.acts("c4", "resume", &next);
    desk.until(&next, "finished");
    desk.leave();
    assert_eq!(world.effects(), (5, 2));
}

fn consent_ends_when_it_should() {
    // Taken back, voided by an addition, and run out: each while the run is held right before its next attempt.
    for case in ["revoked", "amended", "expired", "expired elsewhere"] {
        let world = World::new();
        let mut desk = world.desk(&[("HOLD", "after 2")]);
        let (run, _) = desk.ask("s1", QUESTION, true);
        let held = world.gates.reached("after 2");
        let seconds = if case == "expired" { 1 } else { 600 };
        desk.call(json!({"op": "allow_background", "id": "c1", "run": run, "seconds": seconds}));
        desk.call(json!({"op": "presence", "id": "p1", "present": false}));
        match case {
            "revoked" => assert_eq!(desk.acts("c2", "revoke_background", &run)["state"], "revoked"),
            "amended" => {
                let steer = json!({"op": "steer", "id": "c2", "run": run, "prompt": "over the integers"});
                assert_eq!(desk.call(steer)["state"], "amended");
            }
            "expired" => std::thread::sleep(Duration::from_millis(1100)),
            _ => {
                desk.kill();
                drop(held);
                // The reply was cut off, so there is nothing to go on with. A run that waits shows the same.
                let mut desk = world.desk(&[]);
                desk.call(json!({"op": "presence", "id": "p1", "present": false}));
                let (run, _) = desk.ask("s2", "hello", false);
                desk.until(&run, "paused");
                desk.call(json!({"op": "allow_background", "id": "c3", "run": run, "seconds": 600}));
                desk.leave();
                let mut desk = world.desk(&[("WALL", "601000")]);
                desk.call(json!({"op": "presence", "id": "p1", "present": false}));
                desk.acts("c4", "resume", &run);
                assert_eq!(desk.until(&run, "paused").pop().unwrap()["code"], "consent_required");
                desk.leave();
                assert_eq!(world.effects().0, 2);
                continue;
            }
        }
        held.release();
        assert_eq!(desk.until(&run, "paused").pop().unwrap()["code"], "consent_required", "{case}");
        assert!(desk.acts("t1", "status", &run)["background_until"].is_null() || case == "expired");
        desk.leave();
        assert_eq!(world.effects(), (2, 1), "{case}");
    }
}

fn a_repeated_command_changes_nothing() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", QUESTION, false);
    let held = world.gates.reached("after 1");
    assert_eq!(desk.acts("c1", "pause", &run)["state"], "pausing");
    held.release();
    desk.until(&run, "paused");
    desk.acts("c2", "resume", &run);
    desk.until(&run, "finished");
    desk.leave();
    let mut desk = world.desk(&[]);
    // A host that has heard nothing of all that sends everything again.
    assert_eq!(desk.acts("c1", "pause", &run)["state"], "pausing");
    assert_eq!(desk.acts("c2", "resume", &run)["state"], "active");
    assert_eq!(code(&desk.acts("c2", "stop", &run)), "conflict");
    let mut other = world.desk(&[("PAYER", "somebody-else")]);
    // What has been done already costs nobody anything.
    assert_eq!(other.acts("c2", "resume", &run)["state"], "active");
    assert_eq!(code(&other.acts("c3", "resume", &run)), "payer_changed");
    for op in ["status", "usage", "attach", "stop"] {
        assert_eq!(
            other.acts(&format!("x-{op}"), op, &run)["event"].as_str().map(|event| event == "error"),
            Some(false)
        );
    }
    desk.leave();
    other.leave();
    assert_eq!(world.effects(), (2, 1));
}

fn a_clock_that_goes_back_gives_no_time() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let (run, _) = desk.ask("s1", "hello", true);
    let held = world.gates.reached("look 2");
    desk.kill();
    drop(held);
    let (deadline, seen) = (world.ask("SELECT deadline FROM run"), world.ask("SELECT seen FROM run"));
    assert_eq!(deadline - seen, 900_000);
    // A day earlier, somebody goes on and pauses again. That takes some of the time and gives none.
    let mut desk = world.desk(&[("WALL", "-86400000"), ("HOLD", "during 1")]);
    desk.acts("c1", "resume", &run);
    let held = world.gates.reached("during 1");
    std::thread::sleep(Duration::from_millis(50));
    held.release();
    desk.until(&run, "finished");
    desk.leave();
    assert_eq!(world.ask("SELECT deadline FROM run"), deadline);
    assert!(world.ask("SELECT seen FROM run") >= seen + 50);

    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "look 2")]);
    let (run, _) = desk.ask("s1", "hello", true);
    let held = world.gates.reached("look 2");
    desk.kill();
    drop(held);
    let mut desk = world.desk(&[("WALL", "900000")]);
    desk.acts("c1", "resume", &run);
    let end = desk.until(&run, "finished").pop().unwrap();
    assert_eq!((&end["reason"], &end["code"], &end["requests"]), (&json!("limit"), &json!("time"), &json!(0)));
    desk.leave();
    assert_eq!(world.effects(), (0, 0));
}

fn a_panic_leaves_a_conversation_behind() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (run, conversation) = desk.ask("s1", "panic", false);
    let end = desk.until(&run, "finished").pop().unwrap();
    assert_eq!((&end["reason"], &end["code"]), (&json!("interrupted"), &json!("request_unresolved")));
    let next = desk.call(json!({"op": "start", "id": "s2", "prompt": "hello", "conversation": conversation}));
    desk.until(&string(&next["run"]), "finished");
    desk.leave();
    assert!(!lock(&world.log).concat().contains("private words"));
}

fn a_store_that_cannot_be_read_is_left_alone() {
    for (change, code) in
        [("PRAGMA user_version = 99", "history_newer"), ("PRAGMA application_id = 7", "history_damaged")]
    {
        let world = World::new();
        world.desk(&[]).leave();
        world.database().execute_batch(change).unwrap();
        let path = world.scratch.path().join("home/demo-host/conversations.db");
        let before = std::fs::read(&path).unwrap();
        let mut host = world.start(&[]);
        host.send(HELLO);
        let ready = format!(
            r#"{{"v":1,"event":"ready","id":"h1","demo":true,"durable":false,"auth_methods":[],"capabilities":["shutdown"],"code":"{code}"}}"#
        );
        assert_eq!(host.line(), ready);
        // Nobody who asked for a saved conversation gets one that is not.
        for op in ["start", "list"] {
            host.send(&json!({"v": 1, "op": op, "id": "s1", "prompt": "hello"}).to_string());
            assert_eq!(self::code(&host.event()), code);
        }
        host.send(r#"{"v":1,"op":"shutdown","id":"q1"}"#);
        assert_eq!(host.event()["state"], "closing");
        let (status, log) = host.end();
        assert_eq!((status.code(), log.as_str()), (Some(0), ""));
        assert!(std::fs::read(&path).unwrap() == before, "{code}");
    }
}

fn a_store_that_is_busy_is_worth_another_try() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    let other = world.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = json!({"op": "start", "id": "s1", "prompt": "hello"});
    let refused = desk.call(start.clone());
    assert_eq!((code(&refused), &refused["retryable"]), ("history_busy", &json!(true)));
    // Reading goes on, and nothing was accepted.
    assert_eq!(desk.call(json!({"op": "list", "id": "l1"}))["conversations"], json!([]));
    other.execute_batch("ROLLBACK").unwrap();
    let accepted = desk.call(start);
    assert_eq!((&accepted["event"], &accepted["state"]), (&json!("accepted"), &Value::Null));
    desk.until(&string(&accepted["run"]), "finished");
    desk.leave();
    assert_eq!((world.effects().0, world.ask("SELECT count(*) FROM run")), (1, 1));
}

fn a_command_reaches_a_run_that_begins_meanwhile() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1,before 2,party 3")]);
    let (first, conversation) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("after 1");
    let queue = json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": QUESTION, "persist": true});
    let second = string(&desk.call(queue)["run"]);
    // The run is only queued when somebody turns this off, and it has begun before that is looked into.
    desk.host.send(&json!({"v": 1, "op": "set_persist", "id": "c1", "run": second, "on": false}).to_string());
    let command = world.gates.reached("party 3");
    held.release();
    let begun = world.gates.reached("before 2");
    command.release();
    loop {
        let event = desk.host.event();
        if event["id"] == "c1" {
            assert_eq!(event["state"], "active");
            break;
        }
        desk.events.push(event);
    }
    begun.release();
    let end = desk.until(&second, "finished").pop().unwrap();
    assert_eq!(json!([end["reason"], end["requests"], end["attempts"]]), json!(["unverified", 2, 1]));
    desk.until(&first, "finished");
    desk.leave();
}

fn a_command_that_could_not_be_kept_counts_once() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("after 1");
    world.until("SELECT seq FROM run", 2);
    let other = world.database();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let steer = json!({"v": 1, "op": "steer", "id": "c1", "run": run, "prompt": "over the rationals"});
    let refused = desk.call(steer.clone());
    assert_eq!((code(&refused), &refused["retryable"]), ("history_busy", &json!(true)));
    // By then the process is trying again on its own, and it fails once more while this command waits.
    std::thread::sleep(Duration::from_millis(500));
    desk.host.send(&steer.to_string());
    std::thread::sleep(Duration::from_millis(6000));
    other.execute_batch("ROLLBACK").unwrap();
    let mut reply = desk.host.event();
    while reply["event"] == "error" {
        assert_eq!(reply["retryable"], true, "{reply}");
        reply = desk.call(steer.clone());
    }
    assert_eq!(reply["state"], "amended");
    held.release();
    let end = desk.until(&run, "finished").pop().unwrap();
    assert_eq!(json!([end["reason"], end["requests"]]), json!(["answered", 2]));
    assert_eq!(world.ask("SELECT count(*) FROM amendment"), 1);
    desk.leave();
}

fn a_pause_holds_what_is_queued() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (first, conversation) = desk.ask("s1", "hello", false);
    let held = world.gates.reached("after 1");
    let queue = json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "hi"});
    let second = string(&desk.call(queue)["run"]);
    assert_eq!(desk.acts("c1", "pause", &first)["state"], "pausing");
    held.release();
    // There was nothing left to wait with, except for what comes next.
    assert_eq!(desk.until(&first, "finished").pop().unwrap()["reason"], "answered");
    desk.leave();
    let mut desk = world.desk(&[]);
    assert_eq!(desk.acts("t1", "status", &second)["state"], "held");
    desk.leave();
    assert_eq!(world.effects().0, 1);
}

fn attaching_again_begins_again() {
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (run, _) = desk.ask("s1", "flood", false);
    world.gates.reached("flooding").release();
    world.until("SELECT seq > 200 FROM run", 1);
    desk.acts("c1", "stop", &run);
    desk.until(&run, "finished");
    desk.leave();
    // The second one comes while a lot of what the first one wanted is still on its way.
    let mut desk = world.desk(&[]);
    let attach = |id: &str, after: u64| json!({"v": 1, "op": "attach", "id": id, "run": run, "after_seq": after});
    desk.host.send(&attach("a1", 100).to_string());
    desk.host.send(&attach("a2", 0).to_string());
    while desk.host.event()["id"] != "a2" {}
    kinds(&desk.until(&run, "finished"), 1);
    desk.leave();
}

fn a_run_that_ends_says_so() {
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "after 1")]);
    let (run, _) = desk.ask("s1", QUESTION, false);
    let held = world.gates.reached("after 1");
    desk.acts("c1", "pause", &run);
    held.release();
    desk.until(&run, "paused");
    assert_eq!(desk.acts("c2", "stop", &run)["state"], "finished");
    let events = desk.until(&run, "finished");
    kinds(&events, 2);
    assert_eq!(events.last().unwrap()["reason"], "stopped");
    desk.leave();
}

fn whoever_watches_hears_about_a_dead_process() {
    let world = World::new();
    let mut first = world.desk(&[("HOLD", "during 1")]);
    let (run, _) = first.ask("s1", "hello", false);
    let held = world.gates.reached("during 1");
    let mut second = world.desk(&[]);
    second.call(json!({"op": "attach", "id": "a1", "run": run}));
    second.until(&run, "text");
    first.kill();
    drop(held);
    let end = second.until(&run, "finished").pop().unwrap();
    assert_eq!((&end["reason"], &end["code"]), (&json!("interrupted"), &json!("request_unresolved")));
    second.leave();
}

fn two_that_say_the_same_at_once_get_one_run() {
    let world = World::new();
    let (mut first, mut second) = (world.desk(&[]), world.desk(&[]));
    for round in 0..20 {
        let start = json!({"v": 1, "op": "start", "id": format!("s{round}"), "prompt": "hello"});
        let mut runs = Vec::new();
        first.host.send(&start.to_string());
        second.host.send(&start.to_string());
        for desk in [&mut first, &mut second] {
            let mut reply = loop {
                let event = desk.host.event();
                if event["id"] == start["id"] {
                    break event;
                }
            };
            while reply["event"] == "error" {
                assert_eq!(reply["retryable"], true, "{reply}");
                reply = desk.call(start.clone());
            }
            runs.push(string(&reply["run"]));
        }
        assert_eq!(runs[0], runs[1]);
        world.until("SELECT count(*) FROM run WHERE status <> 'finished'", 0);
        assert_eq!(world.ask("SELECT count(*) FROM run"), round + 1);
    }
    first.leave();
    second.leave();
}

fn a_host_that_leaves_interrupts_its_run() {
    // In the middle of a reply nobody can tell what became of it.
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (run, _) = desk.ask("s1", "wait", false);
    desk.until(&run, "text");
    assert_eq!(desk.note(), Some(0));
    drop(desk);
    let mut desk = world.desk(&[]);
    assert_eq!(desk.acts("t1", "status", &run)["code"], "request_unresolved");
    desk.leave();
    assert_eq!(world.effects().0, 1);

    // Between two steps, everything is still open.
    let world = World::new();
    let mut desk = world.desk(&[("HOLD", "checked 1")]);
    let (run, _) = desk.ask("s1", QUESTION, false);
    let held = world.gates.reached("checked 1");
    drop(desk.host.stdin.take());
    std::thread::sleep(Duration::from_millis(100));
    held.release();
    assert_eq!(desk.note(), Some(0));
    drop(desk);
    let mut desk = world.desk(&[]);
    let status = desk.acts("t1", "status", &run);
    assert_eq!((&status["state"], &status["code"]), (&json!("paused"), &json!("interrupted")));
    desk.acts("c1", "resume", &run);
    desk.until(&run, "finished");
    desk.leave();
    assert_eq!(world.effects(), (2, 1));
}

/// The bytes that a process has read from files and pipes so far.
#[cfg(windows)]
#[allow(unsafe_code)]
fn bytes_read(child: &std::process::Child) -> u64 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
    let mut counters = IO_COUNTERS::default();
    // SAFETY: the handle belongs to the child for as long as that lives, and `counters` outlives the call.
    assert_ne!(unsafe { GetProcessIoCounters(child.as_raw_handle(), &mut counters) }, 0);
    counters.ReadTransferCount
}

/// Three entries of the history for each question, and an answer of about two kilobytes.
#[cfg(windows)]
fn a_long_conversation_is_only_read_where_somebody_looks() {
    const RUNS: i64 = 3334;
    let world = World::new();
    let mut desk = world.desk(&[]);
    let (first, conversation) = desk.ask("s1", "hello", false);
    desk.until(&first, "finished");
    desk.leave();
    world
        .database()
        .execute_batch(&format!(
            "BEGIN;
            CREATE TEMP TABLE number AS WITH RECURSIVE counted(n) AS (SELECT 2 UNION ALL SELECT n + 1 FROM counted
                WHERE n < {RUNS}) SELECT n FROM counted;
            INSERT INTO run (key, id, conversation, submission, request, status, reason, generation, persist,
                max_requests, seen, work, attempts, seq, created, prompt)
                SELECT n, 'r' || n, 1, 'x' || n, '[]', 'finished', 'answered', 1, 0, 24, 1, '{{}}', 1, 3, 1,
                'question ' || n || hex(zeroblob(200)) FROM number;
            INSERT INTO event SELECT n, 1, '{{\"event\":\"accepted\"}}' FROM number;
            INSERT INTO event SELECT n, 2, '{{\"event\":\"text\",\"delta\":\"' || hex(zeroblob(1000)) || '\"}}' FROM number;
            INSERT INTO event SELECT n, 3, '{{\"event\":\"finished\",\"reason\":\"answered\"}}' FROM number;
            INSERT INTO item (conversation, number, kind, call, body) SELECT 1, n * 3, 'user', NULL, 'question ' || n FROM number;
            INSERT INTO item (conversation, number, kind, call, body) SELECT 1, n * 3 + 1, 'model', NULL, '[\"' || hex(zeroblob(1000)) || '\"]' FROM number;
            INSERT INTO item (conversation, number, kind, call, body) SELECT 1, n * 3 + 2, 'guidance', NULL, 'a note' FROM number;
            INSERT INTO dispatch (run, number, attempt, items, state, sent, input, output)
                SELECT n, 1, 1, n * 3, 'answered', 1, 100, 10 FROM number;
            UPDATE conversation SET items = {RUNS} * 3 + 2;
            COMMIT; PRAGMA wal_checkpoint(TRUNCATE);"
        ))
        .unwrap();
    let items = world.ask("SELECT count(*) FROM item");
    let size = world.scratch.path().join("home/demo-host/conversations.db").metadata().unwrap().len();
    assert!(items > 10_000 && size > 10_000_000, "{items} entries, {size} bytes");

    let mut desk = world.desk(&[]);
    let begun = bytes_read(&desk.host.child);
    assert!(begun < 100_000, "opening the store has read {begun} bytes");
    let read = |desk: &mut Desk, command: Value| {
        let before = bytes_read(&desk.host.child);
        let reply = desk.call(command);
        (reply, bytes_read(&desk.host.child) - before)
    };
    let (list, bytes) = read(&mut desk, json!({"op": "list", "id": "l1"}));
    assert_eq!(list["conversations"].as_array().unwrap().len(), 1);
    assert!(bytes < 50_000, "the list has read {bytes} bytes");
    let (page, bytes) = read(&mut desk, json!({"op": "history", "id": "h2", "conversation": conversation}));
    assert_eq!(page["events"].as_array().unwrap().len(), 100);
    // Three times as many questions do not change this. The file has more than ten times as much.
    assert!(bytes < 1_000_000, "a page has read {bytes} bytes");
    let run = format!("r{RUNS}");
    let (attached, bytes) = read(&mut desk, json!({"op": "attach", "id": "a1", "run": run, "after_seq": 2}));
    assert_eq!((&attached["seq"], kinds(&desk.until(&run, "finished"), 3)), (&json!(3), vec!["finished"]));
    assert!(bytes < 50_000, "the end of a run has read {bytes} bytes");
    // The model gets a record of it.
    let start = json!({"op": "start", "id": "s2", "conversation": conversation, "prompt": "hello"});
    let (accepted, bytes) = read(&mut desk, start);
    // Only the end of it, and that only once.
    assert!(bytes < size / 3, "the question has read {bytes} of {size} bytes");
    let run = string(&accepted["run"]);
    desk.until(&run, "finished");
    let start = json!({"op": "start", "id": "s3", "conversation": conversation, "prompt": "wait"});
    let (accepted, bytes) = read(&mut desk, start);
    assert!(bytes < 200_000, "another question has read {bytes} bytes");
    let run = string(&accepted["run"]);
    desk.until(&run, "text");
    let start = Instant::now();
    desk.acts("c1", "stop", &run);
    desk.until(&run, "finished");
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    desk.leave();
    let log = lock(&world.log).clone();
    // The record and the question, and then the answer and the next question with its note.
    assert!(log[log.len() - 2].ends_with("2 from the user"), "{log:?}");
    assert!(log[log.len() - 1].ends_with("3 from the user"), "{log:?}");
    let all = format!("SELECT count(*) FROM item WHERE number <= {}", RUNS * 3 + 2);
    assert_eq!(world.ask(&all), items, "nothing is ever taken out of the history");
}
