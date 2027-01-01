//! What a solver could find out about whoever leads. Two worlds are the same for the solver: one where nobody has said, noted,
//! looked up or computed anything before, and one that is full of it. Its requests have to be the same as well, to the byte.

use std::collections::BTreeMap;

use super::compute::id_of;
use super::helpers::{LONG, SIZE, asks, count, delegate, is_ready, read, wait};
use super::panels::open as window_of;
use super::providers::{CLAUDE_KEY, claude};
use super::*;
use support::window::Window;

pub const TESTS: &[(&str, fn())] = tests![
    a_solver_cannot_tell_whether_anybody_was_there_before,
    a_solver_cannot_tell_that_others_have_helped_before,
    a_solver_of_research_knows_nothing_of_the_conversation_behind_it,
    a_solver_does_not_begin_if_the_question_needs_what_was_said_before,
];

const QUESTION: &str = "Is 103 prime, and why?";
const SOLVE: &str = "Work out the question below by yourself";

fn is_solver(body: &Value) -> bool {
    body.to_string().contains(SOLVE)
}

/// What a provider has thought before it says something. Only the same provider can read what is sealed.
fn thinking(dialect: Dialect, mut events: Vec<Value>, mark: &str) -> Vec<Value> {
    let place = if dialect == Dialect::Responses { "output_index" } else { "index" };
    for event in &mut events {
        if let Some(index) = event[place].as_u64() {
            event[place] = (index + 1).into();
        }
    }
    if dialect == Dialect::Responses {
        let summary = json!([{"type": "summary_text", "text": format!("SECRET-SUMMARY-{mark}")}]);
        let sealed = format!("SECRET-SEALED-{mark}");
        let thought = json!({"type": "reasoning", "id": format!("rs_SECRET-{mark}"), "summary": summary, "encrypted_content": sealed});
        events.insert(1, json!({"type": "response.output_item.done", "output_index": 0, "item": thought}));
        let last = events.last_mut().unwrap();
        last["response"]["id"] = format!("resp_SECRET-{mark}").into();
        last["response"]["output"].as_array_mut().unwrap().insert(0, thought);
        return events;
    }
    let delta = |delta: Value| json!({"type": "content_block_delta", "index": 0, "delta": delta});
    let block = [
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
        delta(json!({"type": "thinking_delta", "thinking": format!("SECRET-THOUGHT-{mark}")})),
        delta(json!({"type": "signature_delta", "signature": format!("SECRET-SIGNATURE-{mark}")})),
        json!({"type": "content_block_stop", "index": 0}),
    ];
    events.splice(2..2, block);
    events
}

type Said = (String, Vec<(&'static str, Value)>);

/// A world where whoever leads says this, by how many replies there were, and a solver does the same everywhere. It looks into
/// its history for the others, and then answers.
fn world(auth: &str, lead: impl Fn(usize, &str) -> (Said, u64) + Send + Sync + 'static) -> World {
    let led = std::sync::atomic::AtomicUsize::new(0);
    let world = World::new(move |request, reply| {
        let dialect = Dialect::ALL.into_iter().find(|dialect| dialect.path() == request.path).unwrap();
        // Whoever leads can search, and then OpenAI is asked for what was found.
        let flaw = dialect.flaw(request).filter(|flaw| flaw != "the field include");
        assert!(flaw.is_none(), "{flaw:?}");
        let body = &request.json();
        let last = dialect.results(body).pop().map(|(_, last)| last).unwrap_or_default();
        let results = dialect.results(body).len();
        let ((text, calls), tokens, mark) = if is_solver(body) {
            let look = |words: &str| ("recall", json!({"first": null, "last": null, "skip": null, "words": words}));
            let next = match results {
                0 => (
                    format!("OWN-STEP {}", LONG.repeat(20)),
                    vec![look("ECRET"), look("earlier"), ("read_notes", json!({}))],
                ),
                1..=3 => (String::new(), vec![("recall", json!({"first": 1, "last": 9, "skip": null, "words": null}))]),
                _ => ("SOLVED-ALONE".into(), Vec::new()),
            };
            (next, 100, format!("solver-{results}"))
        } else {
            let turn = led.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (next, tokens) = lead(turn, &last);
            (next, tokens, format!("lead-{turn}"))
        };
        let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
        let calls: Vec<_> = (0..)
            .zip(calls)
            .map(|(at, (tool, arguments))| {
                (leak(format!("{mark}-{at}")), tool, &*vec![leak(arguments.to_string())].leak())
            })
            .collect();
        let text = if text.is_empty() { Vec::new() } else { vec![leak(text)] };
        let turn = Turn { text: text.leak(), calls: calls.leak(), tokens: (tokens, 10) };
        dialect.send(reply, &thinking(dialect, dialect.events(&turn), &mark));
    });
    world.save("cli/anthropic", CLAUDE_KEY);
    world.choose(auth, |settings| {
        settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", Some("high")));
        settings.delegation = Some("auto".into());
        settings.api_key = Some(choice("gpt-without-prices", "Unpriced", "high"));
    });
    world
}

/// Everything that a solver has sent: the bodies, and the headers without the key and what is about the connection.
fn sent_alone(world: &World) -> Vec<(String, BTreeMap<String, String>)> {
    let all = Dialect::ALL.into_iter().flat_map(|dialect| world.server().requests(dialect.path()));
    all.filter(|request| is_solver(&request.json()))
        .map(|request| {
            let is_told = |name: &str| !["authorization", "host"].contains(&name);
            let headers = request.headers.iter().filter(|(name, _)| is_told(name));
            (request.body.clone(), headers.map(|(name, value)| (name.clone(), value.clone())).collect())
        })
        .collect()
}

fn solver() -> (&'static str, Value) {
    let (tool, mut arguments) = delegate("solver", "SECRET-HINT");
    arguments["stands_alone"] = true.into();
    (tool, arguments)
}

/// Asks for a solver right away, and ends once there is a report.
fn at_once(_: usize, last: &str) -> (Said, u64) {
    let next = if last.contains("SOLVED-ALONE") {
        ("ENDED".to_owned(), Vec::new())
    } else if last.contains("solver-1") {
        (format!("OWN {LONG}"), vec![wait()])
    } else {
        (String::new(), vec![solver(), wait()])
    };
    (next, 100)
}

fn begin(world: &World) -> Window {
    let mut window = window_of(world, &[], SIZE);
    is_ready(&mut window);
    // Without a price nobody can keep to a limit in dollars.
    window.send("/limits $off");
    is_ready(&mut window);
    window
}

/// Whether whoever leads has gone on in a new window.
fn has_rolled(world: &World) -> bool {
    count(world, "SELECT count(*) FROM conversation WHERE window > 0") > 0
}

/// What a solver sends if nobody was ever there before.
fn alone(auth: &str) -> Vec<(String, BTreeMap<String, String>)> {
    let world = world(auth, at_once);
    let mut window = begin(&world);
    asks(&mut window, QUESTION, "ENDED");
    window.leave();
    sent_alone(&world)
}

fn are_the_same(auth: &str, world: &World) {
    let (expected, found) = (alone(auth), sent_alone(world));
    assert_eq!((expected.len(), found.len()), (3, 3), "{auth}");
    // It begins with one text, and the end of that is what the user has asked.
    let dialect = if auth == "api_key" { Dialect::Responses } else { Dialect::Messages };
    let words = read(dialect, &serde_json::from_str(&found[0].0).unwrap()).words;
    let is_brief = |text: &String| text.starts_with(SOLVE) && text.ends_with(&format!("The question:\n\n{QUESTION}"));
    assert!(words.len() == 1 && is_brief(&words[0]), "{auth}: {words:?}");
    // Nothing of it ever gets into a search, whatever somebody allows later.
    let sealed = "SELECT count(*) FROM helper JOIN run ON run.key = helper.run JOIN conversation ON conversation.key = run.conversation \
        WHERE role = 'solver' AND sealed";
    assert_eq!(count(world, sealed), 1, "{auth}");
    for (number, (expected, found)) in expected.iter().zip(&found).enumerate() {
        assert_eq!(expected.0, found.0, "{auth}: request {number}");
        // Headers can say who somebody is, so nobody prints them.
        assert!(expected.1 == found.1, "{auth}: the headers of request {number} are not the same");
        for word in ["SECRET-HINT", "SECRET-ASKED", "-lead-", "previous_response_id", "prompt_cache_key", "metadata"] {
            assert!(!found.0.contains(word), "{auth}: {word} in {}", found.0);
        }
    }
}

fn a_solver_cannot_tell_whether_anybody_was_there_before() {
    // As much as the model can read at once.
    for (auth, much) in [("api_key", 120_000), ("anthropic_api_key", 990_000)] {
        let world = world(auth, move |turn, last| {
            let note = |text: &str| ("note", json!({"text": text}));
            match turn {
                0 => (
                    (format!("SECRET-STEP {LONG}"), vec![note("SECRET-NOTE earlier"), ("SECRET-tool", json!({}))]),
                    100,
                ),
                // So much that whoever leads goes on in a new window, with a record of all of this.
                1 => ((format!("{} SECRET-ANSWER", LONG.repeat(20)), Vec::new()), much),
                2 => (
                    (
                        format!("SECRET-PLAN {}", LONG.repeat(20)),
                        vec![note("SECRET-SECOND-NOTE"), ("SECRET-tool", json!({}))],
                    ),
                    much,
                ),
                3 => ((format!("SECRET-IDEA {LONG}"), vec![solver(), wait()]), 100),
                _ => at_once(turn, last),
            }
        });
        let mut window = begin(&world);
        asks(&mut window, "SECRET-ASKED earlier", "SECRET-ANSWER");
        is_ready(&mut window);
        asks(&mut window, QUESTION, "ENDED");
        window.leave();
        assert!(has_rolled(&world), "{auth}");
        are_the_same(auth, &world);
    }
}

fn a_solver_cannot_tell_that_others_have_helped_before() {
    for auth in ["api_key", "anthropic_api_key"] {
        let world = world(auth, |turn, last| match turn {
            0 => ((String::new(), vec![delegate("explorer", "SECRET-TASK"), wait()]), 100),
            // The script knows nobody else, so this is what the explorer says.
            1 => ((format!("SECRET-REPORT {LONG}"), Vec::new()), 100),
            2 => ((format!("SECRET-OWN {LONG}"), vec![delegate("reviewer", ""), wait()]), 100),
            3 => (("Verdict: objections\n\nObjection 1: SECRET-OBJECTION".into(), Vec::new()), 100),
            _ => at_once(turn, last),
        });
        let mut window = begin(&world);
        asks(&mut window, QUESTION, "ENDED");
        window.leave();
        are_the_same(auth, &world);
    }
}

fn a_solver_of_research_knows_nothing_of_the_conversation_behind_it() {
    for auth in ["api_key", "anthropic_api_key"] {
        let world = world(auth, |turn, last| match turn {
            0 => ((format!("SECRET-ANSWER {LONG}"), Vec::new()), 100),
            _ => at_once(turn, last),
        });
        let mut window = begin(&world);
        asks(&mut window, "SECRET-ASKED earlier", "SECRET-ANSWER");
        is_ready(&mut window);
        window.send(&format!("/research {QUESTION}"));
        window.shows("This is a conversation of its own.");
        window.until("the end", |window| window.terminal.text().contains("ENDED"));
        is_ready(&mut window);
        window.send("/back");
        window.shows("Back in the conversation from before.");
        let first = id_of(&world);
        window.leave();
        assert!(!first.is_empty());
        are_the_same(auth, &world);
    }
}

fn a_solver_does_not_begin_if_the_question_needs_what_was_said_before() {
    let world = world("api_key", |turn, last| match turn {
        0 => (("FIRST-END".into(), Vec::new()), 100),
        1 => ((String::new(), vec![delegate("solver", ""), wait()]), 100),
        2 => {
            assert!(last.contains("idle"), "{last}");
            (("ENDED".into(), Vec::new()), 100)
        }
        _ => panic!("{last}"),
    });
    let mut window = begin(&world);
    asks(&mut window, "Is 101 prime?", "FIRST-END");
    is_ready(&mut window);
    asks(&mut window, "And the next one?", "ENDED");
    window.leave();
    assert_eq!(sent_alone(&world).len(), 0);
    let bodies = world.server().requests(Dialect::Responses.path());
    assert!(bodies.last().unwrap().body.contains("A solver sees only the user's last message"));
}
