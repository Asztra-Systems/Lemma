//! What is left once a question has come to a stop without an answer: for a person at a terminal, for a script and for a
//! host. Nothing that was found is lost, and nobody sends anything before somebody asks for it.

use super::failures::{payers, play, run};
use super::ring::{Bench, EVERYBODY, words};
#[cfg(windows)]
use super::thoughts::items;
#[cfg(all(windows, feature = "chatgpt"))]
use super::thoughts::{added, call};
use super::thoughts::{completed, message, thought};
use super::*;
use std::process::Stdio;
use support::dialect::{EVIDENCE, QUESTION, RING};

pub const TESTS: &[(&str, fn())] = tests![
    a_script_gets_what_was_finished_before_a_failure,
    a_file_for_an_attempt_is_always_a_new_one,
    an_answer_that_nobody_reads_does_not_empty_the_file,
    a_host_goes_on_after_a_failure,
    a_host_that_knows_nothing_of_it_sees_what_it_always_has,
    a_host_goes_on_after_a_crash,
    a_host_that_dies_over_an_end_finds_no_way_on,
    a_host_says_how_much_more,
];

const FIRST: &str = "First attempt: the case n = 1 holds, because both sides are 1.";
const SECOND: &str = "Second attempt: suppose it holds for n. Then it holds for n + 1.";

/// A finished reply with a sealed thought before its words.
fn say(reply: &mut Reply, name: &str, text: &str) {
    let items = [thought(name, 900), message(name, "", text)];
    reply.stream();
    reply.event(&json!({"type": "response.output_text.delta", "output_index": 1, "delta": text}));
    for (index, item) in items.iter().enumerate() {
        let done = format!(r#"{{"type":"response.output_item.done","output_index":{index},"item":{item}}}"#);
        reply.chunk(format!("data: {done}\n\n").as_bytes());
    }
    reply.chunk(completed(&items.join(","), "").as_bytes());
    reply.end();
}

/// This has ended a real run: an error that says the request was wrong, after the reply had begun.
fn find_wrong(reply: &mut Reply) {
    reply.stream();
    reply.event(&json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}}));
    let error = json!({"type": "invalid_request_error", "code": "a_new_SECRET", "message": "SECRET", "param": null});
    reply.event(&json!({"type": "error", "error": error}));
    reply.end();
}

/// The provider names a part of the history that it cannot use.
#[cfg(windows)]
fn find_fault(reply: &mut Reply) {
    reply.stream();
    reply.event(&json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}}));
    let error = json!({"type": "invalid_request_error", "code": "invalid_encrypted_content", "message": "SECRET",
        "param": "input[4].encrypted_content"});
    reply.event(&json!({"type": "error", "error": error}));
    reply.end();
}

/// The provider does not want to work on this.
fn decline(reply: &mut Reply) {
    let refusal = json!({"type": "message", "id": "msg_no", "role": "assistant", "status": "completed",
        "content": [{"type": "refusal", "refusal": "I cannot help with that."}]});
    reply.stream();
    let done = json!({"type": "response.output_item.done", "output_index": 0, "item": refusal});
    reply.event(&done);
    reply.chunk(completed(&refusal.to_string(), "").as_bytes());
    reply.end();
}

/// The same, as an error.
#[cfg(windows)]
fn point_to_a_policy(reply: &mut Reply) {
    reply.stream();
    reply.event(&json!({"type": "error", "error": {"type": "invalid_request_error", "code": "cyber_policy"}}));
    reply.end();
}

/// Words that everybody can see, and then nothing more.
fn break_off(reply: &mut Reply) {
    reply.stream();
    reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Third attempt: half an"}));
    reply.hang_up();
}

fn settle(reply: &mut Reply) {
    let report = Turn {
        text: &["It holds for every n."],
        calls: &[("finish", "report", &["{\"status\":\"complete\",\"addressed\":[]}"])],
        tokens: (10, 2),
    };
    Dialect::Responses.play(reply, &report);
}

fn a_script_gets_what_was_finished_before_a_failure() {
    for payer in payers() {
        let world = play(|number, _, reply| match number {
            1 | 4 | 7 => say(reply, "a", FIRST),
            2 | 5 => say(reply, "b", SECOND),
            3 => find_wrong(reply),
            6 => break_off(reply),
            _ => settle(reply),
        });
        let path = world.scratch.path().join("attempt.txt");
        let read = || fs::read_to_string(&path).unwrap();
        // The provider finds the request wrong. What was finished stays, and the answer that there is not is none.
        let (done, report) = run(&world, payer, &["--persist", "--attempt", "attempt.txt"]);
        assert_eq!((done.code(), read()), (1, format!("{SECOND}\n")), "{}", done.stderr);
        assert_eq!((done.stdout.as_str(), &report["answer"]), ("", &json!("none")));
        assert_eq!(report["provisional"], json!({"attempt": 2, "complete": true}));
        assert!(done.stderr.contains("Attempt 2 was finished before that, but it is not an answer yet."));
        assert!(done.stderr.contains("It is in the file") && !done.stderr.contains("SECRET"), "{}", done.stderr);
        assert!(!report.to_string().contains("Second attempt"), "a report says nothing about the work itself");
        fs::remove_file(&path).unwrap();

        // Without a file there is only what a script has always got.
        let (done, report) = run(&world, payer, &["--persist"]);
        assert_eq!((done.code(), &report["code"]), (1, &json!("connection_lost")));
        assert_eq!(done.stdout, "Third attempt: half an\n");
        assert!(done.stderr.contains(SECOND) && done.stderr.contains("--attempt"), "{}", done.stderr);
        assert_eq!(report["provisional"], json!({"attempt": 2, "complete": true}));

        // An answer is nothing provisional.
        let (done, report) = run(&world, payer, &["--persist", "--attempt=attempt.txt"]);
        assert_eq!((done.code(), done.stdout.as_str()), (0, "It holds for every n.\n"), "{}", done.stderr);
        assert_eq!((read().as_str(), &report["provisional"]), ("", &Value::Null));
        // None of this is kept anywhere else.
        assert!(!world.home().join("cli/conversations.db").exists());
        assert_eq!(world.questions().len(), 8);
    }
}

fn an_answer_that_nobody_reads_does_not_empty_the_file() {
    let world = play(|number, _, reply| if number == 1 { say(reply, "a", FIRST) } else { settle(reply) });
    let mut command = world.lemma(&["run", "--persist", "--attempt", "attempt.txt", "hello"]);
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    drop(child.stdout.take());
    assert_eq!(support::wait(&mut child).code(), Some(1));
    assert_eq!(fs::read_to_string(world.scratch.path().join("attempt.txt")).unwrap(), "It holds for every n.\n");
}

fn a_file_for_an_attempt_is_always_a_new_one() {
    let world = play(|_, _, reply| settle(reply));
    let path = world.scratch.path().join("mine.txt");
    fs::write(&path, "my own work").unwrap();
    for name in ["mine.txt", "nowhere/new.txt", "."] {
        let done = finish(&mut world.lemma(&["run", "--persist", "--attempt", name, "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{name}: {}", done.stderr);
        assert!(done.stderr.contains("so nothing was sent"), "{}", done.stderr);
    }
    let done = finish(&mut world.lemma(&["run", "hello", "--attempt"]), b"");
    assert_eq!(done.code(), 2);
    // If the report is in the way, the same name still works afterwards.
    let done = finish(&mut world.lemma(&["run", "hello", "--attempt", "a.txt", "--report", "mine.txt"]), b"");
    assert_eq!((done.code(), world.scratch.path().join("a.txt").exists()), (2, false), "{}", done.stderr);
    assert_eq!((fs::read_to_string(&path).unwrap().as_str(), world.questions().len()), ("my own work", 0));
}

const NEW: &[&str] = &["durable", "attach", "history", "usage", "recovery"];

/// The ring: a wrong witness, an attempt, and then `fails` instead of the first request of the next one. After that
/// everything goes well.
fn ring_with(who: super::ring::Who, fails: fn(&mut Reply)) -> Bench {
    let failed = std::sync::atomic::AtomicBool::new(false);
    Bench::new(who, move |dialect, body, reply| {
        let part = match dialect.results(body).len() {
            0 => 0,
            1 if !body.to_string().contains("so I have no witness yet") => 1,
            1 if !failed.swap(true, Ordering::SeqCst) => return fails(reply),
            results => results + 1,
        };
        dialect.play(reply, &RING[part]);
    })
}

fn a_host_goes_on_after_a_failure() {
    for who in EVERYBODY {
        let bench = ring_with(*who, |reply| {
            reply.stream();
            reply.hang_up();
        });
        let (mut desk, ready) = bench.desk_with(&[], NEW);
        assert_eq!(ready["capabilities"].as_array().unwrap().last(), Some(&json!("recovery")));
        let run = desk.ask("s1", QUESTION, json!({"persist": true}));
        let paused = desk.until(&run, "paused");
        assert_eq!((&paused["reason"], &paused["code"]), (&json!("interrupted"), &json!("connection_lost")), "{who:?}");
        assert_eq!(
            (&paused["provisional"], &paused["requests"]),
            (&json!({"attempt": 1, "complete": true}), &json!(3))
        );
        assert!(!desk.events.iter().any(|event| event["event"] == "finished"));
        // It can be shown next to the notice, now and after a new start.
        let shown = desk.act("provisional", &run);
        assert_eq!(
            (&shown["event"], &shown["attempt"], &shown["complete"]),
            (&json!("provisional"), &json!(1), &json!(true))
        );
        assert_eq!((&shown["run"], shown["text"].as_str()), (&json!(run), Some(&*RING[1].text.concat())), "{shown}");
        assert_eq!(shown["conversation"], desk.conversation(&run));
        desk.leave();
        let (mut desk, _) = bench.desk_with(&[], NEW);
        assert_eq!(desk.act("provisional", &run)["text"], shown["text"]);
        assert_eq!((bench.bodies().len(), &desk.act("status", &run)["state"]), (3, &json!("paused")));

        // One command goes on with it, and what was done is not done again.
        let resume = json!({"op": "resume", "id": "again", "run": run});
        assert_eq!(desk.call(resume.clone())["state"], "active");
        assert_eq!(desk.end(&run), json!(["supported", 5, 2, 2]), "{who:?}");
        assert_eq!(desk.call(resume)["state"], "active", "the same command has the same result");
        assert_eq!((bench.bodies().len(), bench.effects()), (5, 2), "{who:?}");
        let end = desk.until(&run, "finished");
        assert_eq!((end.get("provisional"), &end["evidence"]), (None, &json!(EVIDENCE)));
        assert_eq!(desk.act("provisional", &run)["code"], "no_attempt");
        let usage = desk.usage(&run);
        assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(5), &json!(1)), "{usage}");
        desk.leave();
    }
}

fn a_host_that_knows_nothing_of_it_sees_what_it_always_has() {
    for who in EVERYBODY {
        let bench = ring_with(*who, |reply| {
            reply.stream();
            reply.hang_up();
        });
        let (mut desk, ready) = bench.desk_with(&[], &["durable", "attach", "history", "usage"]);
        let known = ["start", "stop", "shutdown", "durable", "attach", "history", "usage", "control", "cost_limit"];
        assert_eq!(ready["capabilities"], json!(known));
        let run = desk.ask("s1", QUESTION, json!({"persist": true}));
        assert_eq!(desk.end(&run), json!(["interrupted", 3, 1, 2]), "{who:?}");
        let told = json!(desk.events).to_string();
        assert!(!told.contains("provisional") && !told.contains("paused"), "{told}");
        assert_eq!(desk.act("provisional", &run)["code"], "unsupported_operation");
        assert_eq!(desk.call(json!({"op": "provisional", "id": "p2"}))["code"], "unsupported_operation");
        let more = json!({"op": "resume", "id": "more", "run": run, "limits": {"requests": 3}});
        assert_eq!(desk.call(more)["code"], "invalid_request");
        assert_eq!(desk.act("resume", &run)["state"], "finished");
        assert_eq!(bench.bodies().len(), 3);
        desk.leave();
    }
}

fn a_host_goes_on_after_a_crash() {
    for who in EVERYBODY {
        let (gate, held) = (Gate::new(), Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let (waiting, holding) = (gate.clone(), held.clone());
        let bench = Bench::new(*who, move |dialect, body, reply| {
            let part = match dialect.results(body).len() {
                0 => 0,
                1 if !body.to_string().contains("so I have no witness yet") => 1,
                results => {
                    if holding.swap(false, Ordering::SeqCst) {
                        waiting.hold();
                    }
                    results + 1
                }
            };
            dialect.play(reply, &RING[part]);
        });
        let (mut desk, _) = bench.desk_with(&[], NEW);
        let run = desk.ask("s1", QUESTION, json!({"persist": true}));
        gate.reached(1);
        // It has not come to any limit, so nobody can have been asked about more.
        let early = json!({"op": "resume", "id": "early", "run": run, "limits": {"requests": 3}});
        assert_eq!(desk.call(early)["code"], "not_paused");
        assert_eq!(desk.act("resume", &run)["state"], "active");
        desk.kill();
        gate.open();
        let (mut desk, _) = bench.desk_with(&[], NEW);
        let status = desk.act("status", &run);
        assert_eq!(
            [&status["state"], &status["reason"], &status["code"]],
            [&json!("finished"), &json!("interrupted"), &json!("request_unresolved")],
            "{status}"
        );
        desk.call(json!({"op": "attach", "id": "a1", "run": run}));
        let ended = desk.until(&run, "finished");
        assert_eq!(ended["provisional"], json!({"attempt": 1, "complete": true}), "{ended}");
        assert_eq!(desk.act("provisional", &run)["text"].as_str(), Some(&*RING[1].text.concat()));
        assert_eq!((bench.bodies().len(), bench.effects()), (3, 1), "nobody has asked for more");
        // The provider can have declined to go on with this, so nobody else goes on with it either.
        let more = json!({"op": "resume", "id": "more", "run": run, "limits": {"requests": 5}});
        assert_eq!(desk.call(more)["state"], "finished");
        assert_eq!((bench.bodies().len(), bench.effects()), (3, 1), "{who:?}");
        // The next question has all that was found out before.
        let next = json!({"op": "start", "id": "s2", "prompt": "Go on.", "persist": true,
            "conversation": status["conversation"]});
        let next = desk.call(next)["run"].as_str().unwrap().to_owned();
        assert_eq!(desk.until(&next, "finished")["reason"], "supported");
        assert!(bench.bodies()[3].to_string().contains("so I have no witness yet"), "{who:?}");
        desk.leave();
    }
}

/// The provider declines, nothing of that can be saved, and the process dies.
fn a_host_that_dies_over_an_end_finds_no_way_on() {
    for who in EVERYBODY {
        let gate = Gate::new();
        let waiting = gate.clone();
        let bench = Bench::new(*who, move |dialect, body, reply| match dialect.results(body).len() {
            0 => dialect.play(reply, &RING[0]),
            1 if !body.to_string().contains("so I have no witness yet") => dialect.play(reply, &RING[1]),
            _ => {
                waiting.hold();
                if dialect == Dialect::Responses {
                    return decline(reply);
                }
                let mut events = dialect.events(&words(&["No."]));
                for event in events.iter_mut().filter(|event| event["type"] == "message_delta") {
                    event["delta"]["stop_reason"] = json!("refusal");
                }
                dialect.send(reply, &events);
            }
        });
        let (mut desk, _) = bench.desk_with(&[], NEW);
        let run = desk.ask("s1", QUESTION, json!({"persist": true}));
        gate.reached(1);
        let other = rusqlite::Connection::open(bench.world.home().join("ring/conversations.db")).unwrap();
        let broken = ["run", "dispatch"].map(|table| {
            format!("CREATE TRIGGER broken_{table} BEFORE UPDATE ON {table} BEGIN SELECT RAISE(ABORT, ''); END;")
        });
        other.execute_batch(&broken.concat()).unwrap();
        gate.open();
        // Once nobody works on it any more, the host has heard the end and could not save it.
        let start = std::time::Instant::now();
        while desk.act("status", &run)["event"] != "error" {
            assert!(start.elapsed() < support::PATIENCE, "{who:?}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        desk.kill();
        other.execute_batch("DROP TRIGGER broken_run; DROP TRIGGER broken_dispatch").unwrap();
        let (mut desk, _) = bench.desk_with(&[], NEW);
        for (id, limits) in [("r1", json!({})), ("r2", json!({"requests": 5}))] {
            let resumed = desk.call(json!({"op": "resume", "id": id, "run": run, "limits": limits}));
            assert_eq!(resumed["state"], "finished", "{who:?}: {resumed}");
        }
        assert_eq!(desk.act("status", &run)["code"], "request_unresolved");
        assert_eq!(desk.act("provisional", &run)["text"].as_str(), Some(&*RING[1].text.concat()));
        assert_eq!((bench.bodies().len(), bench.effects()), (3, 1), "{who:?}");
        assert_eq!(desk.usage(&run)["unresolved"], 1);
        desk.leave();
    }
}

fn a_host_says_how_much_more() {
    for who in EVERYBODY {
        let count = std::sync::atomic::AtomicUsize::new(0);
        let bench = Bench::new(*who, move |dialect, _, reply| {
            // The same words twice would be the end of it.
            let said: [&[&str]; 2] = [&[FIRST], &[SECOND]];
            dialect.play(reply, &words(said[count.fetch_add(1, Ordering::SeqCst)]));
        });
        let (mut desk, _) = bench.desk_with(&[], NEW);
        let run = desk.ask("s1", QUESTION, json!({"persist": true, "limits": {"requests": 1, "seconds": 600}}));
        let paused = desk.until(&run, "paused");
        assert_eq!((&paused["reason"], &paused["code"]), (&json!("limit"), &json!("requests")), "{paused}");
        // More of nothing, of something that there is no limit to, and of what nobody can count.
        for (limits, code) in [
            (json!({"requests": 0}), "invalid_request"),
            (json!({"seconds": 0}), "invalid_request"),
            (json!({"dollars": "0"}), "invalid_request"),
            (json!({"tokens": 5}), "invalid_request"),
            (json!({"dollars": "1.00"}), "no_such_limit"),
        ] {
            let refused = desk.call(json!({"op": "resume", "id": format!("{limits}"), "run": run, "limits": limits}));
            assert_eq!(refused["code"], code, "{limits}: {refused}");
        }
        desk.events.retain(|event| event["event"] != "paused");
        let more = json!({"op": "resume", "id": "more", "run": run, "limits": {"requests": 1, "seconds": 60}});
        assert_eq!(desk.call(more.clone())["state"], "active");
        let paused = desk.until(&run, "paused");
        assert_eq!((&paused["reason"], &paused["requests"]), (&json!("limit"), &json!(2)), "{paused}");
        assert_eq!(desk.until(&run, "resumed")["limits"], json!({"requests": 2, "seconds": 660}));
        // Whoever has not heard of it sends it again, and that adds nothing.
        assert_eq!(desk.call(more)["state"], "active");
        let other = json!({"op": "resume", "id": "more", "run": run, "limits": {"requests": 2}});
        assert_eq!(desk.call(other)["code"], "conflict");
        assert_eq!(desk.act("status", &run)["limits"], json!({"requests": 2, "seconds": 660}));
        assert_eq!(bench.bodies().len(), 2);
        desk.leave();
    }
}

#[cfg(windows)]
pub mod windows {
    use super::super::dialogs::{Desk, holds, input, user};
    use super::*;
    use rusqlite::Connection;

    pub const TESTS: &[(&str, fn())] = tests![
        an_error_leaves_the_last_attempt_and_a_way_to_go_on,
        a_request_that_was_turned_down_is_over,
        a_crash_leaves_every_attempt_that_was_finished,
        an_end_that_could_not_be_saved_is_still_the_end,
        a_limit_can_be_raised_and_nothing_else_raises_it,
        a_sum_with_an_unknown_part_is_unknown,
        #[cfg(feature = "chatgpt")]
        everything_goes_on_in_another_window_once_somebody_allows_more,
        nobody_else_pays_for_going_on,
        a_stop_is_the_end_while_going_on_as_well,
        another_question_leaves_earlier_work_alone,
        what_was_queued_waits_for_the_question_before_it,
        a_conversation_of_an_older_version_opens,
    ];

    fn database(world: &World) -> Connection {
        Connection::open(world.home().join("cli/conversations.db")).unwrap()
    }

    fn reopen(world: &World) -> Desk {
        reopen_with(world, &[])
    }

    fn reopen_with(world: &World, more: &[&str]) -> Desk {
        let sql = "SELECT id FROM conversation ORDER BY key DESC LIMIT 1";
        let id: String = database(world).query_row(sql, [], |row| row.get(0)).unwrap();
        Desk::with(world, &[&["resume", &id], more].concat(), &[])
    }

    /// What two windows say about four requests and the ones after them.
    #[cfg(feature = "chatgpt")]
    fn check_logs(first: &str, second: &str, bodies: &[String], finds_wrong: bool) {
        let read = |log: &str| -> Vec<Value> { log.lines().map(|line| serde_json::from_str(line).unwrap()).collect() };
        // The record that comes after that has a window without a file.
        let [first, second] = [first, second].map(|log| {
            for private in ["Step", "attempt:", "hold", "Note", "gAAAA", "SECRET", "rs_", "Bearer", "sk-"] {
                assert!(!log.contains(private), "{private}: {log}");
            }
            let [line] = &read(log)[..] else { panic!("one line for each: {log}") };
            line.clone()
        });
        assert_eq!(first["conversation"], second["conversation"]);
        assert!(first["conversation"].as_str().is_some_and(|id| id.starts_with('c')), "{first}");
        for (log, goes_on, earlier, requests) in [(&first, false, 0, 4), (&second, true, 4, 6)] {
            assert_eq!((&log["goes_on"], &log["earlier_requests"]), (&json!(goes_on), &json!(earlier)), "{log}");
            assert_eq!((&log["requests"], &log["is_delivered"]), (&json!(requests), &Value::Null), "{log}");
            assert_eq!(log["asked"], json!({"model": "gpt-6.3-astra", "effort": "high"}), "{log}");
            assert_eq!((&log["idle"]["withheld"], &log["idle"]["most_in_a_row"]), (&json!(1), &json!(3)), "{log}");
        }
        assert_eq!((&first["reason"], &first["code"]), (&json!("limit"), &json!("requests")));
        assert_eq!(first["provisional"], json!({"attempt": 1, "complete": true}));
        assert_eq!((&first["waits"], &second["waits"]), (&json!(true), &json!(finds_wrong)));
        assert_eq!(second["code"], if finds_wrong { json!("invalid_encrypted_content") } else { Value::Null });
        let each: Vec<_> = [&first, &second].into_iter().flat_map(|log| log["each"].as_array().unwrap()).collect();
        assert_eq!(each.len(), 6);
        for (at, (one, body)) in each.iter().zip(bodies).enumerate() {
            assert_eq!((&one["number"], &one["http_status"]), (&json!(at + 1), &json!(200)), "{one}");
            assert_eq!(one["attempt"], json!([1, 1, 1, 1, 2, 3][at]), "{one}");
            assert_eq!((&one["request_id"], &one["bytes"]), (&json!("known"), &json!(body.len())), "{one}");
            // The fourth has every tool that the others have, and may use none.
            assert_eq!(one["tools"], if at == 3 { "none" } else { "auto" }, "{one}");
            assert_eq!(one["reasoning_replay"]["encrypted_items_sent"], json!(at), "{one}");
            let is_wrong = finds_wrong && at == 5;
            assert_eq!(one["usage"], if is_wrong { "missing" } else { "partial" }, "{one}");
            assert_eq!(one["ended_by"], if is_wrong { "error" } else { "response.completed" }, "{one}");
            assert!(one["ms"]["terminal"].is_u64() && one["ms"]["head"].is_u64(), "{one}");
        }
        let error = json!({"code": "known", "type": "invalid_request_error", "cause": null,
            "parameter": "input[4].encrypted_content"});
        assert_eq!(each[5]["error"], if finds_wrong { error } else { Value::Null });
    }

    /// It may be a policy, or it is one, or nobody here knows. None of that is asked again, in this form or another.
    fn a_request_that_was_turned_down_is_over() {
        const FLAGGED: &str =
            "Invalid prompt: your prompt was flagged as potentially violating our usage policy. SECRET";
        let error = |code: &str, message: &str, parameter: Value| json!({"type": "invalid_request_error", "code": code, "message": message, "param": parameter});
        let probably = "probably because of a policy";
        let unclear = "a policy or a mistake in the request";
        let cases = [
            (error("invalid_prompt", FLAGGED, Value::Null), "turned this request down", probably, "policy_suspected"),
            (error("invalid_prompt", "SECRET", Value::Null), "turned this request down", unclear, "unknown"),
            (
                error("invalid_prompt", "SECRET violates our SECRET policy", Value::Null),
                "turned this request down",
                probably,
                "policy_suspected",
            ),
            (error("invalid_prompt", "SECRET", json!("input[2]")), "turned this request down", unclear, "unknown"),
            (
                error("invalid_prompt", "SECRET", json!("input[2].content")),
                "turned this request down",
                "a mistake in the request",
                "input",
            ),
            (error("a_new_SECRET", "SECRET", Value::Null), "The request failed", "with an unfamiliar code", "unknown"),
            (error("a_new_SECRET", FLAGGED, json!("input")), "The request failed", probably, "policy_suspected"),
            // The code says nothing, and what the rest says is new.
            (json!({"type": "a_new_SECRET", "code": null, "message": "SECRET"}), "The request failed", "", "unknown"),
            (json!({"code": null, "message": "SECRET", "param": "SECRET.new"}), "The request failed", "", "unknown"),
        ];
        for (error, sentence, why, cause) in cases {
            let is_prompt = error["code"] == "invalid_prompt";
            for way in ["error", "flat", "response.failed", "400", "403"] {
                // Such an answer has the same meaning for every code that nobody here knows.
                if way == "403" && !is_prompt {
                    continue;
                }
                // There the type is only that of the event, so nothing would be left of this error.
                if way == "flat" && error["type"] == "a_new_SECRET" {
                    continue;
                }
                let answer = error.clone();
                let world = play(move |number, _, reply| match number {
                    1 => say(reply, "a", FIRST),
                    2 if way.starts_with('4') => reply.json(way.parse().unwrap(), &json!({"error": answer})),
                    2 => {
                        reply.stream();
                        let failed = json!({"type": "response.failed", "response": {"id": "r", "error": answer}});
                        let mut flat = answer.clone();
                        flat["type"] = json!("error");
                        reply.event(&match way {
                            "error" => json!({"type": "error", "error": answer}),
                            "flat" => flat,
                            _ => failed,
                        });
                        reply.end();
                    }
                    3 => settle(reply),
                    _ => panic!("somebody was asked again"),
                });
                let mut desk = Desk::with(&world, &["--report", "log.jsonl"], &[]);
                desk.ready();
                desk.enter("/persist");
                desk.terminal.press("Does it hold for every n?\r");
                // This was typed before anybody could know.
                let shown = desk.ready();
                let why = if way == "400" && why.contains("unfamiliar") { "HTTP 400" } else { why };
                holds(&shown, &[sentence, why, "Attempt 1 was finished"]);
                assert!(!shown.contains("/resume") && !shown.contains("SECRET"), "{shown}");
                holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
                desk.leave();
                let mut desk = reopen(&world);
                let shown = desk.ready();
                holds(&shown, &[sentence, "Attempt 1 was finished"]);
                assert!(!shown.contains("Type /resume"), "{shown}");
                for again in ["/resume", "/resume 5"] {
                    holds(&desk.enter(again), &["There is nothing to go on with."]);
                }
                holds(&desk.enter("/attempt"), &[FIRST]);
                assert_eq!(world.questions().len(), 2, "{way}: {error}");
                let log = fs::read_to_string(world.scratch.path().join("log.jsonl")).unwrap();
                assert!(!log.contains("SECRET") && !log.contains("flagged"), "{log}");
                let log: Value = serde_json::from_str(&log).unwrap();
                // Without a type and without a code that Lemma knows, it is not even clear whether the request was wrong.
                let is_bare = way == "flat" && !is_prompt && error["param"].is_null();
                let cause = if is_bare { Value::Null } else { json!(cause) };
                assert_eq!((&log["each"][1]["error"]["cause"], &log["waits"]), (&cause, &json!(false)), "{way}: {log}");
                // Whoever asks something else gets the same history, with nothing left out of it.
                holds(&desk.enter("What is 1 + 1?"), &["It holds for every n."]);
                let bodies: Vec<_> = world.questions().into_iter().map(|request| request.body).collect();
                assert!(items(&bodies[2]).starts_with(&items(&bodies[1])), "{way}: {error}");
                desk.leave();
            }
        }
    }

    fn history(world: &World) -> String {
        let id: String = database(world).query_row("SELECT id FROM conversation", [], |row| row.get(0)).unwrap();
        finish(&mut world.lemma(&["history", &id]), b"").stdout
    }

    fn an_error_leaves_the_last_attempt_and_a_way_to_go_on() {
        let world = play(|number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => say(reply, "b", SECOND),
            3 => find_fault(reply),
            _ => settle(reply),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        let ended = desk.enter("Does it hold for every n?");
        holds(
            &ended,
            &[
                "The request failed",
                "invalid_encrypted_content",
                "Type /resume to go on with this question.",
                "Attempt 2 was finished before that, but it is not an answer yet. /attempt shows it.",
            ],
        );
        assert!(!ended.contains("SECRET"), "{ended}");
        // It is on the disk, so nobody is asked for it, now or in another window.
        let connections = world.connections();
        let shown = desk.enter("/attempt");
        holds(&shown, &["Attempt 2, finished, but not an answer, at: Does it hold for every n?", SECOND]);
        assert!(!shown.contains("First attempt"), "{shown}");
        desk.leave();
        let mut desk = reopen(&world);
        holds(&desk.ready(), &["The request failed", "Paused. Type /resume", "/attempt shows it."]);
        holds(&desk.enter("/attempt"), &[SECOND]);
        assert_eq!((world.questions().len(), world.connections()), (3, connections), "looking has asked somebody");

        // The next request does not repeat what was found wrong, but it knows what was found out.
        holds(&desk.enter("/resume"), &["works with a record of this conversation", "It holds for every n."]);
        let bodies: Vec<_> = world.questions().into_iter().map(|request| request.body).collect();
        assert_eq!(bodies.len(), 4);
        assert!(bodies[2].contains("encrypted_content") && !bodies[3].contains("encrypted_content"));
        for known in [FIRST, SECOND, "Does it hold for every n?"] {
            assert!(bodies[3].contains(known), "{known} is missing: {}", bodies[3]);
        }
        holds(&desk.enter("/attempt"), &["There is no attempt without an answer in this conversation."]);
        desk.leave();
        assert_eq!(history(&world).matches("The request failed").count(), 1);
    }

    fn a_crash_leaves_every_attempt_that_was_finished() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = play(move |number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => say(reply, "b", SECOND),
            3 => {
                reply.stream();
                let delta = "Third attempt: half an";
                reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": delta}));
                waiting.hold();
            }
            _ => settle(reply),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        desk.terminal.press("Does it hold?\r");
        gate.reached(1);
        desk.terminal.shows("half an");
        drop(desk);
        gate.open();
        let mut desk = reopen(&world);
        holds(
            &desk.ready(),
            &[SECOND, "Nobody knows whether it was answered", "That question is over.", "Attempt 2 was finished"],
        );
        for again in ["/resume", "/resume 5"] {
            holds(&desk.enter(again), &["There is nothing to go on with."]);
        }
        let shown = desk.enter("/attempt");
        holds(&shown, &["Attempt 2, finished", SECOND]);
        assert!(!shown.contains("half an"), "what broke off is no attempt: {shown}");
        assert_eq!(world.questions().len(), 3);
        holds(&desk.enter("Go on."), &["It holds for every n."]);
        let questions = world.questions();
        let last = questions.last().unwrap();
        assert!(last.body.contains(SECOND) && !last.body.contains("half an"), "{}", last.body);
        assert_eq!((questions.len(), input(last).contains(&user("Does it hold?"))), (4, true));
        holds(&desk.enter("/usage"), &["4 requests", "because nobody knows: the tokens of 1 request"]);
        desk.leave();
    }

    /// Another program keeps the store busy when the provider declines. Whoever looks next cannot know that, so the
    /// question must not go on.
    fn an_end_that_could_not_be_saved_is_still_the_end() {
        for (declines, said) in [(decline as fn(&mut Reply), "declined"), (point_to_a_policy, "under its rules")] {
            for dies in [false, true] {
                let gate = Gate::new();
                let waiting = gate.clone();
                let world = play(move |number, _, reply| match number {
                    1 => say(reply, "a", FIRST),
                    2 => {
                        waiting.hold();
                        declines(reply)
                    }
                    _ => settle(reply),
                });
                let mut desk = Desk::at(&world);
                desk.ready();
                desk.enter("/persist");
                desk.terminal.press("Does it hold?\r");
                gate.reached(1);
                let other = database(&world);
                other.execute_batch("BEGIN IMMEDIATE").unwrap();
                gate.open();
                let ended = desk.ready();
                holds(&ended, &[said, "The end of this answer could not be saved."]);
                assert!(!ended.contains("/resume"), "{ended}");
                holds(&desk.enter("/resume 5"), &["Another program is using the saved conversations."]);
                if dies {
                    drop(desk);
                    other.execute_batch("COMMIT").unwrap();
                    desk = reopen(&world);
                    holds(&desk.ready(), &["That question is over.", "Attempt 1 was finished"]);
                } else {
                    other.execute_batch("COMMIT").unwrap();
                }
                for again in ["/resume", "/resume 5"] {
                    holds(&desk.enter(again), &["There is nothing to go on with."]);
                }
                holds(&desk.enter("/attempt"), &["Attempt 1, finished", FIRST]);
                assert_eq!(world.questions().len(), 2);
                desk.leave();
            }
        }
    }

    fn a_limit_can_be_raised_and_nothing_else_raises_it() {
        let world = play(|number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => say(reply, "b", SECOND),
            3 => say(reply, "c", "Third attempt: only the even case is left."),
            _ => settle(reply),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/limits 2");
        desk.enter("/persist");
        let reached = desk.enter("Does it hold?");
        holds(
            &reached,
            &["Request limit reached.", "/resume 10 to give this question 10 more requests", "Attempt 2 was"],
        );
        holds(&desk.enter("/resume"), &["Request limit reached.", "/resume 10"]);
        holds(&desk.enter("/resume soon"), &["Say how much more this question may use"]);
        assert_eq!(world.questions().len(), 2);
        holds(
            &desk.enter("/resume 1"),
            &["request 3 of 3", "only the even case", "Request limit reached.", "Attempt 3"],
        );
        assert_eq!(world.questions().len(), 3);
        desk.leave();
        // Another window has to be told as well.
        let mut desk = reopen(&world);
        let opened = desk.ready();
        holds(&opened, &["Request limit reached.", "/resume 10 to give this question 10 more requests"]);
        assert!(!opened.contains("Paused."), "going on alone would not help: {opened}");
        holds(&desk.enter("/resume 5m 2"), &["request 4 of 5", "It holds for every n."]);
        holds(&desk.enter("/resume 5"), &["There is nothing to go on with."]);
        assert_eq!(world.questions().len(), 4);
        desk.leave();
    }

    /// Nobody knows what a lost request has cost, and what comes after it does not change that.
    fn a_sum_with_an_unknown_part_is_unknown() {
        let world = play(|number, _, reply| match number {
            1 => break_off(reply),
            _ => settle(reply),
        });
        world.choose("api_key", |_| {});
        let mut desk = Desk::with(&world, &["--report", "log.jsonl"], &[]);
        desk.ready();
        holds(&desk.enter("Does it hold for every n?"), &["Type /resume"]);
        holds(&desk.enter("/resume"), &["It holds for every n."]);
        let log = fs::read_to_string(world.scratch.path().join("log.jsonl")).unwrap();
        let log: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!((log.len(), &log[0]["dollars"], &log[1]["dollars"]), (2, &Value::Null, &Value::Null), "{log:?}");
        assert!(log[1]["each"][0]["dollars"].is_string(), "this one is known: {}", log[1]);
        desk.leave();
    }

    /// Three replies with nothing but notes, one request without tools, an attempt, the limit, another process, and five
    /// more requests. In the second round the provider then finds the history wrong.
    #[cfg(feature = "chatgpt")]
    fn everything_goes_on_in_another_window_once_somebody_allows_more() {
        const WORK: &str = "Step 1 holds, because the square of x is a multiple of the relation. Step 2 is open.";
        for finds_wrong in [false, true] {
            let world = play(move |number, _, reply| {
                let named = |name: &str| format!("{name}{number}");
                match number {
                    1..=3 => {
                        let note = call(&named("n"), &format!("Note {number}: step 2 is open."));
                        reply.stream();
                        reply.chunk(completed(&[thought(&named("n"), 900 + number), note].join(","), "").as_bytes());
                        reply.end();
                    }
                    4 => say(reply, "work", WORK),
                    5 => say(reply, "second", SECOND),
                    6 if finds_wrong => find_fault(reply),
                    _ => settle(reply),
                }
            });
            let mut desk = Desk::with(&world, &["--report", "first.jsonl"], &[]);
            desk.ready();
            let efforts = desk.enter("/effort");
            let high = efforts.lines().find(|line| line.trim_end().ends_with("  High")).expect("it is offered");
            holds(&desk.enter(high.trim().split(' ').next().unwrap()), &["GPT-6.3 Astra · High"]);
            desk.enter("/limits 4 60m");
            holds(&desk.enter("/persist"), &["for up to 1 hour or 4 requests"]);
            let ended = desk.enter("Does it hold for every n?");
            holds(&ended, &["Request limit reached.", "4 requests, 0 checks, 1 attempt", "Attempt 1 was finished"]);
            let attempt = |shown: String| {
                holds(&shown, &["Attempt 1, finished, but not an answer", "Step 1 holds", "Step 2 is"]);
                shown[shown.find("Attempt 1,").unwrap()..shown.find("\u{2500}\u{2500}").unwrap()].to_owned()
            };
            let (before, connections) = (attempt(desk.enter("/attempt")), world.connections());
            desk.leave();
            // Another process. Looking around there asks nobody.
            let mut desk = reopen_with(&world, &["--report=second.jsonl"]);
            holds(&desk.ready(), &["Request limit reached.", "/resume 10 to give", "Attempt 1 was finished"]);
            assert_eq!(attempt(desk.enter("/attempt")), before);
            holds(&desk.enter("/usage"), &["4 requests, 0 checks, 1 attempt"]);
            history(&world);
            assert_eq!((world.questions().len(), world.connections()), (4, connections));
            let log = |name: &str| fs::read_to_string(world.scratch.path().join(name)).unwrap();
            assert_eq!(log("second.jsonl"), "", "nothing has been asked yet");

            let shown = desk.enter("/resume 5");
            holds(&shown, &["request 5 of 9", SECOND, "request 6 of 9"]);
            if finds_wrong {
                holds(&shown, &["The request failed", "Attempt 2 was finished"]);
                desk.leave();
                desk = reopen(&world);
                holds(&desk.ready(), &["Paused. Type /resume", "Attempt 2 was finished"]);
                holds(&desk.enter("/attempt"), &[SECOND]);
                assert_eq!(world.questions().len(), 6);
                holds(&desk.enter("/resume"), &["works with a record of this conversation", "It holds for every n."]);
            } else {
                holds(&shown, &["It holds for every n."]);
            }
            let bodies: Vec<_> = world.questions().into_iter().map(|request| request.body).collect();
            assert_eq!(bodies.len(), if finds_wrong { 7 } else { 6 });
            check_logs(&log("first.jsonl"), &log("second.jsonl"), &bodies, finds_wrong);
            // Each request has all of the one before, letter for letter, and all that has come since.
            let more = added(&bodies[..6]);
            let sealed = |body: &str| body.matches("encrypted_content").count();
            assert_eq!(bodies[..6].iter().map(|body| sealed(body)).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
            assert!(more[3].contains(&&*thought("work", 900)) && more[3].contains(&&*message("work", "", WORK)));
            for body in &bodies {
                let body: Value = serde_json::from_str(body).unwrap();
                assert_eq!((&body["model"], &body["reasoning"]["effort"]), (&json!("gpt-6.3-astra"), &json!("high")));
                let of = |kind: &str| -> Vec<String> {
                    let all = body["input"].as_array().unwrap().iter().filter(|item| item["type"] == kind);
                    all.map(|item| item["call_id"].to_string()).collect()
                };
                assert_eq!(of("function_call"), of("function_call_output"), "each call has its result, once");
            }
            let restricted = |body: &String| body.contains(r#""tool_choice":"none""#);
            assert_eq!(bodies.iter().position(restricted), Some(3));
            assert_eq!(bodies.iter().filter(|body| restricted(body)).count(), 1);
            if let Some(last) = bodies.get(6) {
                assert_eq!((sealed(last), items(last).len() < items(&bodies[5]).len()), (0, true));
                // Notes replace each other, so the last one stands for all of them.
                for known in ["Does it hold for every n?", "Note 3: step 2 is open.", WORK, SECOND] {
                    assert!(last.contains(known), "{known} is missing: {last}");
                }
            }
            desk.leave();
        }
    }

    fn nobody_else_pays_for_going_on() {
        let world = play(|number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => break_off(reply),
            _ => reply.json(401, &json!({"error": {"code": "invalid_api_key", "message": "SECRET"}})),
        });
        world.choose("api_key", |_| {});
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        holds(&desk.enter("Does it hold?"), &["The connection was cut", "Attempt 1 was finished"]);
        // The key was revoked. That is the end of this try, and the question waits.
        holds(&desk.enter("/resume"), &["OpenAI did not accept this API key.", "Attempt 1 was finished"]);
        assert_eq!(world.questions().len(), 3);
        // Another key is another payer, whoever has put it there.
        world.save("cli/openai", &json!({"id": "another", "key": NEW_KEY}).to_string());
        holds(&desk.enter("/resume"), &["The saved account or key has changed in the meantime, so nothing was sent."]);
        holds(&desk.enter("/attempt"), &[FIRST]);
        let paid = |request: &Received| request.header("authorization").contains(NEW_KEY);
        assert!(world.questions().len() == 3 && !world.questions().iter().any(paid));
        desk.leave();
    }

    fn a_stop_is_the_end_while_going_on_as_well() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = play(move |number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => break_off(reply),
            _ => {
                reply.stream();
                waiting.hold();
            }
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        desk.enter("Does it hold?");
        desk.terminal.press("/resume\r");
        gate.reached(1);
        holds(&desk.enter("/stop"), &["Stopped."]);
        gate.open();
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        holds(&desk.enter("/attempt"), &["Attempt 1, finished", FIRST]);
        assert_eq!(world.questions().len(), 3);
        desk.leave();
    }

    fn another_question_leaves_earlier_work_alone() {
        let world = play(|number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => break_off(reply),
            _ => say(reply, "c", "Paris."),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        desk.enter("Does it hold?");
        // Whoever goes on decides again about Persist, and it goes where the next request goes.
        holds(&desk.enter("/persist"), &["for the question that is paused", "A new question gets it instead."]);
        holds(&desk.enter("/persist off"), &["Persist off for the question that is paused."]);
        holds(&desk.enter("What is the capital of France?"), &["Paris.", "Persist off"]);
        holds(&desk.enter("/attempt"), &["Attempt 1, finished, but not an answer, at: Does it hold?", FIRST]);
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        desk.leave();
        let printed = history(&world);
        assert_eq!(printed.matches("The connection was cut").count(), 1, "{printed}");
        assert!(!printed.contains("Stopped."), "nobody has stopped it: {printed}");
        assert_eq!(world.questions().len(), 3);
    }

    fn what_was_queued_waits_for_the_question_before_it() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = play(move |number, _, reply| match number {
            1 => {
                reply.stream();
                waiting.hold();
                reply.hang_up();
            }
            _ => say(reply, "c", "Paris."),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.terminal.press("Does it hold?\r");
        gate.reached(1);
        desk.terminal.press("What is the capital of France?\r");
        desk.terminal.shows("Queued until");
        gate.open();
        let ended = desk.ready();
        holds(
            &ended,
            &["Type /resume to go on", "Not sent: What is the capital", "It waits for the question before it."],
        );
        assert!(!ended.contains("to drop it"), "{ended}");
        desk.enter("/stop");
        assert_eq!(world.questions().len(), 1);
        holds(&desk.enter("/resume"), &["Paris."]);
        assert_eq!(world.questions().len(), 2);
        desk.leave();
    }

    fn a_conversation_of_an_older_version_opens() {
        let world = play(|number, _, reply| match number {
            1 => say(reply, "a", FIRST),
            2 => break_off(reply),
            _ => say(reply, "c", "Paris."),
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("/persist");
        desk.enter("Does it hold?");
        desk.leave();
        // This is what such a question has left behind before.
        let sql = "UPDATE run SET status = 'finished', \
            work = json_remove(work, '$.draft', '$.begins', '$.is_cut_off')";
        assert_eq!(database(&world).execute(sql, []), Ok(1));
        let mut desk = reopen(&world);
        let opened = desk.ready();
        holds(&opened, &["Does it hold?", FIRST, "The connection was cut"]);
        assert!(!opened.contains("/attempt") && !opened.contains("Paused"), "{opened}");
        holds(&desk.enter("/attempt"), &["There is no attempt without an answer in this conversation."]);
        holds(&desk.enter("What is the capital of France?"), &["Paris."]);
        assert_eq!(world.questions().len(), 3);
        desk.leave();
    }
}
