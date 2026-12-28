//! OpenAI's own persistent reasoning from end to end. No released build can do any of this, so the children here are told
//! that they may. OpenAI is a server on this computer that follows its guide to the letter.

use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicUsize};

use lemma::store::wall;
use support::timed::{Verdict, complete, expire, is_native, judge, opening, thought, turn_away, words};

use super::providers::{CLAUDE_KEY, claude};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_run_leaves_time_and_effort_to_openai,
    what_cannot_work_like_that_sends_nothing,
    options_that_contradict_it_open_nothing,
    a_run_out_of_time_says_whose_time_that_was,
    a_limit_of_lemma_ends_a_response_that_goes_on,
    what_nobody_confirms_is_said_even_if_nobody_reads_the_rest,
    what_it_has_cost_too_much_is_said_even_if_nobody_reads_the_rest,
    a_host_never_works_like_that,
];

const ANSWER: &str = "It holds for every n.";
const REMARK: &str = "I will look at n modulo 6.";
const OPEN: &[(&str, &str)] = &[("NATIVE", "1")];
/// Every way to say something about it in a request.
const FIELDS: [&str; 6] = ["experimental", "persistent", "clock", "max_tool_calls", "include", "reasoning_deadline"];

/// A person with a key whose usual model can work like that, and OpenAI. How far its clock is ahead can change.
fn world(
    ahead: &'static AtomicI64,
    answer: impl Fn(usize, &Verdict, &Value, &mut Reply) + Send + Sync + 'static,
) -> World {
    let count = AtomicUsize::new(0);
    let world = World::new(move |request, reply| {
        assert_eq!(request.path, "/v1/responses");
        let (body, now) = (request.json(), wall()() + ahead.load(Ordering::SeqCst));
        if request.header("authorization").starts_with("Bearer access-") {
            assert!(!FIELDS.iter().any(|field| request.body.contains(&format!("\"{field}"))), "{}", request.body);
        }
        match judge(&body, now) {
            Verdict::Wrong(words) => panic!("{words}: {}", request.body),
            Verdict::Late => turn_away(reply, "SECRET"),
            verdict => answer(count.fetch_add(1, Ordering::SeqCst) + 1, &verdict, &body, reply),
        }
    });
    world.choose("api_key", |settings| settings.api_key = Some(choice("gpt-6.3-astra", "GPT-6.3 Astra", "high")));
    world
}

fn on_time() -> &'static AtomicI64 {
    Box::leak(Box::default())
}

/// The usual end: the model says what it is about to do, thinks and answers. An ordinary request only gets the answer.
fn settle(verdict: &Verdict, body: &Value, reply: &mut Reply) {
    if !is_native(body) {
        return complete(reply, &[words("final_answer", ANSWER)], (100, 20));
    }
    let own = [words("commentary", REMARK), thought("t"), words("final_answer", ANSWER)];
    complete(reply, &[opening(verdict, wall()()), own.into()].concat(), (900, 200));
}

fn run(world: &World, arguments: &[&str], environment: &[(&str, &str)]) -> support::Finished {
    let mut command = world.lemma(&[&["run"], arguments, &["Is n³ - n a multiple of 6?"]].concat());
    finish(command.envs(environment.iter().copied()), b"")
}

/// Whoever was to read the answer is gone. This gives what a person still gets to see.
fn run_unread(world: &World) -> (i32, String) {
    let mut command = world.lemma(&["run", "--native-persist", "Is n³ - n a multiple of 6?"]);
    let command = command.envs(OPEN.iter().copied()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    drop(child.stdout.take());
    let done = child.wait_with_output().unwrap();
    (done.status.code().unwrap(), String::from_utf8(done.stderr).unwrap())
}

fn a_run_leaves_time_and_effort_to_openai() {
    let world = world(on_time(), |_, verdict, body, reply| settle(verdict, body, reply));
    let done = run(&world, &["--native-persist", "--usage", "--report", "r.json"], OPEN);
    assert_eq!((done.code(), done.stdout.as_str()), (0, "It holds for every n.\n"), "{}", done.stderr);
    // Whoever pays is named before anything else, and what the model says on the way is not the answer.
    let first = done.stderr.lines().next().unwrap();
    assert_eq!(first, "lemma: GPT-6.3 Astra - Native Persist - effort: OpenAI - OpenAI API key");
    assert!(done.stderr.contains(REMARK), "{}", done.stderr);
    let body = world.questions()[0].json();
    assert!(is_native(&body) && body["reasoning"].get("effort").is_none(), "{body}");
    assert!(!body.to_string().contains("\"name\":\"report\""), "one attempt is all there is");
    let report: Value = serde_json::from_slice(&fs::read(world.scratch.path().join("r.json")).unwrap()).unwrap();
    assert_eq!((&report["native"], &report["persist"]), (&json!(true), &json!(false)));
    assert_eq!(report["asked"], json!({"model": "gpt-6.3-astra", "effort": null}));
    assert_eq!((&report["limits"]["seconds"], &report["limits"]["dollars"]), (&json!(900), &json!("2.00")));
    assert_eq!((&report["requests"], &report["attempts"]), (&json!(1), &json!(1)));

    // Nothing of that stays for the next run, and a report about something else does not mention it.
    let done = run(&world, &["--report", "s.json"], OPEN);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(done.stderr.starts_with("lemma: GPT-6.3 Astra - High - OpenAI API key"), "{}", done.stderr);
    assert_eq!(world.questions()[1].json()["reasoning"], json!({"effort": "high"}));
    let report = fs::read_to_string(world.scratch.path().join("s.json")).unwrap();
    assert!(!report.contains("native"), "{report}");
}

fn what_cannot_work_like_that_sends_nothing() {
    let world = world(on_time(), |_, _, body, _| panic!("{body}"));
    world.save("cli/anthropic", CLAUDE_KEY);
    world.choose("api_key", |settings| {
        settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", Some("high")));
    });
    world.accesses();
    let refused = |arguments: &[&str], environment: &[(&str, &str)], why: &str| {
        let done = run(&world, &[&["--native-persist"], arguments].concat(), environment);
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}: {}", done.stderr);
        assert!(done.stderr.contains(why) && done.stderr.contains("othing was sent"), "{arguments:?}: {}", done.stderr);
        assert_eq!(world.connections(), 0, "{arguments:?}");
    };
    // The usual build. It does not even look for a key.
    refused(&[], &[], "nobody can say yet what one request with it costs at most");
    assert_eq!(world.accesses(), [""; 0]);
    let needs = "needs an OpenAI API key and GPT-6.3 Astra";
    refused(&["--model", "gpt-6.2-sol"], OPEN, needs);
    refused(&["--model", "gpt-6.3-astra-2027-01-01"], OPEN, needs);
    refused(&["--provider", "anthropic"], OPEN, needs);
    refused(&["--provider", "anthropic", "--model", "gpt-6.3-astra"], OPEN, needs);
    #[cfg(feature = "chatgpt")]
    refused(&["--auth", "chatgpt"], OPEN, needs);
    #[cfg(feature = "chatgpt")]
    {
        world.choose("chatgpt", |_| {});
        refused(&[], OPEN, needs);
        world.choose("api_key", |_| {});
    }
    // Without a limit in dollars nobody has said how much this may cost.
    let mut preset = settings::Preset::default();
    preset = preset.changed("$off").unwrap();
    settings::update(&world.home(), |settings| settings.persist = preset).unwrap();
    refused(&[], OPEN, "needs a limit in dollars");
}

fn options_that_contradict_it_open_nothing() {
    let world = world(on_time(), |_, _, body, _| panic!("{body}"));
    for (arguments, why) in [
        (&["--persist", "--native-persist"][..], "--native-persist and --persist"),
        (&["--native-persist", "--persist"], "--native-persist and --persist"),
        (&["--native-persist", "--effort", "high"], "no --effort"),
        #[cfg(feature = "demo")]
        (&["--native-persist", "--demo"], "The demo"),
        (&["--native-persist=24h"], "Unknown command or option"),
    ] {
        let done = run(&world, arguments, OPEN);
        assert_eq!(done.code(), 2, "{arguments:?}");
        assert!(done.stderr.contains(why), "{arguments:?}: {}", done.stderr);
        assert!(!world.was_needed() && world.connections() == 0, "{arguments:?}");
    }
}

fn a_run_out_of_time_says_whose_time_that_was() {
    let world = world(on_time(), |_, _, _, reply| expire(reply, &[], (900, 4_000)));
    let done = run(&world, &["--native-persist", "--report", "r.json"], OPEN);
    assert_eq!((done.code(), world.questions().len()), (1, 1), "{}", done.stderr);
    assert!(done.stderr.contains("OpenAI's time for this question is over"), "{}", done.stderr);
    let report: Value = serde_json::from_slice(&fs::read(world.scratch.path().join("r.json")).unwrap()).unwrap();
    assert_eq!((&report["reason"], &report["code"]), (&json!("incomplete"), &json!("reasoning_deadline_exceeded")));
    // What it has used is known, although there is no answer.
    assert_eq!((&report["each"][0]["tokens"]["output"], &report["dollars"].is_string()), (&json!(4_000), &true));
}

/// OpenAI could go on for a day. Closing the connection is all that Lemma can do, and nobody calls that an end over there.
fn a_limit_of_lemma_ends_a_response_that_goes_on() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = world(on_time(), move |_, _, _, reply| {
        reply.stream();
        waiting.hold();
    });
    let done = run(&world, &["--native-persist", "--time", "1s", "--report", "r.json"], OPEN);
    gate.open();
    assert_eq!((done.code(), world.questions().len()), (1, 1), "{}", done.stderr);
    assert!(done.stderr.contains("Time limit reached.") && done.stderr.contains("OpenAI does not confirm"));
    let report: Value = serde_json::from_slice(&fs::read(world.scratch.path().join("r.json")).unwrap()).unwrap();
    assert_eq!((&report["reason"], &report["code"]), (&json!("limit"), &json!("time")));
    assert_eq!((&report["each"][0]["dollars"], &report["dollars"].is_string()), (&Value::Null, &true), "{report}");
}

fn what_nobody_confirms_is_said_even_if_nobody_reads_the_rest() {
    let world = world(on_time(), |_, _, _, reply| {
        reply.stream();
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "It holds for"}));
        reply.hang_up();
    });
    let (code, shown) = run_unread(&world);
    assert_eq!((code, world.questions().len()), (1, 1), "{shown}");
    assert!(shown.contains("OpenAI does not confirm"), "{shown}");
}

fn what_it_has_cost_too_much_is_said_even_if_nobody_reads_the_rest() {
    let world = world(on_time(), |_, verdict, _, reply| {
        let items = [opening(verdict, wall()()), vec![words("final_answer", ANSWER)]].concat();
        complete(reply, &items, (900_000, 200));
    });
    let (code, shown) = run_unread(&world);
    assert_eq!((code, world.questions().len()), (1, 1), "{shown}");
    assert!(shown.contains("The last request has cost more than Lemma had reserved for it."), "{shown}");
}

fn a_host_never_works_like_that() {
    let world = world(on_time(), |_, verdict, body, reply| {
        assert!(!is_native(body), "{body}");
        settle(verdict, body, reply);
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut command = world.lemma(&["serve", "--stdio", "--profile", "exposition"]);
    let mut host = Host::start(command.envs(OPEN.iter().copied()));
    let hello = host.hello();
    assert!(!hello.to_string().contains("native"), "{hello}");
    host.send(r#"{"v":1,"op":"start","id":"s1","prompt":"hello","native":true}"#);
    let refused = host.event();
    assert_eq!(refused["event"], "error", "{refused}");
    host.send(r#"{"v":1,"op":"start","id":"s2","prompt":"hello","persist":true}"#);
    let events = host.until("finished");
    assert!(!json!(events).to_string().contains("native"));
    let sent = world.questions();
    assert!(!sent.is_empty() && sent.iter().all(|request| !FIELDS.iter().any(|field| request.body.contains(field))));
}

#[cfg(windows)]
pub mod windows {
    use rusqlite::Connection;
    use support::timed::DAY;

    use super::super::dialogs::{Desk, holds};
    use super::*;

    pub const TESTS: &[(&str, fn())] = tests![
        it_is_for_one_question_and_the_effort_comes_back,
        nothing_else_takes_its_place,
        its_time_only_begins_again_if_somebody_says_so,
        its_limits_hold_and_can_be_raised,
        a_lost_request_is_neither_repeated_nor_called_cancelled,
        a_stop_ends_it_for_good,
        a_process_that_dies_leaves_what_it_may_have_cost,
        nobody_else_pays_for_it,
        what_was_held_can_get_it,
        persist_stays_out_of_it,
        whoever_cannot_go_on_with_it_leaves_it_as_it_is,
        a_policy_ends_it,
        it_never_ends_without_a_word,
        a_request_that_was_dearer_than_expected_is_no_secret,
    ];

    fn desk(world: &World) -> Desk {
        let mut desk = Desk::with(world, &[], OPEN);
        desk.ready();
        desk
    }

    fn database(world: &World) -> Connection {
        Connection::open(world.home().join("cli/conversations.db")).unwrap()
    }

    fn number(world: &World, query: &str) -> Option<i64> {
        database(world).query_row(query, [], |row| row.get(0)).unwrap()
    }

    fn reopen(world: &World, environment: &[(&str, &str)]) -> (Desk, String) {
        let sql = "SELECT id FROM conversation ORDER BY key DESC LIMIT 1";
        let id: String = database(world).query_row(sql, [], |row| row.get(0)).unwrap();
        let mut desk = Desk::with(world, &["resume", &id], environment);
        let shown = desk.ready();
        (desk, shown)
    }

    fn body(world: &World, at: usize) -> Value {
        world.questions()[at].json()
    }

    fn it_is_for_one_question_and_the_effort_comes_back() {
        let world = world(on_time(), |_, verdict, body, reply| settle(verdict, body, reply));
        let mut desk = desk(&world);
        let on = desk.enter("/persist native");
        holds(&on, &["Native Persist on for your next question", "15 minutes, 24 requests or $2.00"]);
        holds(&on, &["OpenAI manages the effort", "experiment", "/persist off to cancel"]);
        // The lines above the prompt say what is about to happen and who pays for that.
        holds(&on, &["GPT-6.3 Astra · Native Persist · effort: OpenAI", "$2.00", "OpenAI API key"]);
        assert!(!on.contains("High"), "{on}");
        holds(&desk.enter("/status"), &["Native Persist on for your next question", "OpenAI API key"]);
        let answered = desk.enter("Is n³ - n a multiple of 6?");
        holds(&answered, &[REMARK, ANSWER, "GPT-6.3 Astra · High · Persist off"]);
        let ordinary = desk.enter("And n⁵ - n?");
        holds(&ordinary, &["works with a record of this conversation", ANSWER]);
        assert!(is_native(&body(&world, 0)) && !is_native(&body(&world, 1)));
        assert_eq!(body(&world, 1)["reasoning"], json!({"effort": "high"}));
        // It can be taken back, and either kind takes the place of the other.
        desk.enter("/persist native");
        holds(&desk.enter("/persist off"), &["Persist off.", "GPT-6.3 Astra · High · Persist off"]);
        desk.enter("/persist native");
        holds(&desk.enter("/persist"), &["Persist on for your next question", "GPT-6.3 Astra · High · Persist on"]);
        holds(&desk.enter("/persist native"), &["GPT-6.3 Astra · Native Persist"]);
        desk.leave();
        let saved = settings::load(&world.home()).api_key.unwrap();
        assert_eq!(saved.effort.as_deref(), Some("high"));
        assert_eq!(world.questions().len(), 2);
    }

    fn nothing_else_takes_its_place() {
        let world = world(on_time(), |_, _, body, _| panic!("{body}"));
        // The usual build.
        let mut closed = Desk::at(&world);
        closed.ready();
        let refused = closed.enter("/persist native");
        holds(&refused, &["nobody can say yet what one request with it costs at most", "Persist off"]);
        closed.leave();
        let mut desk = desk(&world);
        desk.enter("/limits $off");
        holds(&desk.enter("/persist native"), &["needs a limit in dollars", "Persist off"]);
        desk.enter("/limits default");
        holds(&desk.enter("/persist native"), &["Native Persist on"]);
        // Whoever lowers the limits afterwards gets no question without one either.
        desk.enter("/limits $off");
        desk.enter("/persist");
        holds(&desk.enter("/persist native"), &["needs a limit in dollars", "Persist is off as well."]);
        desk.enter("/limits default");
        desk.enter("/persist native");
        desk.enter("/limits $off");
        holds(&desk.enter("Is n³ - n a multiple of 6?"), &["needs a limit in dollars", "Not sent"]);
        desk.enter("/limits default");
        desk.leave();
        world.choose("api_key", |settings| settings.api_key = Some(choice("gpt-6.2-sol", "GPT-6.2 Sol", "high")));
        let mut desk = self::desk(&world);
        let refused = desk.enter("/persist native");
        holds(&refused, &["needs an OpenAI API key and GPT-6.3 Astra", "Persist off"]);
        desk.leave();
        #[cfg(feature = "chatgpt")]
        {
            world.choose("chatgpt", |_| {});
            let mut desk = self::desk(&world);
            let refused = desk.enter("/persist native");
            holds(&refused, &["needs an OpenAI API key and GPT-6.3 Astra", "Persist off", "Using ChatGPT plan"]);
            desk.leave();
        }
        assert_eq!(world.connections(), 0);
    }

    fn its_time_only_begins_again_if_somebody_says_so() {
        let ahead = on_time();
        let world = world(ahead, move |number, verdict, body, reply| match number {
            2 => {
                assert!(matches!(verdict, Verdict::Until(_, Some("turn_start"))), "{verdict:?}");
                ahead.store(DAY + 60_000, Ordering::SeqCst);
                expire(reply, &[], (900, 4_000));
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.enter("Is n³ - n a multiple of 6?");
        desk.enter("/persist native");
        let ended = desk.enter("And n⁵ - n?");
        let how = "Type /resume to let OpenAI begin another 24 hours for it. Lemma's own limits stay as they are.";
        holds(&ended, &["OpenAI's time for this question is over", how]);
        desk.leave();
        // Another window shows the same and asks nobody.
        let connections = world.connections();
        let (mut desk, shown) = reopen(&world, OPEN);
        holds(&shown, &["OpenAI's time for this question is over", how]);
        holds(&desk.enter("/usage"), &["1 request", "4,000 out"]);
        desk.enter("/attempt");
        desk.enter("/status");
        assert_eq!((world.connections(), world.questions().len()), (connections, 2));
        let before = number(&world, "SELECT deadline FROM run ORDER BY key DESC LIMIT 1");
        holds(&desk.enter("/resume"), &[ANSWER]);
        assert_eq!(number(&world, "SELECT deadline FROM run ORDER BY key DESC LIMIT 1"), before);
        desk.leave();
        let input = body(&world, 2)["input"].as_array().unwrap().clone();
        assert_eq!(input.last().unwrap()["type"], "configuration_update");
        assert_eq!(world.questions().len(), 3);
    }

    fn its_limits_hold_and_can_be_raised() {
        let ahead = on_time();
        let world = world(ahead, |number, verdict, body, reply| match number {
            1 => {
                reply.stream();
                reply.event(&json!({"type": "response.failed", "response": {"status": "failed",
                    "error": {"code": "server_error", "message": "SECRET"}}}));
                reply.end();
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/limits 5m 1 $1");
        desk.enter("/persist native");
        let failed = desk.enter("Is n³ - n a multiple of 6?");
        holds(&failed, &["Type /resume to go on with this question."]);
        let limits = "SELECT max_requests || ' ' || (cap / 1000000000000) || ' ' || persist FROM run";
        let limits: String = database(&world).query_row(limits, [], |row| row.get(0)).unwrap();
        assert_eq!(limits, "1 1 0");
        holds(&desk.enter("/resume"), &["Request limit reached", "Type, for example, /resume 10"]);
        assert_eq!(world.questions().len(), 1);
        let cutoff = || number(&world, "SELECT json_extract(work, '$.cutoff') FROM run");
        let before = cutoff();
        assert!(before.is_some_and(|cutoff| (cutoff - wall()() - DAY).abs() < 60_000), "{before:?}");
        // Nobody has said what the failed one has used, so it may have cost all that there was.
        holds(&desk.enter("/resume 1"), &["Cost limit reached", "Type, for example, /resume $1"]);
        assert_eq!(world.questions().len(), 1);
        holds(&desk.enter("/resume $1"), &[ANSWER]);
        // More requests or dollars are not more time. OpenAI rounds to seconds, and that only makes it shorter.
        let moved = before.unwrap() - cutoff().unwrap();
        assert!((0..1_000).contains(&moved), "{moved}");
        assert!(is_native(&body(&world, 1)));
        desk.leave();
    }

    fn a_lost_request_is_neither_repeated_nor_called_cancelled() {
        let world = world(on_time(), |number, verdict, body, reply| match number {
            1 => {
                reply.stream();
                reply.hang_up();
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        let lost = desk.enter("Is n³ - n a multiple of 6?");
        let usage = desk.enter("/usage");
        holds(&usage, &["For what nobody knows, Lemma has set $"]);
        holds(&lost, &["OpenAI does not confirm that it has stopped"]);
        for text in [&lost, &usage] {
            assert!(!text.to_lowercase().contains("cancel"), "{text}");
        }
        assert_eq!(world.questions().len(), 1, "nobody has asked for another one");
        let reserved = number(&world, "SELECT reserved FROM dispatch");
        assert!(reserved.is_some_and(|reserved| reserved > 0));
        desk.enter("/resume");
        assert_eq!(number(&world, "SELECT reserved FROM dispatch WHERE number = 1 AND state = 'unknown'"), reserved);
        desk.leave();
    }

    fn a_stop_ends_it_for_good() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = world(on_time(), move |_, _, _, reply| {
            reply.stream();
            waiting.hold();
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.terminal.press("Is n³ - n a multiple of 6?\r");
        gate.reached(1);
        let stopped = desk.interrupt();
        holds(&stopped, &["Stopped", "OpenAI does not confirm"]);
        assert!(!stopped.contains("ancelled"), "{stopped}");
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        holds(&desk.enter("/usage"), &["For what nobody knows, Lemma has set $"]);
        gate.open();
        desk.leave();
        assert_eq!(world.questions().len(), 1);
    }

    fn a_process_that_dies_leaves_what_it_may_have_cost() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = world(on_time(), move |number, verdict, body, reply| match number {
            2 => {
                reply.stream();
                waiting.hold();
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.enter("Is n³ - n a multiple of 6?");
        desk.enter("/persist native");
        desk.terminal.press("And n⁵ - n?\r");
        gate.reached(1);
        desk.terminal.close();
        gate.open();
        let (mut desk, shown) = reopen(&world, OPEN);
        holds(&shown, &[ANSWER, "That question is over"]);
        holds(&desk.enter("/usage"), &["For what nobody knows, Lemma has set $"]);
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        assert_eq!(world.questions().len(), 2);
        // The next one builds on what there is. The time of the lost one does not count for it.
        desk.enter("/persist native");
        holds(&desk.enter("And n⁷ - n?"), &[ANSWER]);
        assert!(body(&world, 2)["input"].to_string().contains("sealed-t=="));
        desk.leave();
    }

    fn nobody_else_pays_for_it() {
        let world = world(on_time(), |_, _, _, reply| expire(reply, &[], (900, 4_000)));
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.enter("Is n³ - n a multiple of 6?");
        world.save("cli/openai", NEW_KEY);
        holds(&desk.enter("/resume"), &["has changed in the meantime"]);
        desk.leave();
        let connections = world.connections();
        let sql = "SELECT id FROM conversation";
        let id: String = database(&world).query_row(sql, [], |row| row.get(0)).unwrap();
        let refused = finish(&mut world.lemma(&["resume", &id]), b"");
        assert_eq!((refused.code(), world.connections()), (1, connections), "{}", refused.stderr);
        assert_eq!(world.questions().len(), 1);
    }

    fn what_was_held_can_get_it() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = world(on_time(), move |number, verdict, body, reply| match number {
            1 => {
                waiting.hold();
                reply.json(500, &json!({"error": {"code": "server_error", "message": "SECRET"}}));
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.terminal.press("Is n³ - n a multiple of 6?\r");
        gate.reached(1);
        desk.terminal.press("And n⁵ - n?\r");
        desk.terminal.until("what was typed", |text| text.contains("Queued until this answer is finished"));
        gate.open();
        holds(&desk.ready(), &["Not sent: And n⁵ - n?"]);
        holds(&desk.enter("/stop"), &["Ended."]);
        desk.enter("/limits 5m 3 $1");
        desk.enter("/persist native");
        holds(&desk.enter("/resume"), &[ANSWER]);
        assert!(is_native(&body(&world, 1)));
        let limits = "SELECT max_requests || ' ' || (cap / 1000000000000) || ' ' || (deadline IS NOT NULL) FROM run \
            ORDER BY key DESC LIMIT 1";
        let limits: String = database(&world).query_row(limits, [], |row| row.get(0)).unwrap();
        assert_eq!(limits, "3 1 1");
        desk.leave();
    }

    fn persist_stays_out_of_it() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = world(on_time(), move |number, verdict, body, reply| match number {
            1 => {
                waiting.hold();
                expire(reply, &[], (900, 4_000));
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.terminal.press("Is n³ - n a multiple of 6?\r");
        gate.reached(1);
        let kept = "OpenAI keeps the model at this question already";
        for (times, command) in [(1, "/persist"), (2, "/persist off"), (3, "/persist native")] {
            desk.terminal.press(&format!("{command}\r"));
            desk.terminal.until(command, |text| text.matches(kept).count() == times);
        }
        desk.terminal.press("/status\r");
        desk.terminal.until("the status", |text| text.contains("Working, attempt 1"));
        gate.open();
        holds(&desk.ready(), &["Native Persist on."]);
        // For a question like that Persist can only be meant for the next one.
        holds(&desk.enter("/persist"), &["Persist on for your next question"]);
        holds(&desk.enter("/resume"), &[ANSWER]);
        assert_eq!(number(&world, "SELECT persist FROM run"), Some(0));
        assert!(is_native(&body(&world, 1)) && world.questions().len() == 2);
        desk.leave();
    }

    /// A build that cannot do it, or no longer wants to, does not make something else of it.
    fn whoever_cannot_go_on_with_it_leaves_it_as_it_is() {
        let world = world(on_time(), |number, verdict, body, reply| match number {
            1 => expire(reply, &[], (900, 4_000)),
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.enter("Is n³ - n a multiple of 6?");
        desk.leave();
        let connections = world.connections();
        let (mut desk, _) = reopen(&world, &[]);
        holds(&desk.enter("/resume"), &["nobody can say yet what one request with it costs at most"]);
        holds(&desk.enter("/status"), &["Paused: Is n³ - n a multiple of 6?"]);
        desk.leave();
        assert_eq!((world.connections(), world.questions().len()), (connections, 1));
        let (mut desk, _) = reopen(&world, OPEN);
        holds(&desk.enter("/resume"), &[ANSWER]);
        desk.leave();
        assert!(is_native(&body(&world, 1)));
    }

    fn it_never_ends_without_a_word() {
        let world = world(on_time(), |number, verdict, body, reply| match number {
            1 => reply.json(500, &json!({"error": {"code": "server_error", "message": "SECRET"}})),
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("Is n³ - n a multiple of 6?");
        desk.enter("/persist native");
        // This is about another question, which goes on as it was.
        let resumed = desk.enter("/resume");
        holds(&resumed, &["Native Persist is off again.", ANSWER]);
        assert!(!is_native(&body(&world, 1)));
        desk.enter("/persist native");
        desk.enter("/effort");
        holds(&desk.enter("3"), &["OpenAI manages the effort of your next question. This choice counts after that."]);
        // Neither another payer nor none can work like that.
        let other = if cfg!(feature = "chatgpt") {
            desk.enter("/account");
            desk.enter("1")
        } else {
            desk.enter("/logout")
        };
        holds(&other, &["Native Persist is off again."]);
        desk.leave();
        assert_eq!(world.questions().len(), 2);
    }

    /// Nobody can say what one request costs at most, so everybody has to hear if it was more than that.
    fn a_request_that_was_dearer_than_expected_is_no_secret() {
        let world = world(on_time(), |_, verdict, _, reply| {
            let items = [opening(verdict, wall()()), vec![words("final_answer", ANSWER)]].concat();
            complete(reply, &items, (900_000, 200));
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        let asked = desk.enter("Is n³ - n a multiple of 6?");
        holds(&asked, &[ANSWER, "The last request has cost more than Lemma had reserved for it.", "has cost $"]);
        holds(&desk.enter("/usage"), &["more than its limit"]);
        desk.leave();
    }

    fn a_policy_ends_it() {
        let world = world(on_time(), |number, verdict, body, reply| match number {
            2 => {
                reply.stream();
                reply
                    .event(&json!({"type": "error", "error": {"type": "invalid_request_error", "code": "bio_policy"}}));
                reply.end();
            }
            _ => settle(verdict, body, reply),
        });
        let mut desk = desk(&world);
        desk.enter("/persist native");
        desk.enter("Is n³ - n a multiple of 6?");
        desk.enter("/persist native");
        let declined = desk.enter("And n⁵ - n?");
        assert!(!declined.contains("/resume"), "{declined}");
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        desk.leave();
        let (desk, shown) = reopen(&world, OPEN);
        holds(&shown, &[ANSWER]);
        desk.leave();
        assert_eq!(world.questions().len(), 2);
    }
}
