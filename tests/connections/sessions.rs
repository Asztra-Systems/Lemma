//! Two processes of one profile at once, as a host has them that lets two questions go on beside each other. Both answers
//! come at the same time, both can see all conversations, and whatever happens to one leaves the other one alone.

use super::desktop::{MORE, PLAIN, again, desk, ends, nothing};
use super::workspace::Desk;
use super::*;
use crate::support::dialect::{Dialect, Turn};
use crate::support::server::{Gate, Received, Reply};

pub const TESTS: &[(&str, fn())] =
    tests![two_sessions_with_a_key_go_on_beside_each_other, whoever_leaves_takes_nobody_along];

#[cfg(feature = "chatgpt")]
pub const PLANS: &[(&str, fn())] =
    tests![two_sessions_with_a_plan_go_on_beside_each_other, a_key_and_a_plan_go_on_beside_each_other];

/// These take real programs, see `compute.rs`.
pub const REAL: &[(&str, fn())] = tests![a_program_waits_for_that_of_the_other_session];

const NAMES: [&str; 2] = ["Ada", "Grace"];

/// The model says the first half of an answer and then waits for the test. Each of the two has a gate of its own.
fn slowly() -> (World, [Arc<Gate>; 2]) {
    let gates = [Gate::new(), Gate::new()];
    let held = gates.clone();
    let world = World::new(move |request: &Received, reply: &mut Reply| {
        if let Some(flaw) = Dialect::Responses.flaw(request) {
            return reply.json(400, &json!({"error": {"type": "invalid_request_error", "message": flaw}}));
        }
        let body = request.json();
        let words =
            body["input"].as_array().unwrap().iter().rev().find(|item| item["role"] == "user").unwrap().to_string();
        let at = NAMES.iter().position(|name| words.contains(name)).unwrap();
        let text: &[&str] = [&["Ada begins", " and Ada ends."], &["Grace begins", " and Grace ends."]][at];
        let events = Dialect::Responses.events(&Turn { text, calls: &[], tokens: (100, 10) });
        let half = events.iter().position(|event| event.to_string().contains("begins")).unwrap() + 1;
        reply.stream();
        events[..half].iter().for_each(|event| reply.event(event));
        if words.contains("slowly") {
            held[at].hold();
        }
        events[half..].iter().for_each(|event| reply.event(event));
        reply.end();
    });
    world.save("host-studio/openai", HOST_KEY);
    (world, gates)
}

fn text_of(desk: &Desk, run: &Value) -> String {
    let parts = desk.log.iter().filter(|event| event["event"] == "text" && event["run"] == *run);
    parts.filter_map(|event| event["delta"].as_str()).collect()
}

fn listed(desk: &mut Desk) -> Vec<String> {
    let list = desk.call(json!({"op": "list"}));
    let all = list["conversations"].as_array().unwrap().iter();
    all.map(|one| one["id"].as_str().unwrap().to_owned()).collect()
}

fn start(desk: &mut Desk, prompt: String, auth: &str) -> Value {
    let accepted = desk.call(json!({"op": "start", "prompt": prompt, "auth": auth}));
    assert_eq!((&accepted["event"], &accepted["auth"]), (&json!("accepted"), &json!(auth)), "{accepted}");
    accepted
}

/// Both begin, and both have said something before one of them has come to an end.
fn both_speak(desks: &mut [Desk; 2], gates: &[Arc<Gate>; 2], auth: [&str; 2]) -> [Value; 2] {
    let begun: Vec<_> =
        (0..2).map(|at| start(&mut desks[at], format!("{} speaks slowly.", NAMES[at]), auth[at])).collect();
    for at in 0..2 {
        gates[at].reached(1);
        while text_of(&desks[at], &begun[at]["run"]).is_empty() {
            desks[at].next();
        }
        assert_eq!(text_of(&desks[at], &begun[at]["run"]), format!("{} begins", NAMES[at]));
    }
    begun.try_into().unwrap()
}

fn go_on_beside_each_other(world: &World, mut desks: [Desk; 2], gates: &[Arc<Gate>; 2], auth: [&str; 2]) {
    let begun = both_speak(&mut desks, gates, auth);
    assert_ne!(begun[0]["conversation"], begun[1]["conversation"]);
    for desk in &mut desks {
        let all = listed(desk);
        assert!(begun.iter().all(|one| all.iter().any(|known| one["conversation"] == **known)), "{all:?}");
    }
    // Each conversation belongs to whoever is at it, and the other one may look at it and do nothing else.
    for (at, other) in [(0, 1), (1, 0)] {
        let (conversation, run) = (&begun[other]["conversation"], &begun[other]["run"]);
        let desk = &mut desks[at];
        let more = json!({"op": "start", "conversation": conversation, "prompt": "Grace, and now?", "auth": auth[at]});
        let code = desk.refusal(more);
        assert!(["conversation_busy", "busy"].contains(&&*code), "{code}");
        let code = desk.refusal(json!({"op": "delete", "conversation": conversation, "insist": true}));
        assert!(["conversation_busy", "busy"].contains(&&*code), "{code}");
        for command in [json!({"op": "stop", "run": run}), json!({"op": "resume", "run": run})] {
            assert_eq!(desk.refusal(command), "conversation_busy");
        }
        assert_eq!(desk.call(json!({"op": "history", "conversation": conversation}))["event"], "history");
    }
    // One is stopped, and the other one does not even stumble.
    desks[0].send(json!({"op": "stop", "run": begun[0]["run"]}));
    let over = ends(&mut desks[0], begun[0]["run"].as_str().unwrap());
    assert_eq!(over["reason"], "stopped", "{over}");
    // It has nothing else to do by now, and the conversation is still none of its business.
    let more = json!({"op": "start", "conversation": begun[1]["conversation"], "prompt": "Ada?", "auth": auth[0]});
    assert_eq!(desks[0].refusal(more), "conversation_busy");
    gates[0].open();
    gates[1].open();
    let over = ends(&mut desks[1], begun[1]["run"].as_str().unwrap());
    assert_eq!(over["reason"], "answered", "{over}");
    assert_eq!(text_of(&desks[1], &begun[1]["run"]), "Grace begins and Grace ends.");
    // What one of them deletes is gone for both, and nothing else is. Nobody knows what the request that was cut off has cost.
    let deleted = desks[0].call(json!({"op": "delete", "conversation": begun[0]["conversation"], "insist": true}));
    assert_eq!(deleted["event"], "deleted", "{deleted}");
    for desk in &mut desks {
        assert_eq!(json!(listed(desk)), json!([begun[1]["conversation"]]));
    }
    // Once nobody is at it any more, the other one can go on with it.
    let more =
        json!({"op": "start", "conversation": begun[1]["conversation"], "prompt": "Ada, and now?", "auth": auth[1]});
    let accepted = desks[0].call(more);
    assert_eq!(accepted["conversation"], begun[1]["conversation"], "{accepted}");
    assert_eq!(ends(&mut desks[0], accepted["run"].as_str().unwrap())["reason"], "answered");
    desks.into_iter().for_each(|desk| drop(desk.close()));
    assert_eq!(world.questions().len(), 3);
}

fn two_sessions_with_a_key_go_on_beside_each_other() {
    let (world, gates) = slowly();
    let desks = [desk(&world, nothing(), &PLAIN), again(&world, nothing(), &PLAIN, &[])];
    go_on_beside_each_other(&world, desks, &gates, ["api_key"; 2]);
}

/// Shutting down and losing the pipe are the two ways to leave.
fn whoever_leaves_takes_nobody_along() {
    for is_lost in [false, true] {
        let (world, gates) = slowly();
        let mut desks = [desk(&world, nothing(), &PLAIN), again(&world, nothing(), &PLAIN, &[])];
        let begun = both_speak(&mut desks, &gates, ["api_key"; 2]);
        let [mut one, mut other] = desks;
        if is_lost {
            drop(one.host.stdin.take());
        } else {
            one.send(json!({"op": "shutdown"}));
        }
        gates[0].open();
        one.leave();
        gates[1].open();
        assert_eq!(ends(&mut other, begun[1]["run"].as_str().unwrap())["reason"], "answered");
        assert_eq!(text_of(&other, &begun[1]["run"]), "Grace begins and Grace ends.");
        // Nobody is at the first one any more, and what has become of it can be seen.
        let status = other.call(json!({"op": "status", "run": begun[0]["run"]}));
        assert_ne!(status["state"], "active", "{status}");
        assert_eq!(listed(&mut other).len(), 2);
        let next = start(&mut other, "Ada speaks.".into(), "api_key");
        assert_eq!(ends(&mut other, next["run"].as_str().unwrap())["reason"], "answered");
        other.close();
    }
}

#[cfg(feature = "chatgpt")]
fn with_a_plan(world: &World, person: &Person) -> [Desk; 2] {
    let plan = &["--allow-chatgpt", "Synthetic Studio"];
    let mut desks = [again(world, nothing(), &PLAIN, plan), again(world, nothing(), &PLAIN, plan)];
    desks[0].send(json!({"op": "sign_in"}));
    super::desktop::browse(world, person);
    assert!(desks[0].until("done")["code"].is_null());
    desks
}

/// The sign-in has to be renewed first. Both need that at the same time, and it can be done only once.
#[cfg(feature = "chatgpt")]
fn two_sessions_with_a_plan_go_on_beside_each_other() {
    let (world, gates) = slowly();
    let desks = with_a_plan(&world, &Person { expires_in: 60, ..Person::new("grace") });
    go_on_beside_each_other(&world, desks, &gates, ["chatgpt"; 2]);
    let renewals = world.issuer.forms(TOKEN).iter().filter(|form| form["grant_type"] == "refresh_token").count();
    assert_eq!(renewals, 1);
}

#[cfg(feature = "chatgpt")]
fn a_key_and_a_plan_go_on_beside_each_other() {
    let (world, gates) = slowly();
    let mut desks = with_a_plan(&world, &Person::new("grace"));
    let begun = both_speak(&mut desks, &gates, ["api_key", "chatgpt"]);
    for at in [1, 0] {
        gates[at].open();
        assert_eq!(ends(&mut desks[at], begun[at]["run"].as_str().unwrap())["reason"], "answered");
    }
    let paid: Vec<_> =
        world.questions().iter().map(|one| one.header("authorization").starts_with("Bearer access-")).collect();
    assert_eq!(paid.iter().filter(|is_plan| **is_plan).count(), 1);
    desks.into_iter().for_each(|desk| drop(desk.close()));
}

fn a_program_waits_for_that_of_the_other_session() {
    use super::compute::{is_quiet, is_running, with_pack};
    use super::helpers::{self, Say, say};
    let program =
        |code: &str| ("run_python", json!({"code": code, "packages": [], "inputs": [], "outputs": [], "seconds": 60}));
    let world = with_pack(helpers::world("off", move |read| {
        let is_long = read.words.iter().any(|words| words.contains("long"));
        match (read.results.last(), is_long) {
            (None, true) => Say(String::new(), vec![program("import time\nprint('on', flush=True)\ntime.sleep(50)")]),
            (None, false) => Say(String::new(), vec![program("print(6 * 7)")]),
            (Some(result), _) => {
                assert_eq!(result["stdout"], "42\n");
                say("42.")
            }
        }
    }));
    let more: Vec<_> = MORE.into_iter().chain(["acquisition"]).collect();
    let mut one = desk(&world, nothing(), &more);
    let mut other = again(&world, nothing(), &more, &[]);
    let long = one.start(json!({"prompt": "Work long.", "computation": {"permission": "auto"}}));
    artifacts::wait("the program", is_running);
    let short = other.start(json!({"prompt": "Work.", "computation": {"permission": "auto"}}));
    let waits = other.until("progress");
    assert_eq!((&waits["run"], &waits["step"]), (&json!(short), &json!("waiting")), "{waits}");
    assert!(is_running());
    one.call(json!({"op": "stop", "run": long}));
    assert_eq!(ends(&mut one, &long)["reason"], "stopped");
    assert_eq!(ends(&mut other, &short)["reason"], "answered");
    one.close();
    other.close();
    is_quiet();
}
