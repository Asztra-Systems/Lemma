//! What a report says about a request that failed. Somebody has to be able to tell from it what has happened, although it
//! repeats nothing that a server has said.

use std::time::Duration;

use super::ring::{Bench, EVERYBODY};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    an_error_says_of_which_kind_it_is,
    an_error_instead_of_a_stream_says_the_same,
    a_stream_that_stops_is_no_error_of_the_provider,
    every_way_to_end_has_a_name_of_its_own,
    what_was_known_before_a_failure_stays_known,
    a_saved_request_keeps_how_it_failed,
    a_long_thought_is_no_word,
    a_name_that_looks_wrong_is_not_shown,
    an_error_of_the_other_provider_says_the_same,
    nobody_reads_an_error_that_did_not_arrive,
    a_policy_is_explained,
    a_name_changes_nothing_but_the_name,
    what_never_left_has_no_time_of_leaving,
    an_end_without_an_answer_is_no_failure_of_the_provider,
];

const RESPONSES: Dialect = Dialect::Responses;
/// A key, a manuscript and what could upset a terminal.
const SECRETS: [&str; 4] = ["sk-proj-SECRET123", "Theorem 4.2. SECRET", "\u{1b}[31mSECRET\u{7}", "SECRET\nSECRET"];

pub fn payers() -> &'static [&'static str] {
    if cfg!(feature = "chatgpt") { &["api-key", "chatgpt"] } else { &["api-key"] }
}

pub fn play(answer: impl Fn(usize, &Value, &mut Reply) + Send + Sync + 'static) -> World {
    let count = std::sync::atomic::AtomicUsize::new(0);
    World::new(move |request, reply| {
        assert_eq!(request.path, RESPONSES.path());
        answer(count.fetch_add(1, Ordering::SeqCst) + 1, &request.json(), reply);
    })
}

/// Runs it once and reads the report.
pub fn run(world: &World, payer: &str, more: &[&str]) -> (support::Finished, Value) {
    let path = world.scratch.path().join("r.json");
    let command = ["run", "--auth", payer, "--usage", "--report", "r.json"];
    let done = finish(&mut world.lemma(&[&command[..], more, &["hello"]].concat()), b"");
    let report = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    fs::remove_file(path).unwrap();
    (done, report)
}

fn created() -> Value {
    json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}})
}

fn failed(error: Value) -> Value {
    json!({"type": "response.failed", "response": {"id": "resp_1", "status": "failed", "error": error}})
}

fn incomplete(details: Value) -> Value {
    json!({"type": "response.incomplete", "response": {"status": "incomplete", "incomplete_details": details}})
}

fn an_error_says_of_which_kind_it_is() {
    let limit = "subscription_sharing_usage_limit_exceeded";
    let deadline = "reasoning_deadline_exceeded";
    // The form in which others have seen the end of a stream after 15 minutes.
    let timeout = json!({"type": "server_error", "code": "request_timeout", "message": SECRETS[0], "param": null});
    let named = json!({"code": "SECRET_CODE", "param": "input[3]", "type": "invalid_request_error"});
    let mut cases = vec![
        (failed(json!({"code": "server_error", "message": SECRETS[1]})), "failed", "server_error", "known", ""),
        (failed(json!({"code": "bio_policy"})), "failed", "bio_policy", "known", ""),
        (failed(json!({"code": "data_residency_mismatch"})), "failed", "data_residency_mismatch", "known", ""),
        (failed(json!({"code": "a_new_SECRET"})), "failed", "unknown", "unfamiliar", " with an unfamiliar code"),
        // Nobody has to know a policy to see that it is one.
        (
            failed(json!({"code": "SECRET_policy_v2"})),
            "failed",
            "content_policy_violation",
            "unfamiliar",
            " with an unfamiliar code",
        ),
        (
            failed(named),
            "failed",
            "unknown",
            "unfamiliar",
            " with an unfamiliar code, type invalid_request_error, parameter input[3]",
        ),
        (failed(json!({"message": SECRETS[1]})), "failed", "unknown", "missing", " without a code"),
        (failed(Value::Null), "failed", "unknown", "missing", " without a code"),
        (json!({"type": "response.failed", "response": {}}), "failed", "unknown", "missing", " without a code"),
        (failed(json!({"code": null})), "failed", "unknown", "null", " with null for a code"),
        (
            failed(json!({"code": null, "type": "server_error"})),
            "failed",
            "unknown",
            "null",
            " with null for a code, type server_error",
        ),
        (failed(json!({"code": 500})), "failed", "unknown", "malformed", " with a malformed error"),
        (failed(json!({"code": {"SECRET": 1}})), "failed", "unknown", "malformed", " with a malformed error"),
        (failed(json!({"code": ""})), "failed", "unknown", "malformed", " with a malformed error"),
        (failed(json!(SECRETS[1])), "failed", "unknown", "malformed", " with a malformed error"),
        (failed(json!(["SECRET"])), "failed", "unknown", "malformed", " with a malformed error"),
        // It arrives after the request was accepted, and the user can go on later.
        (failed(json!({"code": limit})), "paused", limit, "known", ""),
        (json!({"type": "error", "code": limit, "message": "SECRET", "param": null}), "paused", limit, "known", ""),
        (json!({"type": "error", "error": timeout}), "failed", "request_timeout", "known", ""),
        (
            json!({"type": "error", "code": null, "message": "SECRET"}),
            "failed",
            "unknown",
            "null",
            " with null for a code",
        ),
        (json!({"type": "error", "message": "SECRET"}), "failed", "unknown", "missing", " without a code"),
        (json!({"type": "error", "code": "ERR_SECRET"}), "failed", "unknown", "unfamiliar", " with an unfamiliar code"),
        (incomplete(json!({"reason": "max_output_tokens"})), "incomplete", "max_output_tokens", "known", ""),
        (incomplete(json!({"reason": deadline})), "incomplete", deadline, "known", ""),
        (incomplete(json!({"reason": "SECRET"})), "incomplete", "unknown", "unfamiliar", " with an unfamiliar code"),
        (incomplete(json!({"reason": null})), "incomplete", "unknown", "null", " with null for a code"),
        (incomplete(Value::Null), "incomplete", "unknown", "missing", " without a code"),
        (incomplete(json!("SECRET")), "incomplete", "unknown", "malformed", " with a malformed error"),
    ];
    let long = "x".repeat(101);
    for secret in SECRETS.into_iter().chain([&*long]) {
        let error = json!({"code": secret, "message": secret, "param": secret, "type": secret});
        cases.push((failed(error), "failed", "unknown", "withheld", " with a code that is not shown"));
    }
    let events: Vec<Value> = cases.iter().map(|case| case.0.clone()).collect();
    let each = payers().len();
    let world = play(move |number, _, reply| {
        reply.stream();
        [&created(), &events[(number - 1) / each]].into_iter().for_each(|event| reply.event(event));
        reply.end();
    });
    for (event, reason, code, naming, words) in cases {
        for payer in payers() {
            let (done, report) = run(&world, payer, &[]);
            let (one, shown) = (&report["each"][0], format!("{payer}: {event}"));
            assert_eq!((&report["reason"], &report["code"]), (&json!(reason), &json!(code)), "{shown}");
            assert_eq!((&one["code"], &one["ended_by"]), (&json!(code), &event["type"]), "{shown}: {one}");
            assert_eq!(one["error"]["code"], naming, "{shown}: {one}");
            let detail = format!("HTTP 200, request {REQUEST_ID}, {}{words}", event["type"].as_str().unwrap());
            assert_eq!((&report["detail"], &one["trace"]), (&json!(detail), &json!(detail)), "{shown}");
            // It is over, but nobody has answered, and nobody has said what that has cost.
            assert_eq!((&one["fate"], &one["has_ended"]), (&json!("ended"), &json!(true)), "{shown}: {one}");
            assert_eq!((&one["tokens"]["input"], &report["unknown"]["input"]), (&Value::Null, &json!(1)), "{shown}");
            assert_eq!((&one["events"], &one["ms"]["terminal"]), (&json!(2), &one["ms"]["event"]), "{shown}: {one}");
            assert_eq!((report["answer"].as_str(), done.stdout.as_str()), (Some("none"), ""), "{shown}");
            for text in [&done.stderr, &report.to_string()] {
                let is_clean = !text.contains("SECRET") && !text.contains("xxx") && !text.contains('\u{1b}');
                assert!(is_clean && !text.contains("Theorem"), "{shown}: something was repeated");
            }
            // What Lemma cannot name still says where it comes from.
            assert!(code != "unknown" || done.stderr.contains(&detail), "{shown}: {}", done.stderr);
        }
    }
}

fn an_error_instead_of_a_stream_says_the_same() {
    let error = |code: Value| json!({"error": {"code": code, "message": "SECRET", "type": "invalid_request_error"}});
    let cases = [
        (400, error(json!("invalid_prompt")).to_string(), "invalid_prompt", "known", json!(null)),
        (400, error(json!("a_new_SECRET")).to_string(), "http_400", "unfamiliar", json!("invalid_request_error")),
        (
            400,
            error(json!("SECRET_policy_v2")).to_string(),
            "content_policy_violation",
            "unfamiliar",
            json!("invalid_request_error"),
        ),
        (400, error(json!(null)).to_string(), "http_400", "null", json!("invalid_request_error")),
        (400, error(json!("SECRET text")).to_string(), "http_400", "withheld", json!("invalid_request_error")),
        (400, json!({"error": "SECRET"}).to_string(), "http_400", "malformed", json!(null)),
        // This is how a request can be turned away before it gets to the models.
        (503, json!({"detail": "SECRET"}).to_string(), "http_503", "missing", json!(null)),
        (502, "<html>SECRET</html>".into(), "http_502", "malformed", json!(null)),
    ];
    let answers = cases.clone();
    let each = payers().len();
    let world = play(move |number, _, reply| {
        let (status, body, ..) = &answers[(number - 1) / each];
        reply.full(*status, &[], body);
    });
    for (status, body, code, naming, kind) in cases {
        for payer in payers() {
            let (done, report) = run(&world, payer, &[]);
            let one = &report["each"][0];
            assert_eq!((&one["code"], &one["ended_by"]), (&json!(code), &Value::Null), "{status} {body}: {one}");
            assert_eq!(
                (&one["error"]["code"], &one["ms"]["terminal"]),
                (&json!(naming), &Value::Null),
                "{body}: {one}"
            );
            if naming != "known" {
                assert_eq!(one["error"]["type"], kind, "{body}: {one}");
            }
            assert!(one["ms"]["first_event"].is_null() && one["ms"]["head"].is_u64(), "{one}");
            assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{body}");
        }
    }
}

/// The times of a request in the order in which they have to be.
fn in_order(one: &Value, names: &[&str]) {
    let times: Vec<_> =
        names.iter().map(|name| one["ms"][name].as_u64().unwrap_or_else(|| panic!("{name}: {one}"))).collect();
    assert!(times.is_sorted(), "{names:?}: {one}");
}

/// Something came until the end, but no word and no last event. This is how a real request ended after 15 minutes.
fn a_stream_that_stops_is_no_error_of_the_provider() {
    let world = play(|_, _, reply| {
        reply.stream();
        reply.event(&created());
        reply.event(&json!({"type": "response.in_progress", "response": {"id": "resp_1"}}));
        std::thread::sleep(Duration::from_millis(300));
        reply.chunk(b": still there\n\n");
        std::thread::sleep(Duration::from_millis(300));
        reply.end();
    });
    for payer in payers() {
        let before = world.questions().len();
        let (done, report) = run(&world, payer, &["--persist"]);
        let one = &report["each"][0];
        assert_eq!((&report["reason"], &report["code"]), (&json!("interrupted"), &json!("stream_ended")), "{report}");
        assert_eq!((&one["fate"], &one["has_ended"]), (&json!("unknown"), &json!(false)), "{one}");
        assert_eq!(
            (&one["ended_by"], &one["error"], &one["ms"]["terminal"]),
            (&Value::Null, &Value::Null, &Value::Null)
        );
        assert_eq!((&one["events"], &one["ms"]["text"]), (&json!(2), &Value::Null), "{one}");
        in_order(one, &["head", "first_data", "first_event", "event", "data", "total"]);
        let at = |name: &str| one["ms"][name].as_u64().unwrap();
        assert!(at("data") >= at("event") + 150 && at("total") >= at("data") + 150 && at("silence") >= 150, "{one}");
        assert_eq!((&report["answer"], &report["unknown"]["output"]), (&json!("none"), &json!(1)));
        assert_eq!((done.code(), world.questions().len()), (1, before + 1), "nobody asks again");
        assert!(done.stderr.contains("or something on the way there"), "{}", done.stderr);
    }
}

fn every_way_to_end_has_a_name_of_its_own() {
    let world = play(|number, _, reply| match number {
        1 => {
            reply.stream();
            reply.event(&created());
            reply.hang_up();
        }
        2 => {
            reply.stream();
            reply.event(&created());
            reply.closed_by_client();
        }
        3 => reply.hang_up(),
        _ => RESPONSES.play(reply, &Turn { text: &["Yes."], tokens: (9, 1), ..Turn::default() }),
    });
    for (more, reason, code, fate, ended_by) in [
        (&[][..], "interrupted", json!("connection_lost"), "unknown", json!(null)),
        (&["--time", "1s"], "limit", json!("time"), "unknown", json!(null)),
        (&[], "interrupted", json!("connection_lost"), "unknown", json!(null)),
        (&[], "answered", json!(null), "answered", json!("response.completed")),
    ] {
        let (_, report) = run(&world, "api-key", more);
        let one = &report["each"][0];
        assert_eq!((&report["reason"], &report["code"]), (&json!(reason), &code), "{report}");
        assert_eq!((&one["fate"], &one["ended_by"], &one["error"]), (&json!(fate), &ended_by, &Value::Null), "{one}");
        assert!(one["ms"]["sent"].is_u64() && one["ms"]["total"].is_u64(), "{one}");
        if fate == "answered" {
            in_order(one, &["head", "first_data", "first_event", "text", "event", "terminal", "total"]);
            assert_eq!(one["ms"]["terminal"], one["ms"]["event"]);
        }
    }
}

/// One note, and then the provider fails. This is how another real run ended.
fn what_was_known_before_a_failure_stays_known() {
    let world = play(|number, _, reply| match number % 2 {
        1 => {
            let calls: &[(&str, &str, &[&str])] = &[("n1", "note", &["{\"text\":\"Step 1 is open.\"}"])];
            RESPONSES.play(reply, &Turn { calls, tokens: (833, 90), ..Turn::default() });
        }
        _ => {
            reply.stream();
            let events = [created(), failed(json!({"code": null, "message": "SECRET"}))];
            events.iter().for_each(|event| reply.event(event));
            reply.end();
        }
    });
    for payer in payers() {
        let before = world.questions().len();
        let (done, report) = run(&world, payer, &["--persist"]);
        assert_eq!((done.code(), world.questions().len()), (1, before + 2), "nobody asks again");
        assert_eq!((&report["reason"], &report["code"]), (&json!("failed"), &json!("unknown")), "{report}");
        assert_eq!((&report["requests"], &report["calls"]["notes"]), (&json!(2), &json!(1)), "{report}");
        assert_eq!((&report["tokens"]["input"], &report["tokens"]["output"]), (&json!(833), &json!(90)));
        assert_eq!((&report["unknown"]["input"], &report["longest_input"]), (&json!(1), &json!(833)));
        assert_eq!((&report["idle"]["in_a_row"], &report["idle"]["withheld"]), (&json!(1), &json!(0)));
        assert!(done.stderr.contains("Input: at least 833 tokens"), "{}", done.stderr);
        let [first, second] = &report["each"].as_array().unwrap()[..] else { panic!("{report}") };
        assert_eq!((&first["ended_by"], &first["error"]), (&json!("response.completed"), &Value::Null));
        assert_eq!((&second["ended_by"], &second["error"]["code"]), (&json!("response.failed"), &json!("null")));
        assert_eq!((&second["tokens"]["input"], &second["calls"]), (&Value::Null, &Value::Null), "{second}");
        // The second one left after the first one was over.
        let at = |one: &Value, name: &str| one["ms"][name].as_u64().unwrap();
        assert!(at(second, "sent") >= at(first, "sent") + at(first, "total"), "{report}");
        assert!(report["ms"]["total"].as_u64().unwrap() >= at(second, "sent") + at(second, "total"), "{report}");
    }
}

fn a_saved_request_keeps_how_it_failed() {
    // The first one is the one that everybody would rather use: a plan, if this build has any.
    let bench = Bench::new(EVERYBODY[0], |dialect, _, reply| {
        dialect.send(reply, &[created(), failed(json!({"code": "a_new_SECRET", "message": "SECRET"}))]);
    });
    let mut desk = bench.desk(&[]);
    let run = desk.ask("s1", "hello", json!({}));
    let end = desk.until(&run, "finished");
    let detail = format!("HTTP 200, request {REQUEST_ID}, response.failed with an unfamiliar code");
    assert_eq!((&end["reason"], &end["code"], &end["detail"]), (&json!("failed"), &json!("unknown"), &json!(detail)));
    desk.leave();
    let look = rusqlite::Connection::open(bench.world.home().join("ring/conversations.db")).unwrap();
    let row = |sql| look.query_row(sql, [], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).unwrap();
    assert_eq!(row("SELECT state, trace FROM dispatch"), ("answered".into(), detail.clone()));
    assert_eq!(row("SELECT code, detail FROM run"), ("unknown".into(), detail));
}

fn a_long_thought_is_no_word() {
    let world = play(|_, _, reply| {
        reply.stream();
        reply.event(&created());
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(100));
            reply
                .event(&json!({"type": "response.reasoning_summary_text.delta", "output_index": 0, "delta": "SECRET"}));
        }
        std::thread::sleep(Duration::from_millis(100));
        let turn = Turn { text: &["Yes."], tokens: (9, 1), ..Turn::default() };
        RESPONSES.events(&turn).iter().for_each(|event| reply.event(event));
        reply.end();
    });
    let (done, report) = run(&world, "api-key", &[]);
    assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{}", done.stderr);
    let one = &report["each"][0];
    in_order(one, &["head", "first_data", "first_event", "text", "event", "terminal", "total"]);
    let at = |name: &str| one["ms"][name].as_u64().unwrap();
    assert!(at("text") >= at("first_event") + 200, "{one}");
    assert!(at("silence") >= 40 && at("silence") < at("text"), "{one}");
    assert!(report["ms"]["first_text"].as_u64().unwrap() >= at("sent") + at("text"), "{report}");
}

fn a_name_that_looks_wrong_is_not_shown() {
    let names = [Some(REQUEST_ID), Some("req_SECRET"), Some("SECRET 1"), None];
    let world = play(move |number, _, reply| {
        let headers: Vec<_> = names[number - 1].map(|name| ("x-request-id", name)).into_iter().collect();
        reply.full(500, &headers, "{}");
    });
    for (name, expected) in names.iter().zip([json!("known"), json!("withheld"), json!("withheld"), json!(null)]) {
        let (done, report) = run(&world, "api-key", &[]);
        let one = &report["each"][0];
        assert_eq!(one["request_id"], expected, "{name:?}: {one}");
        assert_eq!(one["trace"].as_str().unwrap().contains("request "), expected == "known", "{one}");
        assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{name:?}");
    }
}

fn an_error_of_the_other_provider_says_the_same() {
    let error = |error: Value| json!({"type": "error", "error": error});
    let cases = [
        (error(json!({"type": "overloaded_error", "message": "SECRET"})), "overloaded_error", "known"),
        (
            error(
                json!({"type": "invalid_request_error", "message": "Output blocked by content filtering policy: SECRET"}),
            ),
            "content_policy_violation",
            "known",
        ),
        (error(json!({"type": "a_new_SECRET"})), "unknown", "unfamiliar"),
        (error(json!({"type": "sk-ant-SECRET"})), "unknown", "withheld"),
        (error(json!({"type": null})), "unknown", "null"),
        (error(json!({"message": "SECRET"})), "unknown", "missing"),
        (json!({"type": "error"}), "unknown", "missing"),
        (error(json!("SECRET")), "unknown", "malformed"),
    ];
    let (events, count) = (cases.clone(), std::sync::atomic::AtomicUsize::new(0));
    let world = super::experiments::play(move |_, _, reply| {
        let event = &events[count.fetch_add(1, Ordering::SeqCst)].0;
        Dialect::Messages.send(reply, &[json!({"type": "message_start", "message": {}}), event.clone()]);
    });
    for (event, code, naming) in cases {
        let run = ["run", "--provider", "anthropic", "--report", "r.json", "hello"];
        let done = finish(&mut world.lemma(&run), b"");
        let path = world.scratch.path().join("r.json");
        let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        fs::remove_file(path).unwrap();
        let one = &report["each"][0];
        assert_eq!((&one["code"], &one["error"]["code"]), (&json!(code), &json!(naming)), "{event}: {one}");
        assert_eq!((&one["ended_by"], &one["fate"]), (&json!("error"), &json!("ended")), "{event}: {one}");
        assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{event}");
    }
}

/// The connection breaks off in the middle of the error, or there is a status and nothing else.
fn nobody_reads_an_error_that_did_not_arrive() {
    let world = play(|number, _, reply| match number {
        1 => reply.full(503, &[], ""),
        _ => reply.cut(503, "{\"error\": {\"code\": \"server_error\", \"message\": \"SECRET"),
    });
    for case in ["empty", "cut"] {
        let (done, report) = run(&world, "api-key", &[]);
        let one = &report["each"][0];
        assert_eq!((&one["code"], &one["error"]), (&json!("http_503"), &Value::Null), "{case}: {one}");
        assert_eq!((&one["fate"], &one["ended_by"]), (&json!("unknown"), &Value::Null), "{case}: {one}");
        assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{case}");
    }
}

fn a_policy_is_explained() {
    let cases = [
        ("bio_policy", "rules"),
        ("content_policy_violation", "rules"),
        ("cyber_policy", "rules"),
        ("data_residency_mismatch", "account or region"),
        ("a_new_one", "region"),
        // It has a name, but only the status says what it means.
        ("unsupported_value", "account or region"),
    ];
    let world = play(move |number, _, reply| {
        reply.json(403, &json!({"error": {"code": cases[number - 1].0, "message": "SECRET"}}));
    });
    for (code, word) in cases {
        let (done, report) = run(&world, "api-key", &[]);
        let expected = if code == "a_new_one" { "forbidden" } else { code };
        assert_eq!((&report["reason"], &report["code"]), (&json!("failed"), &json!(expected)), "{report}");
        let sentence = done.stderr.lines().find(|line| line.contains("does not allow this request"));
        let is_named = code == "unsupported_value";
        assert!(sentence.is_some_and(|line| line.contains(word) && line.contains(code) == is_named), "{}", done.stderr);
    }
}

/// Lemma can say what these are called. It does exactly what it would do about an error without a name that it knows.
fn a_name_changes_nothing_but_the_name() {
    const NEW: [&str; 10] = [
        "array_above_max_length",
        "content_policy_violation",
        "cyber_policy",
        "invalid_json_schema",
        "invalid_type",
        "invalid_value",
        "missing_required_parameter",
        "string_above_max_length",
        "unknown_parameter",
        "unsupported_value",
    ];
    const WAYS: [&str; 4] = ["400", "403", "response.failed", "error"];
    let codes: Vec<&str> = ["a_new_one"].into_iter().chain(NEW).collect();
    let (script, each) = (codes.clone(), payers().len());
    let world = play(move |number, _, reply| {
        let (code, way) = (script[(number - 1) / each / WAYS.len()], WAYS[(number - 1) / each % WAYS.len()]);
        let error = json!({"code": code, "message": "SECRET", "param": "input[3]", "type": "invalid_request_error"});
        if let Ok(status) = way.parse() {
            return reply.json(status, &json!({"error": error}));
        }
        reply.stream();
        reply.event(&created());
        reply.event(&if way == "error" { json!({"type": "error", "error": error}) } else { failed(error) });
        reply.end();
    });
    let mut usual = Vec::new();
    for code in &codes {
        let mut found = Vec::new();
        for way in WAYS {
            for payer in payers() {
                let (done, report) = run(&world, payer, &[]);
                let (one, shown) = (&report["each"][0], format!("{code}, {way}, {payer}"));
                let expected = match way {
                    _ if *code != "a_new_one" => *code,
                    "400" => "http_400",
                    "403" => "forbidden",
                    _ => "unknown",
                };
                let naming = if *code == "a_new_one" { "unfamiliar" } else { "known" };
                assert_eq!((&report["code"], &one["error"]["code"]), (&json!(expected), &json!(naming)), "{shown}");
                assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{shown}");
                let parts = ["reason", "requests", "attempts", "answer", "tokens", "unknown", "calls", "idle"];
                let of_one = ["fate", "has_ended", "ended_by", "events", "tokens"];
                let about = ["type", "parameter"].map(|name| one["error"][name].clone());
                let rest: Vec<_> =
                    parts.iter().map(|name| &report[name]).chain(of_one.iter().map(|name| &one[name])).collect();
                found.push(json!([done.code(), rest, about]));
            }
        }
        if usual.is_empty() {
            usual.clone_from(&found);
        }
        assert_eq!(found, usual, "{code}");
    }
    assert_eq!(world.questions().len(), codes.len() * WAYS.len() * each);
}

fn what_never_left_has_no_time_of_leaving() {
    let world = play(|_, _, _| panic!("nobody can get here"));
    let path = world.scratch.path().join("r.json");
    let command = ["run", "--auth", "api-key", "--report", "r.json", "hello"];
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let done = finish(world.lemma(&command).env("API", format!("http://{closed}")), b"");
    let report: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let one = &report["each"][0];
    assert_eq!((done.code(), &one["code"], &one["fate"]), (1, &json!("unreachable"), &json!("unsent")), "{one}");
    assert_eq!((&one["ms"]["sent"], &one["error"], &one["ended_by"]), (&Value::Null, &Value::Null, &Value::Null));
    // What never left has used nothing, and that is known.
    assert_eq!((&one["tokens"]["input"], &report["unknown"]["input"]), (&json!(0), &json!(0)), "{report}");
}

fn an_end_without_an_answer_is_no_failure_of_the_provider() {
    let world = play(|_, _, reply| RESPONSES.play(reply, &Turn { tokens: (9, 1), ..Turn::default() }));
    let (done, report) = run(&world, "api-key", &[]);
    let one = &report["each"][0];
    assert_eq!((done.code(), &report["reason"]), (1, &json!("incomplete")), "{report}");
    assert_eq!((&one["ended_by"], &one["error"]), (&json!("response.completed"), &Value::Null), "{one}");
    assert_eq!((&report["tokens"]["input"], &report["unknown"]["input"]), (&json!(9), &json!(0)), "{report}");
}
