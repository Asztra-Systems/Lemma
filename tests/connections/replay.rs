//! What a plan gets to read again. The service keeps nothing, so every request repeats what came before it, and each
//! item of the model has to be exactly what it was. The sealed thoughts in here are made up. The sizes and the order are
//! those of two real runs that ended with an error in the request that followed.

use super::safeguard::{PLAN, Plan, Ran, report};
use super::thoughts::{added, call, completed, message, thought};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    everything_comes_back_as_it_was,
    whatever_an_answer_looks_like_it_comes_back_whole,
    a_short_note_comes_back_as_it_was,
    an_error_after_a_long_answer_repeats_nothing,
];

/// Where the items of a response are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// One event for each, and all of them again at the end.
    Both,
    /// The same, but the later ones are finished first.
    Backwards,
    /// The end repeats them without what is sealed. OpenAI says that the event for each of them counts.
    Poorer,
    /// Before each of them there is one that is not finished, with something else that is sealed. Then as before.
    Preliminary,
    /// Only one event for each.
    Events,
    /// Only at the end.
    End,
}

/// Sends it in pieces that end anywhere, also within a letter.
fn answer(reply: &mut Reply, items: &[String], place: Place) {
    let mut stream = format!("data: {}\n\n", json!({"type": "response.created", "response": {"id": "resp_1"}}));
    let mut order: Vec<_> = (0..items.len()).collect();
    if place == Place::Backwards {
        order.reverse();
    }
    for index in order.into_iter().filter(|_| place != Place::End) {
        let item = &items[index];
        if place == Place::Preliminary {
            let early = item.replace("gAAAA", "gBBBB").replace("\"completed\"", "\"in_progress\"");
            stream +=
                &format!(r#"data: {{"type":"response.output_item.added","output_index":{index},"item":{early}}}"#);
            stream += "\n\n";
        }
        stream += &format!(r#"data: {{"type":"response.output_item.done","output_index":{index},"item":{item}}}"#);
        stream += "\n\n";
    }
    let output = match place {
        Place::Events => String::new(),
        Place::Poorer | Place::Preliminary => {
            let poorer = |item: &String| {
                let mut item: Value = serde_json::from_str(item).unwrap();
                item.as_object_mut().unwrap().remove("encrypted_content");
                item.to_string()
            };
            items.iter().map(poorer).collect::<Vec<_>>().join(",")
        }
        _ => items.join(","),
    };
    stream += &completed(&output, "");
    reply.stream();
    stream.as_bytes().chunks(7_001).for_each(|piece| reply.chunk(piece));
    reply.end();
}

/// The items of the model, and what Lemma has put after them.
fn split<'a, 'b>(added: &'b [&'a str], output: &[String]) -> &'b [&'a str] {
    let (own, rest) = added.split_at(output.len());
    // Not with `assert_eq`, which would print nearly a million letters.
    assert!(own.iter().zip(output).all(|(own, item)| own == item), "an item of the model has changed");
    rest
}

fn is_result(item: &str, call: &str) -> bool {
    let item: Value = serde_json::from_str(item).unwrap();
    item["type"] == "function_call_output" && item["call_id"] == format!("call_{call}")
}

fn is_guidance(item: &str, begin: &str) -> bool {
    let item: Value = serde_json::from_str(item).unwrap();
    item["role"] == "developer" && item["content"].as_str().is_some_and(|text| text.starts_with(begin))
}

/// Three notes, as in the real run, and then this.
fn script(last: Vec<String>) -> [Vec<String>; 4] {
    let note = |number: usize, length| {
        let name = format!("n{number}");
        vec![thought(&name, length), call(&name, &format!("Note {number}: é is open."))]
    };
    [note(1, 3_100), note(2, 8_000), note(3, 4_500), last]
}

/// The sealed part and the text are about as long as in the real run.
fn long_answer() -> Vec<String> {
    let text = "Step 1 holds: \\u211a is flat, ∀ ε. ".repeat(500);
    vec![thought("long", 843_000), message("long", r#""phase":"final_answer","#, &text)]
}

fn play(plan: &mut Plan, outputs: [Vec<String>; 4], place: Place) -> (Ran, Vec<String>) {
    let before = plan.world.questions().len();
    let ran = plan.run("24", "60m", move |number, _, reply| match number {
        1..=4 => answer(reply, &outputs[number - 1], place),
        5 => PLAN.play(reply, &report("complete", json!([]))),
        _ => panic!("a request after the end"),
    });
    let bodies = plan.world.questions().split_off(before).into_iter().map(|request| request.body).collect();
    (ran, bodies)
}

/// Goes through what the second attempt gets to read after a request without tools.
fn check(ran: &Ran, bodies: &[String], outputs: &[Vec<String>; 4], case: &str) {
    assert_eq!((ran.done.code(), bodies.len()), (0, 5), "{case}: {}", ran.done.stderr);
    let added = added(bodies);
    for (number, added) in added.iter().take(3).enumerate() {
        let rest = split(added, &outputs[number]);
        assert!(is_result(rest[0], &format!("n{}", number + 1)), "{case}");
        // Only the third one is followed by what the next request is about.
        assert_eq!(rest.len(), if number == 2 { 2 } else { 1 }, "{case}");
        assert!(rest.get(1).is_none_or(|note| is_guidance(note, "Lemma note: your last replies")), "{case}");
    }
    // Nothing was called, so nothing has a result. One note begins the next attempt.
    let [note] = split(&added[3], &outputs[3]) else { panic!("{case}") };
    assert!(is_guidance(note, "Lemma note:"), "{case}: {note}");
    // Only the fourth one goes without tools. They stay where they were, and the fifth can use them again.
    let choices: Vec<_> = ran.bodies.iter().map(|body| body.get("tool_choice")).collect();
    assert_eq!(choices, [None, None, None, Some(&json!("none")), None], "{case}");
    assert_eq!((&ran.report["calls"]["reports"], &ran.report["attempts"]), (&json!(1), &json!(2)), "{case}");
    for item in outputs.iter().flatten() {
        let id = item.split('"').nth(3).unwrap();
        assert_eq!(bodies[4].matches(&format!("\"{id}\"")).count(), 1, "{case}: {id}");
    }
}

fn everything_comes_back_as_it_was() {
    let (mut plan, outputs) = (Plan::new(), script(long_answer()));
    let (ran, bodies) = play(&mut plan, outputs.clone(), Place::Both);
    check(&ran, &bodies, &outputs, "long");
    let lengths: Vec<_> = bodies.iter().map(String::len).collect();
    assert!((870_000..900_000).contains(&lengths[4]), "{lengths:?}");
    // What a report says about the size is what has left.
    let sent: Vec<_> =
        ran.report["each"].as_array().unwrap().iter().map(|one| one["bytes"].as_u64().unwrap()).collect();
    assert_eq!(sent, lengths.iter().map(|length| *length as u64).collect::<Vec<_>>());
}

fn whatever_an_answer_looks_like_it_comes_back_whole() {
    let (work, begun) = ("Step 1 holds. ".repeat(40), "I begin with step 1.");
    let (last, remark) = (r#""phase":"final_answer","#, r#""phase":"commentary","#);
    let shapes = [
        vec![thought("a", 900), message("b", last, &work)],
        vec![thought("a", 900), message("b", r#""phase":null,"#, &work)],
        vec![thought("a", 900), message("b", "", &work)],
        // It has thought twice, and said something in between.
        vec![thought("a", 900), message("b", remark, begun), thought("c", 700), message("d", last, &work)],
        vec![thought("a", 900), thought("b", 10), message("c", last, &work), message("d", last, "Step 2 is open.")],
        vec![message("a", last, &work)],
    ];
    let mut plan = Plan::new();
    for (number, shape) in shapes.into_iter().enumerate() {
        let outputs = script(shape);
        for place in [Place::Both, Place::Backwards, Place::Poorer, Place::Preliminary, Place::Events, Place::End] {
            let (ran, bodies) = play(&mut plan, outputs.clone(), place);
            check(&ran, &bodies, &outputs, &format!("shape {number}, {place:?}"));
        }
    }
}

/// The other real run got no further than one note.
fn a_short_note_comes_back_as_it_was() {
    let mut plan = Plan::new();
    let output = script(Vec::new())[0].clone();
    let sent = output.clone();
    let Ran { done, report, .. } = plan.run("24", "60m", move |number, _, reply| match number {
        1 => answer(reply, &sent, Place::Both),
        2 => fail(reply, "a_new_SECRET", Value::Null),
        _ => panic!("it was asked again"),
    });
    let bodies: Vec<_> = plan.world.questions().into_iter().map(|request| request.body).collect();
    let added = added(&bodies);
    let [result] = split(&added[0], &output) else { panic!("something else was added") };
    assert!(is_result(result, "n1"));
    assert!((6_000..9_000).contains(&bodies[1].len()), "{}", bodies[1].len());
    assert_eq!((done.code(), bodies.len(), &report["code"]), (1, 2, &json!("unknown")), "{report}");
}

/// The way in which both real runs ended: it is accepted, it is worked on, and then there is an error.
fn fail(reply: &mut Reply, code: &str, parameter: Value) {
    let error = json!({"type": "invalid_request_error", "code": code, "message": "SECRET", "param": parameter});
    reply.stream();
    reply.event(&json!({"type": "response.created", "response": {"id": "resp_1"}}));
    reply.event(&json!({"type": "response.in_progress", "response": {"id": "resp_1"}}));
    reply.event(&json!({"type": "error", "error": error}));
    reply.end();
}

fn an_error_after_a_long_answer_repeats_nothing() {
    let mut plan = Plan::new();
    // What came, and what is left of it. A field that Lemma does not send has a name that is only the server's.
    let (sealed, odd) = (json!("input[8].encrypted_content"), json!("input[8].SECRET"));
    for (code, parameter, expected, naming, field) in [
        ("a_new_SECRET", Value::Null, "unknown", "unfamiliar", Value::Null),
        ("a_new_SECRET", odd, "unknown", "unfamiliar", Value::Null),
        ("invalid_encrypted_content", sealed.clone(), "invalid_encrypted_content", "known", sealed),
        ("cyber_policy", Value::Null, "cyber_policy", "known", Value::Null),
    ] {
        let outputs = script(long_answer());
        let Ran { done, report, bodies } = plan.run("24", "60m", move |number, _, reply| match number {
            1..=4 => answer(reply, &outputs[number - 1], Place::Both),
            5 => fail(reply, code, parameter.clone()),
            _ => panic!("it was asked again"),
        });
        assert_eq!((done.code(), done.stdout.as_str(), bodies.len()), (1, "", 5), "{code}");
        assert_eq!((&report["reason"], &report["code"]), (&json!("failed"), &json!(expected)), "{report}");
        assert_eq!(
            (&report["requests"], &report["attempts"], &report["answer"]),
            (&json!(5), &json!(2), &json!("none"))
        );
        assert_eq!((&report["idle"]["withheld"], &report["unknown"]["input"]), (&json!(1), &json!(1)), "{report}");
        assert_eq!((&report["tokens"]["input"], &report["tokens"]["output"]), (&json!(400), &json!(40)), "{report}");
        let last = &report["each"][4];
        assert_eq!((&last["ended_by"], &last["error"]["code"]), (&json!("error"), &json!(naming)), "{last}");
        assert_eq!((&last["events"], &last["error"]["type"]), (&json!(3), &json!("invalid_request_error")), "{last}");
        assert_eq!(last["error"]["parameter"], field, "{last}");
        assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{code}");
    }
}
