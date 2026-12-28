//! What a report says about the thoughts that go back to a model. The provider can leave some of them out without failing,
//! and only its own word tells. Nobody here can read them, so everything about them is a number.

use serde_json::value::RawValue;

use super::failures::{payers, play, run};
use super::research::item;
use super::ring::{Bench, EVERYBODY};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    what_was_left_out_is_counted_by_its_reason,
    what_goes_back_is_counted_and_never_shown,
    a_failure_says_what_it_knew,
    several_requests_are_added_up,
    a_person_only_reads_about_what_was_left_out,
    a_new_window_takes_no_thoughts_along,
    whoever_says_nothing_about_thoughts_gets_no_numbers,
    a_saved_conversation_only_ever_grows,
];

/// Something that nobody can read, of this length.
fn sealed(seed: usize, length: usize) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    (0..length).map(|at| LETTERS[(at * at + at * 7 + seed * 31) % LETTERS.len()] as char).collect()
}

/// What is sealed around it: a beginning and an end that are always the same.
const AROUND: usize = 7;

/// Nobody would write it like this. So whoever reads it and writes it again changes it.
pub fn thought(name: &str, length: usize) -> String {
    let sealed = sealed(name.len() + length, length);
    format!(
        r#"{{"id":"rs_{name}",  "type":"reasoning","summary":[ ],"encrypted_content":"gAAAA{sealed}==","new_field":1.0}}"#
    )
}

pub fn call(name: &str, text: &str) -> String {
    format!(
        r#"{{"id":"fc_{name}","type":"function_call","status":"completed","arguments":"{{\"text\": \"{text}\"}}","call_id":"call_{name}","name":"note"}}"#
    )
}

/// `phase` is what stands there, with its comma, or nothing.
pub fn message(name: &str, phase: &str, text: &str) -> String {
    format!(
        r#"{{"id":"msg_{name}","type":"message","status":"completed","content":[{{"type":"output_text","annotations":[],"logprobs":[],"text":"{text}"}}],{phase} "role":"assistant"}}"#
    )
}

/// The last event of a response. `more` is what else it says, with a comma at the end, or nothing.
pub fn completed(output: &str, more: &str) -> String {
    let usage = json!({"input_tokens": 100, "output_tokens": 10});
    let response = format!(r#"{{"id":"resp_1",{more}"output":[{output}],"usage":{usage}}}"#);
    format!("data: {{\"type\":\"response.completed\",\"response\":{response}}}\n\n")
}

/// The items of a request, letter for letter.
pub fn items(body: &str) -> Vec<&str> {
    #[derive(serde::Deserialize)]
    struct Body<'a> {
        #[serde(borrow)]
        input: Vec<&'a RawValue>,
    }
    serde_json::from_str::<Body>(body).unwrap().input.into_iter().map(RawValue::get).collect()
}

/// What each request adds to the one before it, once it is clear that it has changed nothing else.
pub fn added<'a>(bodies: &'a [String]) -> Vec<Vec<&'a str>> {
    let rest = |body: &str| {
        let mut body: Value = serde_json::from_str(body).unwrap();
        let fields = body.as_object_mut().unwrap();
        for name in ["input", "tool_choice"] {
            fields.remove(name);
        }
        body
    };
    let more = |pair: &'a [String]| {
        let (before, after) = (items(&pair[0]), items(&pair[1]));
        assert!(after.starts_with(&before), "something that was sent before has changed");
        assert_eq!(rest(&pair[0]), rest(&pair[1]));
        after[before.len()..].to_vec()
    };
    bodies.windows(2).map(more).collect()
}

fn answer(reply: &mut Reply, items: &[String], more: &str) {
    reply.stream();
    reply.chunk(completed(&items.join(","), more).as_bytes());
    reply.end();
}

fn done() -> String {
    r#"{"id":"fc_d","type":"function_call","arguments":"{\"status\":\"complete\"}","call_id":"call_d","name":"report"}"#
        .into()
}

const REASONS: [&str; 6] =
    ["prefix_mismatch", "model_mismatch", "organization_mismatch", "end_user_mismatch", "turn_boundary", "other"];

fn reasons(counts: [u32; 6]) -> Value {
    REASONS
        .into_iter()
        .zip(counts)
        .map(|(reason, count)| (reason.to_owned(), json!(count)))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn removed(reason: Value) -> Value {
    json!({"id": "rs_SECRET", "type": "reasoning", "action": "removed", "reason": reason})
}

fn transformed(records: &Value) -> String {
    format!(r#""input_transformations":{records},"#)
}

fn what_was_left_out_is_counted_by_its_reason() {
    let broken = [
        json!("SECRET"),
        json!(7),
        json!({"reason": "prefix_mismatch"}),
        json!([removed(json!("prefix_mismatch")), "SECRET"]),
        json!([{"type": "reasoning", "reason": "prefix_mismatch"}]),
        json!([{"action": "removed", "reason": "prefix_mismatch"}]),
        json!([{"type": 1, "action": "removed"}]),
    ];
    let mut cases = vec![
        // Whoever says nothing has not said that everything is still there.
        (String::new(), "unavailable", None),
        (transformed(&Value::Null), "unavailable", None),
        (transformed(&json!([])), "available", Some([0; 6])),
        (transformed(&json!([removed(json!("prefix_mismatch"))])), "available", Some([1, 0, 0, 0, 0, 0])),
        (
            transformed(&json!([
                removed(json!("turn_boundary")),
                removed(json!("model_mismatch")),
                removed(json!("organization_mismatch")),
                removed(json!("end_user_mismatch")),
                removed(json!("turn_boundary")),
                removed(json!("prefix_mismatch")),
            ])),
            "available",
            Some([1, 1, 1, 1, 2, 0]),
        ),
        // It can have more reasons later. What it calls them is not repeated.
        (
            transformed(&json!([
                removed(json!("other")),
                removed(json!("a_new_SECRET")),
                removed(Value::Null),
                removed(json!(["SECRET"])),
                {"type": "reasoning", "action": "removed"},
            ])),
            "available",
            Some([0, 0, 0, 0, 0, 5]),
        ),
        // Not everything that happens to a request is about thoughts, and not everything leaves them out.
        (
            transformed(&json!([
                {"type": "compaction", "action": "removed", "reason": "prefix_mismatch"},
                {"type": "reasoning", "action": "SECRET", "reason": "prefix_mismatch"},
                removed(json!("model_mismatch")),
            ])),
            "available",
            Some([0, 1, 0, 0, 0, 0]),
        ),
    ];
    cases.extend(broken.iter().map(|records| (transformed(records), "malformed", None)));
    let answers: Vec<_> = cases.iter().map(|(more, ..)| more.clone()).collect();
    let each = payers().len();
    let world = play(move |number, _, reply| {
        let more = &answers[(number - 1) / 2 / each];
        match number % 2 {
            1 => answer(reply, &[thought("a", 900), message("b", "", "Step 1 holds.")], ""),
            _ => answer(reply, &[message("c", "", "Yes."), done()], more),
        }
    });
    for (more, state, counts) in cases {
        for payer in payers() {
            let (done, report) = run(&world, payer, &["--persist"]);
            // Whatever it says about this, the answer is the same.
            assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{more}: {}", done.stderr);
            assert_eq!((&report["requests"], &report["answer"]), (&json!(2), &json!("whole")), "{more}");
            let replay = &report["each"][1]["reasoning_replay"];
            assert_eq!(replay["removal_report"], state, "{more}: {replay}");
            assert_eq!(replay["items_removed"], json!(counts.map(|counts| counts.iter().sum::<u32>())), "{more}");
            assert_eq!(replay["removal_reasons"], json!(counts.map(reasons)), "{more}: {replay}");
            assert_eq!(replay["items_sent"], 1, "{more}: {replay}");
            assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{more}");
        }
    }
}

fn what_goes_back_is_counted_and_never_shown() {
    let open = r#"{"id":"rs_open","type":"reasoning","summary":[{"type":"summary_text","text":"SECRET"}]}"#;
    let empty = r#"{"id":"rs_empty","type":"reasoning","summary":[],"encrypted_content":null}"#;
    let first = [thought("a", 900), open.into(), empty.into(), thought("b", 1_300), message("c", "", "Step 1 holds.")];
    let outputs = [first.to_vec(), vec![thought("d", 50), message("e", "", "Yes."), done()]];
    let world = play(move |number, _, reply| {
        let context = ["all_turns", "SECRET"][(number - 1) % 2];
        let more = format!(r#""reasoning":{{"effort":"high","context":"{context}"}},"#);
        answer(reply, &outputs[(number - 1) % 2], &more);
    });
    for payer in payers() {
        let (done, report) = run(&world, payer, &["--persist"]);
        let [first, second] = &report["each"].as_array().unwrap()[..] else { panic!("{report}") };
        let expected = |sent: [usize; 3], returned: u32, context: &str| {
            json!({"items_sent": sent[0], "encrypted_items_sent": sent[1], "encrypted_bytes_sent": sent[2],
                "items_returned": returned, "removal_report": "unavailable", "items_removed": null,
                "removal_reasons": null, "context": context})
        };
        assert_eq!(first["reasoning_replay"], expected([0, 0, 0], 4, "all_turns"));
        // A mode with another name is one that Lemma does not know.
        assert_eq!(second["reasoning_replay"], expected([4, 2, 900 + 1_300 + 2 * AROUND], 1, "other"));
        assert_eq!((&first["new_window"], &second["new_window"]), (&json!(false), &json!(false)));
        // These are the bytes of a part of the request.
        assert!(second["bytes"].as_u64().unwrap() > 2_300, "{second}");
        for text in [report.to_string(), done.stderr] {
            assert!(!["gAAAA", "SECRET", "rs_"].iter().any(|private| text.contains(private)), "{text}");
        }
    }
}

/// What was sent is known, even if nothing useful came back.
fn a_failure_says_what_it_knew() {
    let removed = json!([removed(json!("prefix_mismatch"))]);
    let failed = |kind: &str, more: Value| {
        let mut response = json!({"id": "resp_1", "error": {"code": "server_error"},
            "incomplete_details": {"reason": "max_output_tokens"}});
        response.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({"type": kind, "response": response})
    };
    let cases = [
        (200, failed("response.failed", json!({"input_transformations": removed})), "available"),
        (200, failed("response.incomplete", json!({"input_transformations": removed})), "available"),
        (200, failed("response.failed", json!({})), "unavailable"),
        (200, failed("response.failed", json!({"input_transformations": null})), "unavailable"),
        (200, failed("response.incomplete", json!({"input_transformations": {"SECRET": 1}})), "malformed"),
        (200, json!({"type": "error", "error": {"type": "invalid_request_error", "code": "SECRET"}}), "unavailable"),
        // It ends in the middle.
        (200, json!({"type": "response.in_progress"}), "unavailable"),
        (400, json!({"error": {"code": "invalid_prompt"}}), "unavailable"),
    ];
    let answers = cases.clone();
    let world = play(move |number, _, reply| match (number % 2, &answers[(number - 1) / 2]) {
        (1, _) => answer(reply, &[thought("a", 900), message("b", "", "Step 1 holds.")], ""),
        (_, (200, event, _)) => {
            reply.stream();
            reply.event(event);
            reply.end();
        }
        (_, (status, error, _)) => reply.full(*status, &[], &error.to_string()),
    });
    for (status, event, state) in cases {
        let (done, report) = run(&world, "api-key", &["--persist"]);
        assert_eq!((done.code(), &report["requests"]), (1, &json!(2)), "{event}: {}", done.stderr);
        let replay = &report["each"][1]["reasoning_replay"];
        let sent = [&replay["items_sent"], &replay["encrypted_bytes_sent"], &replay["items_returned"]];
        assert_eq!(json!(sent), json!([1, 900 + AROUND, null]), "{status} {event}: {replay}");
        assert_eq!(replay["removal_report"], state, "{event}: {replay}");
        assert_eq!(replay["items_removed"], json!((state == "available").then_some(1)), "{event}");
    }
}

fn several_requests_are_added_up() {
    let world = play(|number, _, reply| {
        let step = [thought("a", 100), message("b", "", &format!("Step {number} holds."))];
        match number {
            1 => answer(reply, &step, &transformed(&json!([]))),
            2 => answer(reply, &step, &transformed(&json!([removed(json!("prefix_mismatch"))]))),
            3 => answer(reply, &step, &transformed(&json!([removed(json!("prefix_mismatch")), removed(json!("new"))]))),
            4 => answer(reply, &step, &transformed(&json!([removed(json!("turn_boundary"))]))),
            5 => answer(reply, &step, &transformed(&json!("SECRET"))),
            6 => answer(reply, &step, ""),
            _ => answer(reply, &[message("c", "", "Yes."), done()], ""),
        }
    });
    let (_, report) = run(&world, "api-key", &["--persist"]);
    let expected = json!({
        "reports": {"available": 4, "unavailable": 2, "malformed": 1},
        "requests_with_removals": 3,
        "requests_with_prefix_mismatch": 2,
        "items_removed": 4,
        "removal_reasons": reasons([2, 0, 0, 0, 1, 1]),
    });
    assert_eq!(report["reasoning_replay"], expected);
    // Every request has everything that came before it.
    let sent: Vec<_> =
        report["each"].as_array().unwrap().iter().map(|one| &one["reasoning_replay"]["items_sent"]).collect();
    assert_eq!(json!(sent), json!([0, 1, 2, 3, 4, 5, 6]));
}

fn a_person_only_reads_about_what_was_left_out() {
    let world = play(|number, _, reply| {
        let more =
            [json!([]), json!([removed(json!("prefix_mismatch"))]), Value::Null, json!([removed(json!("SECRET"))])];
        answer(reply, &[message("c", "", "Yes.")], &transformed(&more[number - 1]));
    });
    for said in [
        "",
        "The provider has left out 1 earlier thought of the model. It names a changed history as the reason for 1 of them.",
        "",
        "The provider has left out 1 earlier thought of the model.",
    ] {
        let (done, _) = run(&world, "api-key", &[]);
        assert_eq!(done.stderr.contains("left out"), !said.is_empty(), "{}", done.stderr);
        assert!(done.stderr.contains(said) && !done.stderr.contains("SECRET"), "{}", done.stderr);
    }
}

/// The one time at which earlier thoughts are left out on purpose. The report says so, because it looks the same otherwise.
fn a_new_window_takes_no_thoughts_along() {
    // A new window is only worth it if it leaves something out.
    let long = format!("Step 1 holds. {}", "And so on. ".repeat(600));
    let world = play(move |number, _, reply| {
        let last = match number {
            1 => completed(&[thought("a", 900), message("b", "", &long)].join(","), "")
                .replace("\"input_tokens\":100", "\"input_tokens\":120000"),
            2 => completed(&[thought("c", 500), message("d", "", "Step 2 holds.")].join(","), ""),
            _ => completed(&[message("e", "", "Yes."), done()].join(","), ""),
        };
        reply.stream();
        reply.chunk(last.as_bytes());
        reply.end();
    });
    let (_, report) = run(&world, "api-key", &["--persist", "--model", "gpt-without-prices"]);
    assert_eq!(report["requests"], 3, "{report}");
    let each: Vec<_> = report["each"].as_array().unwrap().iter().collect();
    let of = |name: &str| -> Value { each.iter().map(|one| one["reasoning_replay"][name].clone()).collect() };
    assert_eq!(
        json!([each[0]["new_window"], each[1]["new_window"], each[2]["new_window"]]),
        json!([false, true, false])
    );
    assert_eq!((of("items_sent"), of("encrypted_bytes_sent")), (json!([0, 0, 1]), json!([0, 0, 500 + AROUND])));
    assert_eq!(report["condensed"], 1);
    let bodies: Vec<_> = world.questions().into_iter().map(|request| request.body).collect();
    // What was said is in the record.
    assert!(bodies[1].contains("Step 1 holds.") && !bodies[1].contains("rs_a"), "{}", bodies[1]);
    added(&bodies[1..]);
}

fn whoever_says_nothing_about_thoughts_gets_no_numbers() {
    let world = super::experiments::play(|_, _, reply| {
        Dialect::Messages.play(reply, &Turn { text: &["Yes."], tokens: (9, 1), ..Turn::default() });
    });
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    // One has no such report, and the other was never asked.
    for (provider, api) in [("anthropic", world.server().url()), ("openai", format!("http://{closed}"))] {
        let command = ["run", "--provider", provider, "--report", "r.json", "hello"];
        finish(world.lemma(&command).env("API", api), b"");
        let path = world.scratch.path().join("r.json");
        let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(report["requests"], 1, "{provider}");
        let replays = [&report["reasoning_replay"], &report["each"][0]["reasoning_replay"]];
        assert_eq!(replays, [&Value::Null, &Value::Null], "{provider}: {report}");
        assert_eq!(report["each"][0]["new_window"], false);
    }
}

/// Follow-ups, attempts, notes, a request without tools, an objection, a check, a crash, a pause and three new processes:
/// none of this changes a letter of what was sent before.
fn a_saved_conversation_only_ever_grows() {
    const OBJECTION: &str = "Step 1 needs that 2 is not zero.";
    let calls = |name: &str, tool: &str, arguments: Value| {
        let arguments = json!(arguments.to_string());
        format!(
            r#"{{"id":"fc_{name}","type":"function_call","arguments":{arguments},"call_id":"call_{name}","name":"{tool}"}}"#
        )
    };
    for who in EVERYBODY.iter().filter(|who| who.dialect() == Dialect::Responses) {
        let (gate, stage, number) = (Gate::new(), std::sync::Mutex::new(0), std::sync::atomic::AtomicUsize::new(0));
        let held = gate.clone();
        let bench = Bench::new(*who, move |_, body, reply| {
            let number = number.fetch_add(1, Ordering::SeqCst);
            let name = format!("t{number}");
            let mut stage = stage.lock().unwrap();
            let says = |text: &str| message(&name, r#""phase":"final_answer","#, text);
            let mut next = 1;
            let more = match *stage {
                0 => vec![says("Understood.")],
                1 => vec![says("Step 1 holds.")],
                2 => {
                    held.hold();
                    vec![call(&name, "Step 2 is open.")]
                }
                3 if body.get("tool_choice").is_none() => {
                    next = 0;
                    vec![call(&name, &format!("Step 2 is open, note {number}."))]
                }
                3 => vec![says("Step 2 needs a witness.")],
                4 => vec![calls(&name, support::dialect::CHECK, json!({"a": 0, "b": 1}))],
                5 => {
                    held.hold();
                    vec![says("x is a witness, and step 3 is open.")]
                }
                6 => vec![says("Yes."), calls(&name, "report", json!({"status": "complete"}))],
                7 => {
                    let addressed = json!([{"item": item(body), "how": "2 is a unit in ℚ."}]);
                    vec![says("Yes."), calls(&name, "report", json!({"status": "complete", "addressed": addressed}))]
                }
                _ => vec![says("Because of x.")],
            };
            *stage += next;
            let output = [vec![thought(&name, 300 + number)], more].concat();
            answer(reply, &output, "");
        });
        let mut desk = bench.desk(&[("HOLD", "kept 1")]);
        let run = desk.ask("s1", "Let R = ℚ[x]/(x²).", json!({}));
        desk.until(&run, "finished");
        let conversation = desk.conversation(&run);
        let run = desk.ask("s2", "Is R reduced?", json!({"conversation": conversation, "persist": true}));
        gate.reached(1);
        desk.call(json!({"op": "steer", "id": "t1", "run": run, "prompt": OBJECTION}));
        gate.open();
        let crash = bench.reached("kept 1");
        desk.kill();
        drop(crash);
        let mut desk = bench.desk(&[]);
        desk.call(json!({"op": "attach", "id": "a1", "run": run}));
        assert_eq!(desk.act("resume", &run)["state"], "active");
        gate.reached(2);
        desk.act("pause", &run);
        gate.open();
        // The crash was a pause as well.
        while desk.until(&run, "paused")["code"] != "held" {
            desk.events.retain(|event| event["event"] != "paused");
        }
        desk.leave();
        let mut desk = bench.desk(&[]);
        desk.call(json!({"op": "attach", "id": "a2", "run": run}));
        assert_eq!(desk.act("resume", &run)["state"], "active");
        let end = desk.until(&run, "finished");
        assert_eq!((&end["reason"], &end["checks"]), (&json!("answered"), &json!(1)), "{end}");
        desk.leave();
        let mut desk = bench.desk(&[]);
        let run = desk.ask("s3", "Why?", json!({"conversation": conversation}));
        assert_eq!(desk.until(&run, "finished")["reason"], "answered");
        desk.leave();

        let bodies: Vec<_> =
            bench.world.server().requests(who.dialect().path()).into_iter().map(|request| request.body).collect();
        // Among them is exactly one that allowed no tool, and everything after it.
        assert_eq!(bodies.iter().filter(|body| body.contains("tool_choice")).count(), 1, "{who:?}");
        assert!(bodies.len() >= 11, "{}", bodies.len());
        for (number, added) in added(&bodies).iter().enumerate() {
            // The first thing that is new is what has just been thought, letter for letter.
            assert!(added[0] == thought(&format!("t{number}"), 300 + number), "{who:?}: request {number}");
        }
        assert_eq!(who.dialect().asks(&serde_json::from_str(bodies.last().unwrap()).unwrap(), OBJECTION), 1);
    }
}
