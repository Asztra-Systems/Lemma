//! Long work with every connection: what a model still knows after several new windows, a restart and a change to the
//! question, what its answers are worth, and what all of that may cost.
//!
//! A window is full once a provider says how much it has read, so the server decides when a new one begins.

use lemma::engine::Checker;
use rusqlite::Connection;
use support::dialect::{EVIDENCE, QUESTION, RING};
use support::fibers::{FIBERS, Fibers, PROOF, TOOL};

use super::ring::{Bench, EVERYBODY, Who, thoughtful, words};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    an_objection_outlives_two_windows_and_a_new_process,
    notes_never_use_up_a_run,
    notes_before_the_work_change_nothing,
    a_provider_that_takes_no_restriction_is_asked_without,
    a_long_run_sends_everything_once_and_in_the_same_place,
    a_changed_hypothesis_leaves_nothing_supported,
    stopping_before_a_new_window_sends_nothing_more,
    only_a_whole_argument_about_the_fibers_counts,
    the_fibers_are_compared_with_a_checked_argument,
    an_answer_is_worth_what_supports_it,
    a_dollar_limit_holds_for_every_key,
    a_request_at_another_price_is_not_forgotten,
    a_request_without_an_end_keeps_its_money,
];

/// More than any model reads.
const FULL: u64 = 1_100_000;

/// Something that is worth leaving out.
fn long(text: &str) -> String {
    format!("{text} {}", "And so on. ".repeat(600))
}

const PROBLEM: &str = "Is every idempotent of R/N the image of an idempotent of R?";
const OBJECTION: &str = "Counterexample to step 3: take R = ℤ/12.";
const SIGNATURE: &str = "U1lOVEhFVElDLU9OTFktVFJBQ0UtMDM=";

/// An answer that nobody knew when this was compiled.
fn turn(text: &str, calls: &[(&'static str, &'static str, Value)], read: u64) -> Turn {
    let leak = |text: String| -> &'static [&'static str] { vec![&*text.leak()].leak() };
    let calls: Vec<_> = calls.iter().map(|(id, name, arguments)| (*id, *name, leak(arguments.to_string()))).collect();
    let text = if text.is_empty() { &[][..] } else { leak(text.to_owned()) };
    Turn { text, calls: calls.leak(), tokens: (read, 10) }
}

fn report(status: &str, addressed: Value) -> (&'static str, &'static str, Value) {
    ("done", "report", json!({"status": status, "addressed": addressed}))
}

fn database(bench: &Bench) -> Connection {
    Connection::open(bench.world.home().join("ring/conversations.db")).unwrap()
}

/// The number that the last addition has, as the model is told.
pub fn item(body: &Value) -> u64 {
    let text = body.to_string();
    text.rsplit_once("It is item ").unwrap().1.split('.').next().unwrap().parse().unwrap()
}

/// Whether the question and the objection are there word for word, each of them once.
fn holds_both(dialect: Dialect, body: &Value) -> bool {
    (dialect.asks(body, PROBLEM), dialect.asks(body, OBJECTION)) == (1, 1)
}

fn an_objection_outlives_two_windows_and_a_new_process() {
    for who in EVERYBODY {
        for is_killed in [false, true] {
            let gate = Gate::new();
            let held = gate.clone();
            let bench = Bench::new(*who, move |dialect, body, reply| {
                if dialect.asks(body, PROBLEM) == 0 {
                    return dialect.play(reply, &words(&["Noted."]));
                }
                let full = |text: &str| {
                    let turn = turn(&long(text), &[], FULL);
                    if dialect == Dialect::Messages { thoughtful(&turn) } else { dialect.events(&turn) }
                };
                let text = body.to_string();
                let answer = if dialect.asks(body, OBJECTION) == 0 {
                    // The objection arrives while this is on its way.
                    held.hold();
                    full("Step 3 lifts them one by one.")
                } else if text.contains("you have not said how you dealt with that") {
                    let addressed = json!([{"item": item(body), "how": "ℤ/12 has 0, 1, 4 and 9, and step 3 holds."}]);
                    dialect.events(&turn("Yes, also for ℤ/12.", &[report("complete", addressed)], 10))
                } else if text.contains("Step 3 is fine.") {
                    // By now it has forgotten what it was told.
                    held.hold();
                    dialect.events(&turn("Yes.", &[report("complete", json!([]))], 10))
                } else {
                    held.hold();
                    full("Step 3 is fine.")
                };
                dialect.send(reply, &answer);
            });
            let mut desk = bench.desk(&[]);
            let mut place = json!({});
            for number in 0..20 {
                let run = desk.ask(&format!("f{number}"), &format!("fact {number}"), place.clone());
                desk.until(&run, "finished");
                place = json!({"conversation": desk.conversation(&run)});
            }
            let items = || database(&bench).query_row("SELECT items FROM conversation", [], |row| row.get::<_, i64>(0));
            assert_eq!(items(), Ok(41));
            let before = bench.bodies().len();
            let mut ask = place.clone();
            ask["persist"] = true.into();
            let run = desk.ask("s1", PROBLEM, ask.clone());
            gate.reached(1);
            desk.call(json!({"op": "steer", "id": "t1", "run": run, "prompt": OBJECTION}));
            gate.open();
            // The first new window.
            gate.reached(2);
            if !is_killed {
                desk.act("pause", &run);
                gate.open();
                assert_eq!(desk.until(&run, "paused")["code"], "held");
                desk.leave();
            } else {
                gate.open();
                gate.reached(3);
                desk.kill();
                gate.open();
            }
            let mut desk = bench.desk(&[]);
            let run = if is_killed {
                let status = desk.act("status", &run);
                assert_eq!(status["code"], "request_unresolved", "{status}");
                // Nobody sends that again. The next question gets what was still open.
                let mut last = place.clone();
                last["persist"] = true.into();
                desk.ask("s2", PROBLEM, last)
            } else {
                desk.call(json!({"op": "attach", "id": "a1", "run": run}));
                assert_eq!(desk.act("resume", &run)["state"], "active");
                run
            };
            gate.reached(if is_killed { 4 } else { 3 });
            gate.open();
            let end = desk.until(&run, "finished");
            assert_eq!(end["reason"], "answered", "{who:?}: {end}");
            // In a later question nobody has to deal with it, and until somebody does it stays open.
            let dealt = desk.events.iter().filter(|event| event["event"] == "addressed").count();
            assert_eq!(dealt, usize::from(!is_killed), "{:?}", desk.events);
            desk.leave();

            let bodies = bench.bodies().split_off(before);
            let dialect = who.dialect();
            assert_eq!(dialect.asks(&bodies[0], OBJECTION), 0);
            for body in &bodies[1..] {
                assert_eq!(dialect.asks(body, OBJECTION).max(body.to_string().matches(OBJECTION).count().min(1)), 1);
            }
            for body in &bodies[1..3] {
                assert!(holds_both(dialect, body), "{who:?}: {body}");
                // A new window begins without thoughts that belong to another one.
                assert!(!body.to_string().contains(SIGNATURE), "{body}");
                assert_eq!(dialect.asks(body, "fact 0"), 0);
            }
            let look = database(&bench);
            let kept = |sql: &str| look.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
            assert!(kept("SELECT window FROM conversation") > 41);
            assert_eq!(kept("SELECT open = '[]' FROM conversation"), i64::from(!is_killed));
            assert_eq!(kept("SELECT count(*) FROM item WHERE body = 'fact 0'"), 1, "the history is complete");
        }
    }
}

const AGAIN: &str = "Lemma note: your last replies have kept notes or called tools without getting any further.";
const LAST: &str = "Lemma note: this is the last request that this question has for now";

fn note(number: usize) -> Turn {
    let calls = [("n", "note", json!({"text": format!("Lifting is still open, note {number}.")}))];
    let calls = calls.map(|(_, tool, arguments)| (&*format!("n{number}").leak(), tool, arguments));
    turn("", &calls, 100)
}

/// For each request, whether it has allowed no tool.
fn withheld(bodies: &[Value]) -> String {
    bodies.iter().map(|body| if body.get("tool_choice").is_some() { 'w' } else { '.' }).collect()
}

/// A model that wanted to keep 24 notes in a row used up 24 requests with them once, and said nothing.
fn notes_never_use_up_a_run() {
    for who in EVERYBODY {
        for obeys in [true, false] {
            let bench = Bench::new(*who, move |dialect, body, reply| {
                let number = dialect.results(body).len();
                let is_bound = obeys && body.get("tool_choice").is_some();
                let answer = if is_bound {
                    turn(&format!("Lifting works for {number} idempotents that commute with each other."), &[], 100)
                } else {
                    note(number)
                };
                dialect.play(reply, &answer);
            });
            let mut desk = bench.desk(&[]);
            let run = desk.ask("s1", PROBLEM, json!({"persist": true, "limits": {"requests": 24}}));
            let end = desk.until(&run, "finished");
            let bodies = bench.bodies();
            // Whoever does what it is told has six attempts in 24 requests. Nobody else goes on for long.
            let (told, last) = if obeys {
                ("...w".repeat(6), ("limit", "requests"))
            } else {
                ("...ww".into(), ("blocked", "no_progress"))
            };
            assert_eq!(withheld(&bodies), told, "{who:?}: {end}");
            assert_eq!((&end["reason"], &end["code"]), (&json!(last.0), &json!(last.1)), "{end}");
            assert_eq!(end["attempts"], if obeys { 6 } else { 1 }, "{end}");
            let last = bodies.last().unwrap().to_string();
            // The last one of all says so instead, because there are no tools afterwards.
            assert_eq!(last.matches(AGAIN).count(), if obeys { 5 } else { 1 });
            assert_eq!(last.matches(LAST).count(), usize::from(obeys));
            // The tools are offered in every request, so nobody has to read them again.
            assert!(bodies.iter().all(|body| who.dialect().offered(body) == who.dialect().offered(&bodies[0])));
            let shown = desk.events.iter().filter(|event| event["event"] == "withheld").count();
            assert_eq!(shown, told.split('.').filter(|part| part.starts_with('w')).count());
            // What it has noted outlives the run, and so does everything that it said.
            let look = database(&bench);
            let kept: String = look.query_row("SELECT notes FROM conversation", [], |row| row.get(0)).unwrap();
            assert!(kept.starts_with("Lifting is still open, note "), "{kept}");
            desk.leave();
        }
    }
}

fn notes_before_the_work_change_nothing() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            let number = dialect.results(body).len();
            let said = body.to_string().matches("Not yet, but step ").count();
            let answer = match (number, said) {
                (0 | 1, _) => note(number),
                (_, 14) => turn("Yes.", &[report("complete", json!([]))], 100),
                (_, said) => turn(&format!("Not yet, but step {said} holds."), &[], 100),
            };
            dialect.play(reply, &answer);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", PROBLEM, json!({"persist": true}));
        assert_eq!(desk.end(&run), json!(["answered", 17, 0, 15]), "{who:?}");
        assert!(desk.events.iter().all(|event| event["event"] != "withheld"));
        desk.leave();
        let bodies = bench.bodies();
        assert_eq!(withheld(&bodies), ".".repeat(17));
        assert!(!bodies.last().unwrap().to_string().contains(AGAIN));
    }
}

/// Nobody has tried yet whether a plan takes this field. If it says that it does not, the work goes on without it.
fn a_provider_that_takes_no_restriction_is_asked_without() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            if body.get("tool_choice").is_some() {
                let error = json!({"code": "unsupported_parameter", "param": "tool_choice", "message": "SECRET"});
                return reply.full(400, &[], &json!({"error": error}).to_string());
            }
            if body.to_string().contains(AGAIN) {
                return dialect.play(reply, &turn("Yes.", &[report("complete", json!([]))], 100));
            }
            dialect.play(reply, &note(dialect.results(body).len()));
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", PROBLEM, json!({"persist": true}));
        // Anthropic names no field, so nobody can tell what it has turned down.
        let is_named = who.dialect() == Dialect::Responses;
        let end = if is_named { json!(["answered", 5, 0, 1]) } else { json!(["failed", 4, 0, 1]) };
        assert_eq!(desk.end(&run), end, "{who:?}");
        let usage = desk.usage(&run);
        assert_eq!((&usage["unresolved"], &usage["unknown"]["requests"]), (&json!(0), &json!(0)), "{usage}");
        desk.leave();
        assert_eq!(withheld(&bench.bodies()), if is_named { "...w." } else { "...w" });
    }
}

/// Everything in a request, in the order in which a provider reads it. What is not part of the conversation comes first.
fn parts(dialect: Dialect, body: &Value) -> Vec<Value> {
    let mut rest = body.clone();
    if dialect == Dialect::Responses {
        let input = rest.as_object_mut().unwrap().remove("input").unwrap();
        return std::iter::once(rest).chain(input.as_array().unwrap().iter().cloned()).collect();
    }
    let messages = rest.as_object_mut().unwrap().remove("messages").unwrap();
    assert!(rest["system"].is_string() && rest["tools"].is_array(), "{rest}");
    let blocks = messages.as_array().unwrap().iter().flat_map(|message| {
        let role = &message["role"];
        message["content"].as_array().unwrap().iter().map(move |block| json!([role, block]))
    });
    std::iter::once(rest).chain(blocks).collect()
}

/// The answer with thoughts before it, sealed in a way that no other answer has.
fn sealed(dialect: Dialect, turn: &Turn, seal: &str) -> Vec<Value> {
    if dialect == Dialect::Messages {
        let events = json!(thoughtful(turn)).to_string().replace(SIGNATURE, seal);
        return serde_json::from_str(&events).unwrap();
    }
    let mut events = dialect.events(turn);
    for event in &mut events {
        if let Some(index) = event.get_mut("output_index") {
            *index = (index.as_u64().unwrap() + 1).into();
        }
    }
    let thought = json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": seal});
    // The end of a response repeats all of it.
    events.last_mut().unwrap()["response"]["output"].as_array_mut().unwrap().insert(0, thought.clone());
    events.insert(1, json!({"type": "response.output_item.done", "output_index": 0, "item": thought}));
    events
}

/// Every request pays for all that was said before, so nothing may be in there twice, and nothing may change its place:
/// a provider only finds what it has read before if it begins in the same way.
fn a_long_run_sends_everything_once_and_in_the_same_place() {
    const REQUESTS: usize = 50;
    let seal = |number: usize| format!("SEAL{number:02}{}", "A".repeat(2_000));
    for who in EVERYBODY {
        let bench = Bench::new(*who, move |dialect, body, reply| {
            let number = body.to_string().matches("SEAL").count();
            let text = format!("Not yet, but step {number:02} holds: {}", "lorem ipsum ".repeat(100));
            // Now and then it keeps a note next to its work.
            let calls = [(&*format!("n{number}").leak(), "note", json!({"text": format!("Step {number:02}.")}))];
            let calls = if number % 7 == 3 { &calls[..] } else { &[] };
            let read = 1_000 + 500 * number as u64;
            dialect.send(reply, &sealed(dialect, &turn(&text, calls, read), &seal(number)));
        });
        let mut desk = bench.desk(&[]);
        let limits = json!({"requests": REQUESTS});
        let run = desk.ask("s1", PROBLEM, json!({"persist": true, "limits": limits}));
        let end = desk.until(&run, "finished");
        assert_eq!((&end["code"], &end["requests"]), (&json!("requests"), &json!(REQUESTS)), "{who:?}: {end}");
        // The next question in the same conversation goes on from there.
        let place = json!({"conversation": desk.conversation(&run)});
        let next = desk.ask("s2", "And over 𝔽₂?", place);
        desk.until(&next, "finished");
        let used = desk.usage(&run)["tokens"]["input"].clone();
        desk.leave();
        let (dialect, bodies) = (who.dialect(), bench.bodies());
        // What the run has read is the sum of what its requests have, and not what is in the conversation.
        assert_eq!(used, (0..REQUESTS).map(|number| 1_000 + 500 * number).sum::<usize>());
        assert_eq!(bodies.len(), REQUESTS + 1);
        for pair in bodies.windows(2) {
            let (before, after) = (parts(dialect, &pair[0]), parts(dialect, &pair[1]));
            assert_eq!(after[..before.len()], before, "{who:?}: something has moved");
        }
        let last = bodies[REQUESTS].to_string();
        for number in 0..REQUESTS {
            assert_eq!(last.matches(&seal(number)).count(), 1, "{who:?}: thoughts {number}");
            assert_eq!(last.matches(&format!("step {number:02} holds")).count(), 1, "{who:?}: answer {number}");
        }
        assert_eq!((dialect.asks(&bodies[REQUESTS], PROBLEM), last.matches("Persist is on").count()), (1, 1));
        // Each request adds what the last answer was and a short note, so the size grows by the same amount each time.
        let sizes: Vec<_> = bodies[..REQUESTS].iter().map(|body| body.to_string().len()).collect();
        let grown: Vec<_> = sizes.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let (least, most) = (grown.iter().min().unwrap(), grown.iter().max().unwrap());
        assert!(*least > 3_200 && *most < 4_800, "{who:?}: from {least} to {most} bytes");
    }
}

fn a_changed_hypothesis_leaves_nothing_supported() {
    const CHANGED: &str = "Now over 𝔽₂ instead of ℚ.";
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            let text = body.to_string();
            let claim = format!("x works. Evidence: {EVIDENCE}");
            if dialect.asks(body, CHANGED) == 1 {
                let addressed = json!([{"item": item(body), "how": "The square of x is still 0."}]);
                return dialect.play(reply, &turn(&claim, &[report("complete", addressed)], 10));
            }
            if !text.contains(EVIDENCE) {
                return dialect.play(reply, &RING[2]);
            }
            // This answers a question that has changed in the meantime.
            held.hold();
            dialect.play(reply, &turn(&long(&claim), &[report("complete", json!([]))], FULL));
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, json!({"persist": true}));
        gate.reached(1);
        desk.call(json!({"op": "steer", "id": "t1", "run": run, "prompt": CHANGED}));
        gate.open();
        let end = desk.until(&run, "finished");
        assert!(end["reason"] != "supported" && end.get("evidence").is_none(), "{who:?}: {end}");
        desk.leave();
        let last = bench.bodies().pop().unwrap().to_string();
        assert!(last.contains("What checks had found before the user changed the question"), "{last}");
        assert_eq!(bench.effects(), 1);
    }
}

fn stopping_before_a_new_window_sends_nothing_more() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, _, reply| {
            held.hold();
            dialect.play(reply, &turn("Not yet.", &[], FULL));
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", PROBLEM, json!({"persist": true}));
        gate.reached(1);
        desk.act("stop", &run);
        gate.open();
        assert_eq!(desk.until(&run, "finished")["reason"], "stopped", "{who:?}");
        desk.leave();
        assert_eq!(bench.bodies().len(), 1);
        let windows = database(&bench).query_row("SELECT window FROM conversation", [], |row| row.get::<_, i64>(0));
        assert_eq!(windows, Ok(0));
    }
}

fn whole() -> Value {
    json!({"y": [0, 0, 1], "nilpotent": [0, 1], "factors": [[-1, 1], [1, 1]], "cofactors": [[-1], [1]], "unit": 2})
}

fn only_a_whole_argument_about_the_fibers_counts() {
    let accepted = Fibers.check(&whole().to_string());
    assert_eq!((accepted.accepted, accepted.evidence.as_deref()), (true, Some(PROOF)));
    // The same with another element, and with the factors the other way round.
    let mut other = whole();
    (other["nilpotent"], other["factors"], other["unit"]) = (json!([0, -3]), json!([[1, 1], [-1, 1]]), json!(-2));
    assert!(Fibers.check(&other.to_string()).accepted);
    for (field, value) in [
        // Each fiber has its own point there, but this is no map for both.
        ("y", json!([0])),
        ("y", json!([0, 1])),
        // This is x² at 0 and at 1, and nowhere else.
        ("y", json!([0, 0, 0, 0, 1])),
        ("nilpotent", json!([0])),
        // Its square is so large that it could look like nothing.
        ("nilpotent", json!([i64::MIN, 1])),
        ("nilpotent", json!([0, 0, 1])),
        ("nilpotent", json!([1, 1])),
        ("factors", json!([[0, 1], [0, 1]])),
        ("factors", json!([[1], [-1, 0, 1]])),
        // Leading zeros do not make 1 a factor.
        ("factors", json!([[1, 0], [-1, 0, 1]])),
        ("factors", json!([[1, 1], [1, 1]])),
        ("cofactors", json!([[1], [1]])),
        ("cofactors", json!([[], []])),
        ("unit", json!(0)),
        ("unit", json!(1)),
    ] {
        let mut wrong = whole();
        wrong[field] = value;
        let checked = Fibers.check(&wrong.to_string());
        assert!(!checked.accepted && checked.evidence.is_none() && !checked.failed, "{wrong}");
    }
    let points = json!({"points_at_0": 1, "points_at_1": 2});
    for nonsense in [points.to_string(), "{}".into(), "no".into(), json!({"y": [0, 0, 1]}).to_string()] {
        let checked = Fibers.check(&nonsense);
        assert!(!checked.accepted && checked.failed, "{nonsense}");
    }
}

fn the_fibers_are_compared_with_a_checked_argument() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, |dialect, body, reply| {
            if dialect.asks(body, "Thank you.") == 1 {
                return dialect.play(reply, &words(&["You are welcome."]));
            }
            let mut wrong = whole();
            wrong["factors"] = json!([[0, 1], [0, 1]]);
            let next = match dialect.results(body).len() {
                0 => turn("", &[("points", TOOL, json!({"points_at_0": 1, "points_at_1": 2}))], 100),
                1 => turn("Counting points is not enough.", &[], 100),
                2 => turn("", &[("whole", TOOL, whole())], 100),
                _ => {
                    let text = "Both reduce to ℚ[x]/(x² − t). At 0 the class of x is nonzero with square 0. At 1 the \
                        ring is ℚ × ℚ, because x − 1 and x + 1 are coprime.";
                    turn(&format!("{text} Evidence: {PROOF}"), &[report("complete", json!([]))], 100)
                }
            };
            // The second attempt begins with another mistake.
            let is_second = dialect.results(body).len() == 1 && body.to_string().contains("Counting points is not");
            dialect.play(reply, &if is_second { turn("", &[("wrong", TOOL, wrong)], 100) } else { next });
        });
        let mut desk = bench.desk(&[("FIBERS", "1")]);
        let run = desk.ask("s1", FIBERS, json!({"persist": true}));
        assert_eq!(desk.end(&run), json!(["supported", 5, 3, 2]), "{who:?}");
        assert_eq!(desk.until(&run, "finished")["evidence"], PROOF);
        // What follows is an ordinary question again.
        let next = json!({"conversation": desk.conversation(&run)});
        let run = desk.ask("s2", "Thank you.", next);
        assert_eq!(desk.end(&run), json!(["answered", 1, 0, 1]), "{who:?}");
        assert_eq!(desk.act("status", &run)["limits"], json!({"requests": 24, "seconds": null}));
        desk.leave();
        assert_eq!(bench.bodies().len(), 6);
    }
}

fn an_answer_is_worth_what_supports_it() {
    for who in EVERYBODY {
        for (status, reason, code) in [
            ("candidate", "unverified", Some("candidate")),
            ("partial", "partial", None),
            ("blocked", "blocked", Some("reported")),
        ] {
            let bench = Bench::new(*who, move |dialect, body, reply| {
                if dialect.results(body).is_empty() {
                    return dialect.play(reply, &turn("", &[("whole", TOOL, whole())], 100));
                }
                // One part has evidence. What it says beyond that has none.
                let text = format!("The fibers differ ({PROOF}), so every such family is reduced for almost all t.");
                dialect.play(reply, &turn(&text, &[report(status, json!([]))], 100));
            });
            let mut desk = bench.desk(&[("FIBERS", "1")]);
            let run = desk.ask("s1", "Which fibers of a finite family are reduced?", json!({"persist": true}));
            let end = desk.until(&run, "finished");
            assert_eq!((&end["reason"], end.get("code")), (&json!(reason), code.map(Value::from).as_ref()), "{end}");
            assert!(end.get("evidence").is_none(), "{end}");
            // What was checked is still on record.
            assert_eq!(desk.until(&run, "check")["evidence"], PROOF);
            desk.leave();
            assert_eq!(bench.bodies().len(), 2);
        }
    }
}

fn amount(value: &Value) -> i64 {
    lemma::price::amount(value.as_str().unwrap()).unwrap()
}

fn limited(dollars: &str) -> Value {
    json!({"persist": true, "limits": {"dollars": dollars}})
}

/// One part of the ring after the other.
fn ring(dialect: Dialect, body: &Value, reply: &mut Reply) {
    let results = dialect.results(body).len();
    if dialect.asks(body, QUESTION) > 1 {
        return dialect.play(reply, &words(&["As before."]));
    }
    let is_second = results == 2 || body.to_string().contains("so I have no witness yet");
    dialect.play(reply, &RING[results + usize::from(is_second)]);
}

fn a_dollar_limit_holds_for_every_key() {
    for who in EVERYBODY {
        let bench = Bench::new(*who, ring);
        let mut desk = bench.desk(&[]);
        if !matches!(who, Who::Key(_)) {
            let start = json!({"op": "start", "id": "s1", "prompt": QUESTION, "limits": {"dollars": "2.00"}});
            assert_eq!(desk.call(start)["code"], "cost_of_plan");
            // Without one everything is as usual, and nobody says what it would have cost.
            let run = desk.ask("s2", QUESTION, json!({"persist": true}));
            assert_eq!(desk.end(&run)[0], "supported");
            assert!(desk.usage(&run).get("dollars").is_none());
            desk.leave();
            continue;
        }
        for nonsense in [json!(2), json!("0"), json!("-1"), json!("2,00"), json!("1e3")] {
            let start = json!({"op": "start", "id": "s0", "prompt": QUESTION, "limits": {"dollars": nonsense}});
            assert_eq!(desk.call(start)["code"], "invalid_request");
        }
        let run = desk.ask("s1", QUESTION, limited("0.001"));
        let end = desk.until(&run, "finished");
        assert_eq!((&end["reason"], &end["code"], &end["requests"]), (&json!("limit"), &json!("cost"), &json!(0)));
        assert_eq!(bench.bodies().len(), 0);

        let run = desk.ask("s2", QUESTION, limited("2.00"));
        assert_eq!(desk.end(&run), json!(["supported", 4, 2, 2]), "{who:?}");
        assert_eq!(desk.act("status", &run)["limits"]["dollars"], "2.00");
        let spent = desk.usage(&run)["dollars"].clone();
        assert!(amount(&spent["spent"]) > 0 && spent["reserved"] == "0.00", "{spent}");
        assert_eq!(desk.until(&run, "finished")["dollars"], spent["spent"]);
        // The same command with another amount is another command.
        let mut again = json!({"op": "start", "id": "s2", "prompt": QUESTION, "persist": true});
        for (dollars, expected) in [("2", "accepted"), ("3", "error")] {
            again["limits"] = json!({"dollars": dollars});
            assert_eq!(desk.call(again.clone())["event"], expected);
        }

        // What is queued has only what it was given itself.
        let conversation = desk.conversation(&run);
        let run = desk.ask("s3", QUESTION, json!({"conversation": conversation}));
        desk.until(&run, "finished");
        assert!(desk.act("status", &run)["limits"].get("dollars").is_none());
        desk.leave();
        for body in &bench.bodies()[..4] {
            assert!(body["service_tier"].is_string(), "{body}");
        }
    }
}

/// What was served in another way than it was asked for has a price that nobody knows.
fn a_request_at_another_price_is_not_forgotten() {
    for who in EVERYBODY.iter().filter(|who| matches!(who, Who::Key(_))) {
        let bench = Bench::new(*who, |dialect, _, reply| {
            let mut events = dialect.events(&RING[0]);
            for event in &mut events {
                for place in ["/response", "/message/usage"] {
                    if let Some(Value::Object(place)) = event.pointer_mut(place) {
                        place.insert("service_tier".into(), "priority".into());
                    }
                }
            }
            dialect.send(reply, &events);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, limited("2.00"));
        let end = desk.until(&run, "paused");
        assert_eq!((&end["code"], end.get("dollars")), (&json!("cost_uncounted"), None), "{who:?}: {end}");
        assert_eq!(desk.usage(&run)["dollars"], json!({"spent": "0.00", "reserved": "0.00", "unpriced": 1}));
        assert_eq!(bench.bodies().len(), 1);
        desk.leave();
    }
}

fn a_request_without_an_end_keeps_its_money() {
    for who in EVERYBODY.iter().filter(|who| matches!(who, Who::Key(_))) {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| {
            if dialect.results(body).len() == 1 {
                held.hold();
            }
            ring(dialect, body, reply);
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", QUESTION, limited("2.00"));
        gate.reached(1);
        let while_open = desk.usage(&run)["dollars"].clone();
        desk.kill();
        gate.open();
        for _ in 0..2 {
            let mut desk = bench.desk(&[]);
            assert_eq!(desk.act("status", &run)["code"], "request_unresolved");
            let left = desk.usage(&run)["dollars"].clone();
            assert_eq!(left, while_open);
            let total = amount(&left["spent"]) + amount(&left["reserved"]);
            assert!(amount(&left["reserved"]) > 0 && total <= 2 * lemma::price::DOLLAR, "{left}");
            desk.leave();
        }
        assert_eq!(bench.bodies().len(), 2);
    }
}
