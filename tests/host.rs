//! `lemma serve --stdio`, driven through real pipes by a separate process.

mod support;

use support::{Host, Scratch, finish, lemma};

const FRAME: usize = 1024 * 1024;

fn error(id: Option<&str>, code: &str) -> String {
    let id = id.map_or("null".to_owned(), |id| format!("{id:?}"));
    let retryable = code == "busy";
    format!(r#"{{"v":1,"event":"error","id":{id},"code":"{code}","retryable":{retryable}}}"#)
}

#[test]
fn a_live_host_is_offered_api_keys_only() {
    let scratch = Scratch::new();
    let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio"]));
    host.send(r#"{"v":1,"op":"hello","id":"h1","client":"native-test","capabilities":[]}"#);
    assert_eq!(
        host.line(),
        r#"{"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","cost_limit"]}"#
    );
    host.send(r#"{"v":1,"op":"start","id":"s2","prompt":"hello","auth":"chatgpt"}"#);
    assert_eq!(host.line(), error(Some("s2"), "auth_not_allowed"));
    host.send(r#"{"v":1,"op":"start","id":"s3","prompt":"hello","auth":"api_key"}"#);
    assert_eq!(host.line(), error(Some("s3"), "api_key_required"));
    // Leaving out the method means the same thing, and a refusal does not use up the ID.
    host.send(r#"{"v":1,"op":"start","id":"s3","prompt":"hello"}"#);
    assert_eq!(host.line(), error(Some("s3"), "api_key_required"));
    host.send(r#"{"v":1,"op":"shutdown","id":"q1"}"#);
    assert_eq!(host.line(), r#"{"v":1,"event":"ack","id":"q1","state":"closing"}"#);
    let (status, stderr) = host.end();
    assert_eq!((status.code(), stderr.as_str()), (Some(0), ""));
}

#[test]
fn bad_input_is_answered_without_ending_the_session() {
    let scratch = Scratch::new();
    let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio"]));

    // Only a supported hello opens a session.
    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
    assert_eq!(host.line(), error(Some("s1"), "hello_required"));
    host.send(r#"{"v":2,"op":"hello","id":"h0"}"#);
    assert_eq!(host.line(), error(Some("h0"), "unsupported_version"));
    host.send(r#"{"op":"hello","id":"h0"}"#);
    assert_eq!(host.line(), error(Some("h0"), "unsupported_version"));
    assert_eq!(host.hello()["event"], "ready");
    host.send(r#"{"v":1,"op":"hello","id":"h2"}"#);
    assert_eq!(host.line(), error(Some("h2"), "already_open"));

    for (frame, id, code) in [
        (&b"{"[..], None, "malformed"),
        (b"", None, "malformed"),
        (b"[]", None, "malformed"),
        (b"{\"v\":1,\"op\":\"start\",\"id\":\"\xff\"}", None, "malformed"),
        (br#"{"v":1,"op":"start","id":"s1","prompt":"hello"} {}"#, None, "malformed"),
        (br#"{"v":1,"op":"start","prompt":"hello"}"#, None, "invalid_request"),
        (br#"{"v":1,"op":"start","id":7,"prompt":"hello"}"#, None, "invalid_request"),
        (br#"{"v":1,"op":"start","id":"","prompt":"hello"}"#, None, "invalid_request"),
        (br#"{"v":1,"op":"start","id":"a1"}"#, Some("a1"), "invalid_request"),
        (br#"{"v":1,"op":"start","id":"a2","prompt":" \n"}"#, Some("a2"), "invalid_request"),
        (br#"{"v":1,"op":"start","id":"a3","prompt":"hello","persist":"yes"}"#, Some("a3"), "invalid_request"),
        (br#"{"v":1,"op":"start","id":"a4","prompt":"hello","max_cost":2}"#, Some("a4"), "invalid_request"),
        (br#"{"v":1,"op":"start","id":"a5","prompt":"hello","limits":{"requests":0}}"#, Some("a5"), "invalid_request"),
        (br#"{"v":1,"op":"stop","id":"a6"}"#, Some("a6"), "invalid_request"),
        (br#"{"v":1,"op":"stop","id":"a7","run":"r9"}"#, Some("a7"), "unknown_run"),
        (br#"{"v":1,"op":"steer","id":"a8","run":"r1"}"#, Some("a8"), "unsupported_operation"),
        (br#"{"v":1,"id":"a9"}"#, Some("a9"), "unsupported_operation"),
    ] {
        host.write(frame);
        host.write(b"\n");
        assert_eq!(host.line(), error(id, code), "{}", String::from_utf8_lossy(frame));
    }
    let long = "i".repeat(129);
    host.send(&format!(r#"{{"v":1,"op":"start","id":"{long}","prompt":"hello"}}"#));
    assert_eq!(host.line(), error(None, "invalid_request"));

    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
    assert_eq!(host.line(), error(Some("s1"), "api_key_required"));
}

#[test]
fn frames_are_bounded_exactly() {
    let scratch = Scratch::new();
    let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio"]));
    host.hello();
    let sized = |bytes: usize| {
        let empty = r#"{"v":1,"op":"start","id":"s1","prompt":""}"#;
        empty.replace(r#":""}"#, &format!(r#":"{}"}}"#, "p".repeat(bytes - empty.len())))
    };
    assert_eq!(sized(FRAME).len(), FRAME);
    host.send(&sized(FRAME));
    assert_eq!(host.line(), error(Some("s1"), "api_key_required"));
    host.send(&sized(FRAME + 1));
    assert_eq!(host.line(), error(None, "frame_too_large"));
    // Far beyond the limit, and in many pieces.
    for _ in 0..5 {
        host.write(&vec![b'x'; FRAME]);
    }
    host.send("");
    assert_eq!(host.line(), error(None, "frame_too_large"));
    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
    assert_eq!(host.line(), error(Some("s1"), "api_key_required"));
}

#[test]
fn the_child_ends_with_its_input() {
    for opened in [false, true] {
        let scratch = Scratch::new();
        let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio"]));
        if opened {
            host.hello();
        }
        host.write(br#"{"v":1,"op":"start","id":"s1""#);
        drop(host.stdin.take());
        let (status, stderr) = host.end();
        assert_eq!((status.code(), stderr.as_str()), (Some(0), ""), "opened: {opened}");
    }
}

#[test]
fn a_bad_launch_never_writes_to_standard_output() {
    let scratch = Scratch::new();
    let done = finish(lemma(&scratch).args(["serve", "--stdio", "--auth", "chatgpt"]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
}

#[cfg(feature = "demo")]
mod demo {
    use super::*;
    use serde_json::{Value, json};
    use support::text;

    const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";

    fn host(scratch: &Scratch) -> Host {
        let mut host = Host::start(lemma(scratch).args(["serve", "--stdio", "--demo"]));
        host.hello();
        host
    }

    fn start(id: &str, prompt: &str, persist: bool) -> String {
        json!({"v": 1, "op": "start", "id": id, "prompt": prompt, "persist": persist}).to_string()
    }

    /// Sequence numbers have no gaps, and the run ends exactly once.
    fn well_formed(events: &[Value]) {
        for (index, event) in events.iter().enumerate() {
            assert_eq!(event["seq"], index as u64 + 1, "{event}");
            assert_eq!(event["run"], events[0]["run"]);
            assert_eq!(event["event"] == "finished", index + 1 == events.len());
        }
    }

    #[test]
    fn the_greeting_matches_the_documented_exchange() {
        let scratch = Scratch::new();
        let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio", "--demo"]));
        host.send(r#"{"v":1,"op":"hello","id":"h1","client":"native-test","capabilities":[]}"#);
        assert_eq!(
            host.line(),
            r#"{"v":1,"event":"ready","id":"h1","demo":true,"durable":false,"auth_methods":[],"capabilities":["start","stop","shutdown","cost_limit"]}"#
        );
        host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello","persist":false}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"accepted","id":"s1","run":"r1","seq":1}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"text","run":"r1","seq":2,"delta":"Hello!"}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"finished","run":"r1","seq":3,"reason":"answered"}"#);
    }

    #[test]
    fn persist_decides_whether_the_same_question_goes_on() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);

        host.send(&start("s1", QUESTION, false));
        let off = host.until("finished");
        well_formed(&off);
        let checks: Vec<_> = off.iter().filter(|event| event["event"] == "check").collect();
        assert_eq!(checks.len(), 1);
        assert_eq!((&checks[0]["accepted"], &checks[0]["evidence"]), (&json!(false), &Value::Null));
        let end = off.last().unwrap();
        assert_eq!(
            *end,
            json!({"v":1,"event":"finished","run":"r1","seq":end["seq"],"reason":"unverified","requests":2,"checks":1})
        );

        host.send(&start("s2", QUESTION, true));
        let on = host.until("finished");
        well_formed(&on);
        let end = on.last().unwrap();
        assert_eq!(
            *end,
            json!({"v":1,"event":"finished","run":"r2","seq":end["seq"],"reason":"supported",
                "evidence":"qx2-square-zero(0,1)","requests":4,"checks":2,"attempts":2})
        );
        let next = on.iter().position(|event| event["event"] == "attempt").unwrap();
        assert_eq!(on[next]["attempt"], 2);
        assert_eq!(text(&on[..next]), text(&off), "the first attempts differ");
        assert!(text(&on[next..]).ends_with("Evidence: qx2-square-zero(0,1)"));
    }

    #[test]
    fn frames_survive_any_split() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        // One byte at a time, through the middle of characters and escapes.
        for byte in start("s1", "é\nℚ\\ \"🦀\"", false).bytes().chain(*b"\r\n") {
            host.write(&[byte]);
        }
        let split = host.until("finished");
        assert!(text(&split).contains("é\nℚ\\ \"🦀\""), "{}", text(&split));

        // Several commands in one write.
        let burst = [start("s2", "hello", false), start("s3", "hello", false), start("s2", "hello", false)];
        host.send(&burst.join("\n"));
        let mut seen = Vec::new();
        while seen.iter().filter(|event: &&Value| event["event"] == "finished").count() < 1
            || seen.iter().filter(|event| event.get("id").is_some()).count() < 3
        {
            seen.push(host.event());
        }
        let about = |id: &str| seen.iter().filter(|event| event["id"] == id).cloned().collect::<Vec<_>>();
        assert_eq!(about("s2").len(), 2);
        assert!(about("s2").iter().all(|event| event["event"] == "accepted" && event["run"] == "r2"));
        assert_eq!(about("s3").len(), 1);
    }

    #[test]
    fn stop_is_acknowledged_during_a_held_reply() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        host.send(&start("s1", "wait", true));
        assert_eq!(host.event()["event"], "accepted");
        assert_eq!(host.event()["event"], "text");

        host.send(&start("s2", "hello", false));
        assert_eq!(host.until("error").last().unwrap()["code"], "busy");

        host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"ack","id":"c1","run":"r1","state":"stopping"}"#);
        let end = host.event();
        assert_eq!((&end["event"], &end["reason"]), (&json!("finished"), &json!("stopped")));

        // Stopping again reports the known state and restarts nothing.
        host.send(r#"{"v":1,"op":"stop","id":"c2","run":"r1"}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"ack","id":"c2","run":"r1","state":"finished","reason":"stopped"}"#);
        // The refused start left nothing behind.
        host.send(&start("s2", "hello", false));
        let next = host.until("finished");
        well_formed(&next);
        assert_eq!((next[0]["run"].as_str(), text(&next).as_str()), (Some("r2"), "Hello!"));
    }

    #[test]
    fn a_repeated_start_attaches_and_a_changed_one_conflicts() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        host.send(&start("s1", "wait", false));
        host.until("text");
        host.send(&start("s1", "wait", false));
        assert_eq!(
            host.until("accepted").last().unwrap(),
            &json!({"v":1,"event":"accepted","id":"s1","run":"r1","seq":1,"state":"active"})
        );
        host.send(&start("s1", "wait", true));
        assert_eq!(host.line(), error(Some("s1"), "conflict"));
        host.send(&start("s1", "hello", false));
        assert_eq!(host.line(), error(Some("s1"), "conflict"));
        host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
        host.until("finished");
        host.send(&start("s1", "wait", false));
        assert_eq!(
            host.event(),
            json!({"v":1,"event":"accepted","id":"s1","run":"r1","seq":1,"state":"finished","reason":"stopped"})
        );
        host.send(&start("s2", "hello", false));
        assert_eq!(host.event()["run"], "r2", "the repeated start created a run");
    }

    #[test]
    fn a_host_can_bound_a_run() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        host.send(
            &json!({"v":1,"op":"start","id":"s1","prompt":QUESTION,"persist":true,"limits":{"requests":2}}).to_string(),
        );
        let events = host.until("finished");
        let end = events.last().unwrap();
        assert_eq!((&end["reason"], &end["code"], &end["requests"]), (&json!("limit"), &json!("requests"), &json!(2)));
        host.send(&json!({"v":1,"op":"start","id":"s2","prompt":"wait","limits":{"seconds":1}}).to_string());
        let events = host.until("finished");
        let end = events.last().unwrap();
        assert_eq!((&end["reason"], &end["code"]), (&json!("limit"), &json!("time")));
    }

    /// Each thread asks for half of all addresses. There is room for the one that reads, and for no other.
    #[cfg(windows)]
    #[test]
    fn a_run_that_cannot_begin_is_refused() {
        let scratch = Scratch::new();
        let half = (1u64 << 46).to_string();
        let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio", "--demo"]).env("RUST_MIN_STACK", half));
        host.hello();
        host.send(&start("s1", "hello", false));
        assert_eq!(host.line(), error(Some("s1"), "internal"));
        host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
        assert_eq!(host.line(), error(Some("c1"), "unknown_run"));
        host.send(r#"{"v":1,"op":"shutdown","id":"q1"}"#);
        assert_eq!(host.line(), r#"{"v":1,"event":"ack","id":"q1","state":"closing"}"#);
        let (status, stderr) = host.end();
        assert_eq!((status.code(), stderr.as_str()), (Some(0), ""));
    }

    #[test]
    fn a_demo_never_accepts_an_account() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        for auth in ["api_key", "chatgpt"] {
            host.send(&json!({"v":1,"op":"start","id":"s1","prompt":"hello","auth":auth}).to_string());
            assert_eq!(host.line(), error(Some("s1"), "auth_not_allowed"));
        }
    }

    #[test]
    fn shutdown_and_end_of_input_stop_the_active_run() {
        for command in [Some(r#"{"v":1,"op":"shutdown","id":"q1"}"#), None] {
            let scratch = Scratch::new();
            let mut host = host(&scratch);
            host.send(&start("s1", "wait", false));
            host.until("text");
            match command {
                Some(line) => {
                    host.send(line);
                    assert_eq!(host.line(), r#"{"v":1,"event":"ack","id":"q1","state":"closing"}"#);
                }
                None => drop(host.stdin.take()),
            }
            let end = host.event();
            assert_eq!((&end["event"], &end["reason"]), (&json!("finished"), &json!("stopped")));
            let (status, stderr) = host.end();
            assert_eq!((status.code(), stderr.as_str()), (Some(0), ""));
        }
    }

    #[test]
    fn a_broken_output_ends_the_child_although_its_input_stays_open() {
        let scratch = Scratch::new();
        let mut host = Host::start_unread(lemma(&scratch).args(["serve", "--stdio", "--demo"]));
        host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
        host.send(&start("s1", "count", false));
        drop(host.child.stdout.take());
        assert_eq!(support::wait(&mut host.child).code(), Some(1));
    }

    #[test]
    fn stop_works_while_the_reader_is_stalled() {
        let scratch = Scratch::new();
        let mut host = Host::start_unread(lemma(&scratch).args(["serve", "--stdio", "--demo"]));
        host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
        // The reply is several times larger than the queue and the pipe together, so the run has to stall.
        host.send(&start("s1", "count", false));
        host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
        host.read();
        host.until("ready");
        let mut events = host.until("finished");
        let ack = events.iter().position(|event| event["event"] == "ack").expect("an acknowledgement");
        assert_eq!(events.remove(ack)["state"], "stopping");
        well_formed(&events);
        assert_eq!(events.last().unwrap()["reason"], "stopped");
        let numbers = text(&events);
        assert!(numbers.len() < 400_000, "the run did not stop: {} bytes", numbers.len());
        host.send(&start("s2", "hello", false));
        assert_eq!(text(&host.until("finished")), "Hello!");
    }

    #[test]
    fn a_hundred_runs_fit_in_one_child() {
        let scratch = Scratch::new();
        let mut host = host(&scratch);
        for number in 1..=100 {
            host.send(&start(&format!("s{number}"), "hello", false));
            let events = host.until("finished");
            assert_eq!((events.len(), events[0]["run"].as_str().unwrap()), (3, format!("r{number}").as_str()));
        }
    }
}

#[test]
fn a_host_that_needs_what_nobody_has_is_told_so_and_can_ask_for_less() {
    let scratch = Scratch::new();
    let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio"]));
    for requires in [
        r#"["execution"]"#,
        r#"["durable","recovery","workspace","execution"]"#,
        r#"["durable","telepathy"]"#,
        r#"["workspace"]"#,
        r#""start""#,
        "[1]",
    ] {
        host.send(&format!(r#"{{"v":1,"op":"hello","id":"h0","capabilities":["recovery"],"requires":{requires}}}"#));
        assert_eq!(host.line(), error(Some("h0"), "unsupported_capability"), "{requires}");
        host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello"}"#);
        assert_eq!(host.line(), error(Some("s1"), "hello_required"));
    }
    host.send(r#"{"v":1,"op":"hello","id":"h1","capabilities":["telepathy"],"requires":["start","stop"]}"#);
    assert_eq!(
        host.line(),
        r#"{"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","cost_limit"]}"#
    );
    // Nothing for a project can be used without being asked for.
    for op in ["models", "approve", "reject", "result", "set_permission"] {
        host.send(&format!(r#"{{"v":1,"op":"{op}","id":"x1","run":"r1"}}"#));
        assert_eq!(host.line(), error(Some("x1"), "unsupported_operation"), "{op}");
    }
    drop(host.stdin.take());
    assert_eq!(host.end().0.code(), Some(0));
}
