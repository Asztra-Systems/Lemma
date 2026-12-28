//! What happens once a plan is asked for words without a tool. Nobody has seen yet what the real service says to that, so
//! this goes through every answer that there can be: it does what it is asked, it turns the setting down, or nobody
//! knows what it has done.

use std::sync::atomic::AtomicUsize;
use std::sync::{Mutex, OnceLock};

use super::ring::{Bench, Who};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_plan_works_on_after_a_request_without_tools,
    an_objection_and_the_notes_outlive_a_request_without_tools,
    a_plan_that_turns_the_setting_down_is_asked_once_without_it,
    nothing_but_the_setting_can_be_turned_down,
    limits_hold_after_the_setting_was_turned_down,
    nobody_is_asked_again_who_may_have_begun,
    a_crash_during_a_request_without_tools_repeats_nothing,
];

const PROMPT: &str = "Is Nil(R) = 0 for this ring, over ℚ and over 𝔽₂?\nProve it.";
const WORK: &str = "Step 1 holds: the image of x is nilpotent, because its square is a multiple of the relation. Step 2 \
    is open.";
const ANSWER: &str = "No. The image of x is a nonzero nilpotent.";
const OBJECTION: &str = "Step 1 needs that 2 is not zero.";
const TOLD: &str = "Lemma note: your last replies have kept notes or called tools without getting any further.";
pub const PLAN: Dialect = Dialect::Responses;

fn turn(text: &str, calls: &[(&str, &'static str, Value)]) -> Turn {
    fn leak(text: String) -> &'static str {
        text.leak()
    }
    let calls: Vec<_> = calls
        .iter()
        .map(|(id, name, arguments)| (leak((*id).into()), *name, &*vec![leak(arguments.to_string())].leak()))
        .collect();
    let text = if text.is_empty() { &[][..] } else { vec![leak(text.into())].leak() };
    Turn { text, calls: calls.leak(), tokens: (100, 10) }
}

fn note(number: usize) -> Turn {
    turn("", &[(&format!("n{number}"), "note", json!({"text": format!("Note {number}: step 2 is open.")}))])
}

pub fn report(status: &str, addressed: Value) -> Turn {
    turn(ANSWER, &[("done", "report", json!({"status": status, "addressed": addressed}))])
}

/// For each request, whether it has allowed no tool.
fn withheld(bodies: &[Value]) -> String {
    bodies.iter().map(|body| if body.get("tool_choice").is_some() { 'w' } else { '.' }).collect()
}

type Script = Box<dyn Fn(usize, &Value, &mut Reply) + Send>;

/// A person with a plan. Every run gets a script, which counts the requests from 1.
pub struct Plan {
    pub world: World,
    script: Arc<Mutex<Script>>,
    asked: Arc<AtomicUsize>,
    runs: usize,
}

pub struct Ran {
    pub done: support::Finished,
    pub report: Value,
    pub bodies: Vec<Value>,
}

impl Plan {
    pub fn new() -> Self {
        let script: Arc<Mutex<Script>> = Arc::new(Mutex::new(Box::new(|_, _, _| panic!("no script"))));
        let asked = Arc::new(AtomicUsize::new(0));
        let (play, count) = (script.clone(), asked.clone());
        let world = World::new(move |request, reply| {
            assert_eq!(request.path, PLAN.path());
            if let Some(flaw) = PLAN.flaw(request) {
                panic!("{flaw}: {}", request.body);
            }
            let number = count.fetch_add(1, Ordering::SeqCst) + 1;
            play.lock().unwrap()(number, &request.json(), reply);
        });
        Self { world, script, asked, runs: 0 }
    }

    /// The command of the experiment, with these limits.
    pub fn run(
        &mut self,
        requests: &str,
        time: &str,
        script: impl Fn(usize, &Value, &mut Reply) + Send + 'static,
    ) -> Ran {
        *self.script.lock().unwrap() = Box::new(script);
        self.asked.store(0, Ordering::SeqCst);
        self.runs += 1;
        let (name, before) = (format!("r{}.json", self.runs), self.world.questions().len());
        let command = ["run", "--auth", "chatgpt", "--model", "gpt-6.3-astra", "--effort", "max", "--persist"];
        let more = ["--max-requests", requests, "--time", time, "--usage", "--report", &name, "-"];
        let done = finish(&mut self.world.lemma(&[&command[..], &more].concat()), PROMPT.as_bytes());
        let report = serde_json::from_slice(&fs::read(self.world.scratch.path().join(name)).unwrap()).unwrap();
        let received = self.world.questions().split_off(before);
        let bodies: Vec<_> = received.iter().map(Received::json).collect();
        // The same account pays for the same model with the same effort, and it is asked the same question.
        let bearer = received[0].header("authorization");
        assert!(bearer.starts_with("Bearer access-"), "{bearer}");
        for (request, body) in received.iter().zip(&bodies) {
            assert_eq!(request.header("authorization"), bearer);
            assert_eq!((&body["model"], &body["reasoning"]["effort"]), (&json!("gpt-6.3-astra"), &json!("max")));
            assert_eq!((PLAN.asks(body, PROMPT), PLAN.offered(body)), (1, PLAN.offered(&bodies[0])));
        }
        Ran { done, report, bodies }
    }
}

/// What everybody needs who wants to work: each earlier request with everything in it, in the same place.
fn grows(bodies: &[Value]) {
    for pair in bodies.windows(2) {
        let (before, after) = (pair[0]["input"].as_array().unwrap(), pair[1]["input"].as_array().unwrap());
        assert_eq!(after[..before.len()], before[..]);
    }
}

fn a_plan_works_on_after_a_request_without_tools() {
    let mut plan = Plan::new();
    // How it says that it has finished, and what that is worth. Nothing here has checked it.
    for (status, reason, code) in
        [("complete", "answered", 0), ("candidate", "unverified", 0), ("partial", "partial", 1)]
    {
        let Ran { done, report: end, bodies } = plan.run("24", "60m", move |number, _, reply| {
            let answer = match number {
                1..=3 => note(number),
                4 => turn(WORK, &[]),
                5 => report(status, json!([])),
                _ => panic!("a request after the end"),
            };
            PLAN.play(reply, &answer);
        });
        assert_eq!((done.code(), done.stdout.as_str()), (code, &*format!("{ANSWER}\n")), "{}", done.stderr);
        assert_eq!(
            (&end["reason"], &end["requests"], &end["attempts"]),
            (&json!(reason), &json!(5), &json!(2)),
            "{end}"
        );
        assert_eq!((&end["answer"], &end["is_supported"]), (&json!("whole"), &json!(false)));
        assert_eq!(end["idle"], json!({"in_a_row": 0, "most_in_a_row": 3, "notes": 3, "withheld": 1}));
        assert_eq!(end["calls"]["reports"], 1);

        // Only the fourth request goes without tools. It says so in one word and is like the others otherwise.
        assert_eq!(withheld(&bodies), "...w.");
        assert_eq!(bodies[3]["tool_choice"], "none");
        let fields = |body: &Value| -> Vec<String> { body.as_object().unwrap().keys().cloned().collect() };
        assert_eq!(fields(&bodies[2]), fields(&bodies[4]));
        assert_eq!(fields(&bodies[3]).len(), fields(&bodies[2]).len() + 1);
        grows(&bodies);
        // Every note has its result before anything else follows, and the model is told once what is wanted.
        let kinds: Vec<_> = bodies[3]["input"].as_array().unwrap().iter().map(|item| &item["type"]).collect();
        let (call, result) = (json!("function_call"), json!("function_call_output"));
        assert_eq!(kinds.windows(2).filter(|pair| *pair == [&call, &result]).count(), 3, "{kinds:?}");
        assert_eq!(PLAN.results(&bodies[3]).len(), 3);
        assert_eq!(bodies[4].to_string().matches(TOLD).count(), 1);
        // What it has worked out is there for the next request, and so are the notes.
        let last = bodies[4].to_string();
        assert_eq!(last.matches(WORK).count(), 1, "{last}");
        assert!((1..=3).all(|number| last.contains(&format!("Note {number}: step 2 is open."))));
        assert!(done.stderr.contains(WORK), "the first attempt is shown as well: {}", done.stderr);
    }
}

/// The number that the last addition has, as the model is told.
fn item(body: &Value) -> u64 {
    let text = body.to_string();
    text.rsplit_once("It is item ").unwrap().1.split('.').next().unwrap().parse().unwrap()
}

fn an_objection_and_the_notes_outlive_a_request_without_tools() {
    let gate = Gate::new();
    let held = gate.clone();
    let bench = Bench::new(Who::Plan, move |dialect, body, reply| {
        let answer = match dialect.results(body).len() {
            2 => {
                // The user objects while the third note is on its way.
                held.hold();
                note(3)
            }
            number @ (0 | 1) => note(number + 1),
            _ if body.get("tool_choice").is_some() => turn(WORK, &[]),
            _ => {
                report("complete", json!([{"item": item(body), "how": "In characteristic 2 the square is 0 as well."}]))
            }
        };
        dialect.play(reply, &answer);
    });
    let mut desk = bench.desk(&[]);
    let run = desk.ask("s1", PROMPT, json!({"persist": true}));
    gate.reached(1);
    desk.call(json!({"op": "steer", "id": "t1", "run": run, "prompt": OBJECTION}));
    gate.open();
    assert_eq!(desk.end(&run), json!(["answered", 5, 0, 2]));
    assert_eq!(desk.events.iter().filter(|event| event["event"] == "addressed").count(), 1, "{:?}", desk.events);
    desk.leave();
    let bodies = bench.bodies();
    assert_eq!(withheld(&bodies), "...w.");
    for body in &bodies[3..] {
        assert_eq!((PLAN.asks(body, PROMPT), PLAN.asks(body, OBJECTION)), (1, 1), "{body}");
    }
    let look = rusqlite::Connection::open(bench.world.home().join("ring/conversations.db")).unwrap();
    let notes: String = look.query_row("SELECT notes FROM conversation", [], |row| row.get(0)).unwrap();
    assert_eq!(notes, "Note 3: step 2 is open.");
}

fn refusal(status: u16, code: Value, parameter: Value) -> (u16, String) {
    let error = json!({"type": "invalid_request_error", "code": code, "param": parameter, "message": "SECRET"});
    (status, json!({"error": error}).to_string())
}

/// Three notes, then this answer to the request without tools, then work and the end of it.
fn turned_down(answer: (u16, String)) -> impl Fn(usize, &Value, &mut Reply) + Send + 'static {
    move |number, _, reply| match number {
        1..=3 => PLAN.play(reply, &note(number)),
        4 => reply.full(answer.0, &[], &answer.1),
        5 => PLAN.play(reply, &turn(WORK, &[])),
        6 => PLAN.play(reply, &report("candidate", json!([]))),
        _ => panic!("a request after the end"),
    }
}

fn a_plan_that_turns_the_setting_down_is_asked_once_without_it() {
    let mut plan = Plan::new();
    let named = json!("tool_choice");
    for answer in [
        refusal(400, json!("unsupported_parameter"), named.clone()),
        refusal(400, Value::Null, named.clone()),
        refusal(400, json!("unsupported_value"), named.clone()),
        refusal(422, Value::Null, named.clone()),
    ] {
        let shown = answer.1.clone();
        let Ran { done, report: end, bodies } = plan.run("24", "60m", turned_down(answer));
        assert_eq!((done.code(), withheld(&bodies).as_str()), (0, "...w.."), "{shown}: {}", done.stderr);
        assert_eq!((&end["reason"], &end["requests"]), (&json!("unverified"), &json!(6)), "{end}");
        // What follows is the same request without the setting, and it counts.
        assert_eq!(bodies[3]["input"], bodies[4]["input"]);
        grows(&bodies);
        let each = end["each"].as_array().unwrap();
        assert_eq!((&each[3]["fate"], &each[4]["fate"]), (&json!("rejected"), &json!("answered")));
        assert_eq!((&each[3]["tokens"]["input"], &end["tokens"]["input"]), (&json!(0), &json!(500)), "{end}");
        assert_eq!(end["unknown"]["input"], 0);
        assert!(!end.to_string().contains("SECRET") && !done.stderr.contains("SECRET"));
    }
    // It says no again, also without the setting. Nobody asks a third time.
    let again = refusal(400, json!("unsupported_parameter"), named.clone());
    let Ran { report: end, bodies, .. } = plan.run("24", "60m", move |number, _, reply| match number {
        1..=3 => PLAN.play(reply, &note(number)),
        _ => reply.full(again.0, &[], &again.1),
    });
    assert_eq!((withheld(&bodies).as_str(), &end["reason"]), ("...w.", &json!("failed")), "{end}");
    // Once is enough for the whole run. Notes still come to an end.
    let once = refusal(400, json!("unsupported_parameter"), named);
    let Ran { report: end, bodies, .. } = plan.run("24", "60m", move |number, _, reply| match number {
        4 => reply.full(once.0, &[], &once.1),
        5 => PLAN.play(reply, &turn(WORK, &[])),
        _ => PLAN.play(reply, &note(number)),
    });
    assert_eq!((withheld(&bodies).as_str(), &end["code"]), ("...w......", &json!("no_progress")), "{end}");
}

/// Whatever else a server has against a request, or whatever else has happened to it, has nothing to do with tools.
fn nothing_but_the_setting_can_be_turned_down() {
    let mut plan = Plan::new();
    let mut wrong = Vec::new();
    for (status, body) in [
        refusal(400, json!("unsupported_parameter"), json!("reasoning.effort")),
        refusal(400, Value::Null, json!("input[3]")),
        refusal(400, json!("invalid_value"), json!("model")),
        refusal(400, json!("unknown_parameter"), json!("input[3]")),
        refusal(400, json!("missing_required_parameter"), json!("input[3].content")),
        refusal(400, Value::Null, Value::Null),
        refusal(400, json!("invalid_prompt"), Value::Null),
        refusal(400, json!("context_length_exceeded"), json!("input")),
        (400, String::new()),
        (400, "<html>Bad gateway configuration</html>".into()),
        refusal(422, Value::Null, json!("input")),
        (422, "{}".into()),
        refusal(403, json!("missing_scope"), Value::Null),
        refusal(404, json!("model_not_found"), json!("model")),
        refusal(409, Value::Null, Value::Null),
        refusal(413, Value::Null, Value::Null),
        refusal(429, json!("rate_limit_exceeded"), Value::Null),
        refusal(429, json!("subscription_sharing_usage_limit_exceeded"), Value::Null),
        // The server has failed, so it may have begun, even if it names the setting.
        refusal(408, json!("unsupported_parameter"), json!("tool_choice")),
        refusal(500, json!("unsupported_parameter"), json!("tool_choice")),
        refusal(503, json!("server_is_overloaded"), Value::Null),
    ] {
        let shown = format!("{status} {body}");
        let Ran { bodies, .. } = plan.run("24", "60m", turned_down((status, body)));
        if withheld(&bodies) != "...w" {
            wrong.push(format!("{} after {shown}", withheld(&bodies)));
        }
    }
    // It has begun, and then it says no.
    for kind in ["response.failed", "error"] {
        let Ran { report: end, bodies, .. } = plan.run("24", "60m", move |number, _, reply| {
            if number < 4 {
                return PLAN.play(reply, &note(number));
            }
            let error = json!({"code": "unsupported_parameter", "param": "tool_choice", "message": "SECRET"});
            let event = match kind {
                "error" => json!({"type": kind, "code": error["code"], "param": error["param"], "message": "SECRET"}),
                _ => json!({"type": kind, "response": {"status": "failed", "error": error}}),
            };
            PLAN.send(reply, &[json!({"type": "response.created", "response": {}}), event]);
        });
        assert_eq!((withheld(&bodies).as_str(), &end["reason"]), ("...w", &json!("failed")), "{kind}: {end}");
        // The field has its name in the report all the same.
        let one = &end["each"][3];
        assert_eq!((&one["ended_by"], &one["error"]["parameter"]), (&json!(kind), &json!("tool_choice")), "{one}");
    }
    assert!(wrong.is_empty(), "somebody was asked again:\n{}", wrong.join("\n"));
}

fn limits_hold_after_the_setting_was_turned_down() {
    let answer = || refusal(400, json!("unsupported_parameter"), json!("tool_choice"));
    let mut plan = Plan::new();
    for (requests, expected) in [("4", "...w"), ("5", "...w.")] {
        let Ran { report: end, bodies, .. } = plan.run(requests, "60m", turned_down(answer()));
        assert_eq!(withheld(&bodies), expected);
        assert_eq!((&end["reason"], &end["code"]), (&json!("limit"), &json!("requests")), "{end}");
        assert_eq!(end["requests"], expected.len());
    }
    // In the moment in which the server says no, the time is over, somebody stops, or the account is gone.
    for case in ["late", "stop", "gone"] {
        let gate = Gate::new();
        let (held, home) = (gate.clone(), Arc::new(OnceLock::<PathBuf>::new()));
        let place = home.clone();
        let bench = Bench::new(Who::Plan, move |dialect, body, reply| {
            if body.get("tool_choice").is_none() {
                return dialect.play(reply, &note(dialect.results(body).len()));
            }
            let home = place.get().unwrap();
            match case {
                "late" => fs::write(home.join("../late"), "").unwrap(),
                "gone" => {
                    let account = settings::load(home).chatgpt.unwrap().account.unwrap();
                    support::vault::forget(&Open::at(home, None), &format!("cli/{account}"));
                }
                _ => held.hold(),
            }
            let (status, body) = answer();
            reply.full(status, &[], &body);
        });
        home.set(bench.world.home()).unwrap();
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", PROMPT, json!({"persist": true, "limits": {"requests": 24, "seconds": 3600}}));
        if case == "stop" {
            gate.reached(1);
            desk.act("stop", &run);
            gate.open();
        }
        let end = if case == "gone" { desk.until(&run, "paused") } else { desk.until(&run, "finished") };
        let expected = match case {
            "late" => ("limit", "time"),
            "stop" => ("stopped", ""),
            _ => ("paused", "signed_out"),
        };
        let code = end["code"].as_str().unwrap_or_default();
        assert_eq!((end["reason"].as_str().unwrap_or("paused"), code), expected, "{case}: {end}");
        desk.leave();
        assert_eq!(withheld(&bench.bodies()), "...w", "{case}");
    }
}

/// The most important difference: whoever has accepted a request may be working on it, whatever happens afterwards.
fn nobody_is_asked_again_who_may_have_begun() {
    let mut plan = Plan::new();
    // How far it comes, how that is called, and what there is to read.
    for (case, code, events, shown) in [
        ("accepted", "connection_lost", 0, ""),
        ("created", "connection_lost", 1, ""),
        ("words", "connection_lost", 2, "Step 1"),
        ("ended", "stream_ended", 2, "Step 1"),
        ("nonsense", "unreadable_response", 1, ""),
    ] {
        let Ran { done, report: end, bodies } = plan.run("24", "60m", move |number, _, reply| {
            if number < 4 {
                return PLAN.play(reply, &note(number));
            }
            assert_eq!(number, 4, "it was asked again");
            reply.stream();
            if case != "accepted" {
                reply.event(&json!({"type": "response.created", "response": {}}));
            }
            match case {
                "words" | "ended" => {
                    reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Step 1"}));
                }
                "nonsense" => reply.chunk(b"data: {\"error\": \"unsupported tool_choice\n\n"),
                _ => {}
            }
            // Whoever hangs up at once can take away what is still on its way.
            std::thread::sleep(std::time::Duration::from_millis(150));
            if case == "ended" { reply.end() } else { reply.hang_up() }
        });
        assert_eq!(withheld(&bodies), "...w", "{case}: {end}");
        assert_eq!(done.code(), 1, "{case}: {}", done.stderr);
        assert_eq!(done.stdout.trim_end(), shown, "{case}");
        assert_eq!((&end["reason"], &end["code"]), (&json!("interrupted"), &json!(code)), "{case}: {end}");
        assert_eq!((&end["requests"], &end["attempts"]), (&json!(4), &json!(1)));
        assert_eq!(end["answer"], if shown.is_empty() { "none" } else { "part" }, "{case}: {end}");
        assert_eq!(end["is_supported"], false);
        // Three requests have said what they have used, and nobody knows it of the fourth.
        assert_eq!((&end["tokens"]["input"], &end["unknown"]["input"]), (&json!(300), &json!(1)), "{case}: {end}");
        let one = &end["each"][3];
        assert_eq!((&one["fate"], &one["code"]), (&json!("unknown"), &json!(code)), "{case}: {one}");
        assert_eq!(
            (&one["tokens"]["input"], &one["tokens"]["output"], &one["calls"]),
            (&Value::Null, &Value::Null, &Value::Null)
        );
        assert_eq!((&one["has_ended"], &one["events"]), (&json!(false), &json!(events)), "{case}: {one}");
        // A connection that is over is no error that the provider has reported, and no end that it has announced.
        assert_eq!(
            (&one["ended_by"], &one["error"], &one["ms"]["terminal"]),
            (&Value::Null, &Value::Null, &Value::Null)
        );
        let at = |name: &str| one["ms"][name].as_u64();
        // What makes no sense ends it at once. Otherwise it goes on until the connection does.
        let least = if case == "nonsense" { 0 } else { 150 };
        assert!(at("head").is_some() && at("head") <= at("total") && at("total") >= Some(least), "{case}: {one}");
        assert_eq!(at("data").is_some(), case != "accepted", "{case}: {one}");
        assert_eq!((at("event").is_some(), at("text").is_some()), (events > 0, !shown.is_empty()), "{case}: {one}");
    }
}

fn a_crash_during_a_request_without_tools_repeats_nothing() {
    // It either dies while the answer is on its way, or it lives and learns that the connection is gone.
    for is_killed in [true, false] {
        let gate = Gate::new();
        let held = gate.clone();
        let bench = Bench::new(Who::Plan, move |dialect, body, reply| {
            if body.get("tool_choice").is_none() {
                return dialect.play(reply, &note(dialect.results(body).len()));
            }
            reply.stream();
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Step 1"}));
            held.hold();
            reply.hang_up();
        });
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s1", PROMPT, json!({"persist": true}));
        gate.reached(1);
        if is_killed {
            desk.kill();
            gate.open();
        } else {
            gate.open();
            assert_eq!(desk.until(&run, "finished")["reason"], "interrupted");
            desk.leave();
        }
        for _ in 0..2 {
            let mut desk = bench.desk(&[]);
            let status = desk.act("status", &run);
            assert_eq!((&status["state"], &status["reason"]), (&json!("finished"), &json!("interrupted")), "{status}");
            assert_eq!(desk.act("resume", &run)["state"], "finished");
            let usage = desk.usage(&run);
            assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(4), &json!(1)), "{usage}");
            assert_eq!(usage["tokens"]["input"], 300);
            desk.leave();
        }
        assert_eq!(withheld(&bench.bodies()), "...w");
    }
}
