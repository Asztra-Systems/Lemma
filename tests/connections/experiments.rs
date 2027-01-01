//! What somebody needs who asks the same question again and again: a model and an effort for one run, and numbers that
//! say what the run has come to without saying what it was about.

use std::process::Stdio;

use support::dialect::{EVIDENCE, QUESTION, RING};

use super::providers::{CLAUDE_KEY, claude};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_run_uses_the_model_and_effort_that_it_is_told,
    another_model_keeps_the_effort_that_it_offers,
    what_no_run_can_be_opens_nothing,
    what_a_model_does_not_offer_is_not_sent,
    a_report_says_what_a_run_came_to,
    a_report_tells_nothing_from_zero,
    a_report_says_how_much_is_known_about_usage,
    a_key_is_no_name_of_a_model,
    odd_usage_of_the_other_provider_is_called_the_same,
    a_run_that_breaks_off_is_reported_too,
    what_was_turned_away_has_used_nothing,
    a_report_replaces_no_file,
    an_answer_that_nobody_gets_is_not_called_delivered,
    words_that_are_no_answer_are_not_called_one,
    whoever_answered_and_what_nobody_knows_is_said,
    a_check_is_the_only_support_there_is,
    the_use_of_a_run_can_be_read,
    formulas_arrive_as_they_were_written,
];

/// Private words that belong into no report.
const PROMPT: &str = "Is Nil(R) = 0 for the ring R of PRIVATE-QUESTION?";
const ANSWER: &str = "No. PRIVATE-ANSWER has a nonzero nilpotent.";

pub fn play(answer: impl Fn(Dialect, &Value, &mut Reply) + Send + Sync + 'static) -> World {
    let world = World::new(move |request, reply| {
        let Some(dialect) = Dialect::ALL.into_iter().find(|dialect| dialect.path() == request.path) else {
            panic!("nobody has asked for {}", request.path);
        };
        if let Some(flaw) = dialect.flaw(request) {
            panic!("{flaw}: {}", request.body);
        }
        answer(dialect, &request.json(), reply);
    });
    world.save("cli/anthropic", CLAUDE_KEY);
    let last = settings::load(&world.home()).auth.unwrap();
    world.choose(&last, |settings| {
        settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", Some("high")));
    });
    world
}

fn plain() -> World {
    play(|dialect, _, reply| dialect.play(reply, &Turn { text: &["Yes."], tokens: (10, 2), ..Turn::default() }))
}

fn bodies(world: &World) -> Vec<Value> {
    let asked = |dialect: Dialect| world.server().requests(dialect.path());
    Dialect::ALL.into_iter().flat_map(asked).map(|request| request.json()).collect()
}

fn effort(body: &Value) -> &Value {
    if body.get("messages").is_some() { &body["output_config"]["effort"] } else { &body["reasoning"]["effort"] }
}

/// The arguments that name each way to pay, and the model that was chosen for it.
fn payers() -> Vec<(&'static [&'static str], &'static str, &'static str)> {
    let mut payers = vec![
        (&["--auth", "api-key"][..], "gpt-6.2-sol", "gpt-6.3-astra"),
        (&["--provider", "anthropic"], "claude-opus-5-6", "claude-sonnet-5-6"),
    ];
    if cfg!(feature = "chatgpt") {
        payers.push((&["--auth", "chatgpt"], "gpt-6.3-astra", "gpt-6.2-sol"));
    }
    payers
}

fn read(world: &World, name: &str) -> Value {
    serde_json::from_slice(&fs::read(world.scratch.path().join(name)).unwrap()).unwrap()
}

fn a_run_uses_the_model_and_effort_that_it_is_told() {
    for (payer, usual, other) in payers() {
        let world = plain();
        let saved = fs::read(world.home().join("cli/settings.json")).unwrap();
        for (more, model, level) in [
            (&["--model", other, "--effort", "max"][..], other, "max"),
            (&["--model", usual, "--effort=low"], usual, "low"),
            (&["--effort", "xhigh"], usual, "xhigh"),
        ] {
            let before = bodies(&world).len();
            let done = finish(&mut world.lemma(&[&["run"][..], payer, more, &["hello"]].concat()), b"");
            assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{}", done.stderr);
            let asked = bodies(&world).split_off(before);
            assert_eq!(asked.len(), 1);
            assert_eq!((&asked[0]["model"], effort(&asked[0])), (&json!(model), &json!(level)), "{payer:?} {more:?}");
            // Whoever runs it sees what it runs with, and who pays.
            let name = lemma::provider::EFFORTS.iter().find(|(word, _)| *word == level).unwrap().1;
            assert!(done.stderr.contains(&format!(" - {name} - ")), "{}", done.stderr);
        }
        // One run is no choice.
        assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), saved);
        assert!(!world.home().join("cli/conversations.db").exists());
    }
}

fn another_model_keeps_the_effort_that_it_offers() {
    let world = plain();
    let run =
        |more: &[&str]| finish(&mut world.lemma(&[&["run", "--auth", "api-key"][..], more, &["hello"]].concat()), b"");
    let done = run(&["--model", "gpt-6-luna"]);
    assert_eq!((done.code(), done.stderr.as_str()), (0, "lemma: GPT-6 Luna - High - OpenAI API key\n"));
    // Nobody here knows what this one offers, so it decides, and whoever has chosen it is told.
    let done = run(&["--model", "gpt-99"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let told =
        "lemma: The effort that you usually use is not known to be available for gpt-99, so the model decides.\n";
    assert_eq!(done.stderr, format!("{told}lemma: gpt-99 - OpenAI API key\n"));
    let asked = bodies(&world);
    assert_eq!((effort(&asked[0]), &asked[1]["model"]), (&json!("high"), &json!("gpt-99")));
    assert!(asked[1].get("reasoning").is_none_or(|reasoning| reasoning.get("effort").is_none()), "{}", asked[1]);
}

fn what_no_run_can_be_opens_nothing() {
    let world = plain();
    let connections = world.connections();
    for (arguments, expected) in [
        (&["run", "--effort", "huge", "hello"][..], "--effort takes low, medium, high, xhigh or max."),
        (&["run", "--effort", "High", "hello"], "--effort takes low"),
        (&["run", "--effort", "hello"], "--effort takes low"),
        (&["run", "--model", "gpt 6", "hello"], "--model takes the ID of a model"),
        (&["run", "--model", "", "hello"], "--model takes the ID of a model"),
        (&["run", "--model", CLAUDE_KEY, "hello"], "That looks like an API key"),
        (&["run", "--model", concat!("openai:", "sk-proj-0123"), "hello"], "That looks like an API key"),
        (&["run", "--model", concat!("OPENAI_API_KEY=", "sk-proj-0123"), "hello"], "That looks like an API key"),
        (&["run", "--model", "desk-1", "--time", "0s", "hello"], "--time takes a length"),
        (&["run", "--report", "", "hello"], "--report takes the name of a new file"),
        (&["run", "--usage=yes", "hello"], "Unknown command or option: --usage\n"),
        // Whoever puts a key in the wrong place does not find it in a log.
        (&["run", "--effort", OTHER_KEY, "hello"], "--effort takes low"),
        (&["run", "--time", OTHER_KEY, "hello"], "--time takes a length"),
        (&["run", "--max-requests", OTHER_KEY, "hello"], "--max-requests takes a number"),
        (&["run", "--max-cost", OTHER_KEY, "hello"], "--max-cost takes an amount"),
        (
            &["run", "--auth", OTHER_KEY, "hello"],
            if cfg!(feature = "chatgpt") { "--auth takes" } else { "API keys only" },
        ),
        (&["run", concat!("--key=", "sk-proj-0123"), "hello"], "Unknown command or option: --key\n"),
        (&[OTHER_KEY], "Unknown command or option.\n"),
        (&["run", concat!("-key:", "sk-proj-0123"), "hello"], "Unknown command or option.\n"),
        (&["run", concat!("--api-key ", "sk-proj-0123"), "hello"], "Unknown command or option.\n"),
        (&["histroy"], "Unknown command or option: histroy\n"),
        // An option is no value, unless somebody insists.
        (&["run", "--model", "--usage", "hello"], "--model takes the ID of a model"),
        (&["run", "--report", "--persist", "hello"], "--report takes the name of a new file"),
        (&["run", "--report", "-", "hello"], "--report takes the name of a new file"),
        (&["run", "--model", "gpt-6.2-sol"], "needs a prompt"),
        (&["serve", "--stdio", "--model", "gpt-6.2-sol"], "Unknown command or option"),
        (&["serve", "--stdio", "--effort", "max"], "Unknown command or option"),
    ] {
        let done = finish(&mut world.lemma(arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.contains(expected) && !done.stderr.contains("sk-"), "{arguments:?}: {}", done.stderr);
        assert!(!world.was_needed(), "{arguments:?}");
    }
    if cfg!(feature = "demo") {
        for option in ["--model=gpt-6.2-sol", "--effort=max"] {
            let done = finish(&mut world.lemma(&["run", "--demo", option, "hello"]), b"");
            assert!(done.code() == 2 && done.stderr.contains("The demo is scripted"), "{}", done.stderr);
        }
    }
    assert_eq!((world.connections(), world.accesses().len()), (connections, 0));
}

fn what_a_model_does_not_offer_is_not_sent() {
    let world = plain();
    world.choose("anthropic_api_key", |settings| {
        let traits = serde_json::from_value(json!({"efforts": ["low", "high"], "tools": true})).unwrap();
        let chosen = claude("claude-new-1", "Claude New 1", Some("high"));
        settings.anthropic_api_key = Some(Choice { traits: Some(traits), ..chosen });
    });
    let connections = world.connections();
    for arguments in [
        &["run", "--effort", "max", "--report", "r.json", "hello"][..],
        &["run", "--auth", "api-key", "--model", "gpt-99", "--effort", "max", "--report", "r.json", "hello"],
    ] {
        let done = finish(&mut world.lemma(arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.contains("This effort is not known to be available for this model"), "{}", done.stderr);
        // What never began has no report either.
        assert!(!world.scratch.path().join("r.json").exists());
    }
    assert_eq!(world.connections(), connections);
    // What the provider has said about one model says nothing about another one.
    let run = ["run", "--model", "claude-opus-5-6", "--effort", "max", "hello"];
    let done = finish(&mut world.lemma(&run), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{}", done.stderr);
    assert_eq!(effort(&bodies(&world)[0]), "max");
}

/// Two notes, then work, then a part of the answer.
fn research(dialect: Dialect, body: &Value, reply: &mut Reply) {
    let turn = match (dialect.results(body).len(), body.to_string().contains("Step 1 holds")) {
        (0, _) => Turn { calls: &[("n0", "note", &["{\"text\":\"a\"}"])], tokens: (100, 7), ..Turn::default() },
        (1, _) => Turn { calls: &[("n1", "note", &["{\"text\":\"b\"}"])], tokens: (100, 7), ..Turn::default() },
        (_, false) => Turn { text: &["Step 1 holds, step 2 is open."], tokens: (200, 50), ..Turn::default() },
        _ => Turn {
            text: &[ANSWER],
            calls: &[("done", "report", &["{\"status\":\"partial\",\"addressed\":[]}"])],
            tokens: (300, 60),
        },
    };
    dialect.play(reply, &turn);
}

fn a_report_says_what_a_run_came_to() {
    for (payer, usual, _) in payers() {
        let world = play(research);
        let arguments = [
            &["run", "--persist", "--effort", "max", "--max-requests", "9", "--time", "5m"][..],
            payer,
            &["--report", "run.json", "-"],
        ];
        let done = finish(&mut world.lemma(&arguments.concat()), PROMPT.as_bytes());
        assert_eq!((done.code(), done.stdout.as_str()), (1, &*format!("{ANSWER}\n")), "{}", done.stderr);
        let report = read(&world, "run.json");
        let is_claude = payer.contains(&"anthropic");
        let served = if is_claude { "claude-fixture" } else { "gpt-fixture" };
        for (place, expected) in [
            ("/version", json!(1)),
            ("/lemma", json!(env!("CARGO_PKG_VERSION"))),
            ("/auth", json!(if payer.contains(&"chatgpt") { "chatgpt" } else { "api_key" })),
            ("/provider", json!(if is_claude { "anthropic" } else { "openai" })),
            ("/asked", json!({"model": usual, "effort": "max"})),
            ("/served", json!({"models": [served], "efforts": []})),
            ("/persist", json!(true)),
            ("/limits/requests", json!(9)),
            ("/limits/seconds", json!(300)),
            ("/reason", json!("partial")),
            ("/code", Value::Null),
            // All of a reply, even if it settles only a part of the question.
            ("/answer", json!("whole")),
            ("/is_delivered", json!(true)),
            ("/is_supported", json!(false)),
            ("/requests", json!(4)),
            ("/attempts", json!(2)),
            ("/calls", json!({"notes": 2, "reports": 1, "recalls": 0, "checks": 0, "others": 0})),
            ("/idle", json!({"in_a_row": 0, "most_in_a_row": 2, "notes": 2, "withheld": 0})),
            ("/checks", json!({"accepted": 0, "rejected": 0})),
            ("/condensed", json!(0)),
            ("/tokens/input", json!(700)),
            ("/tokens/cached", json!(0)),
            ("/tokens/new", json!(700)),
            ("/tokens/output", json!(124)),
            ("/unknown/input", json!(0)),
            ("/longest_input", json!(300)),
        ] {
            assert_eq!(report.pointer(place), Some(&expected), "{payer:?} {place}: {report}");
        }
        let total = report["ms"]["total"].as_u64().unwrap();
        assert!(report["ms"]["first_text"].as_u64().unwrap() <= total, "{report}");
        let each = report["each"].as_array().unwrap();
        let asked = bodies(&world);
        assert_eq!((each.len(), asked.len()), (4, 4));
        for (index, one) in each.iter().enumerate() {
            assert_eq!(
                (&one["number"], &one["fate"], &one["code"]),
                (&json!(index + 1), &json!("answered"), &Value::Null)
            );
            assert_eq!((&one["model"], &one["has_ended"]), (&json!(served), &json!(true)), "{one}");
            assert_eq!(one["ms"]["text"].is_null(), index < 2, "only the last two said something: {one}");
        }
        assert_eq!((&each[0]["calls"]["notes"], &each[3]["calls"]["reports"]), (&json!(1), &json!(1)));
        // A request that contains the one before it is longer.
        let sizes: Vec<_> = each.iter().map(|one| one["bytes"].as_u64().unwrap()).collect();
        assert!(sizes.is_sorted() && sizes[0] > 100, "{sizes:?}");
        // It is about the run and never about the question, the answer or who has asked.
        let text = report.to_string();
        for private in ["PRIVATE", "Step 1", "sk-", "Bearer", "access-", "ada", "example.com"] {
            assert!(!text.contains(private), "{private} in {text}");
        }
        assert!(!done.stderr.contains("tokens"), "nobody has asked for --usage: {}", done.stderr);
    }
}

/// A provider that says nothing about a number has not said that it is zero.
fn a_report_tells_nothing_from_zero() {
    for (told, tokens, unknown) in [
        (
            Some(json!({"input_tokens": 9, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 0})),
            json!({"input": 9, "cached": 0, "cache_written": null, "new": 9, "output": 0, "reasoning": null}),
            json!({"input": 0, "cached": 0, "cache_written": 1, "new": 0, "output": 0, "reasoning": 1}),
        ),
        (
            None,
            json!({"input": null, "cached": null, "cache_written": null, "new": null, "output": null, "reasoning": null}),
            json!({"input": 1, "cached": 1, "cache_written": 1, "new": 1, "output": 1, "reasoning": 1}),
        ),
    ] {
        let world = play(move |dialect, _, reply| {
            let mut events = dialect.events(&Turn { text: &["Yes."], ..Turn::default() });
            let last = events.last_mut().unwrap()["response"].as_object_mut().unwrap();
            match &told {
                Some(told) => {
                    last.insert("usage".into(), told.clone());
                    last.insert("reasoning".into(), json!({"effort": "low", "summary": null}));
                }
                None => drop(last.remove("usage")),
            }
            dialect.send(reply, &events);
        });
        let run = ["run", "--auth", "api-key", "--usage", "--report", "r.json", "hello"];
        let done = finish(&mut world.lemma(&run), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{}", done.stderr);
        let report = read(&world, "r.json");
        assert_eq!((&report["tokens"], &report["unknown"]), (&tokens, &unknown));
        // Another effort than somebody has asked for would not go unnoticed.
        let efforts = if tokens["input"].is_null() { json!([]) } else { json!(["low"]) };
        assert_eq!((&report["asked"]["effort"], &report["served"]["efforts"]), (&json!("high"), &efforts));
        assert_eq!(done.stderr.contains("Effort: high, and the provider says low."), efforts != json!([]));
        assert_eq!(done.stderr.contains("Input: unknown"), tokens["input"].is_null(), "{}", done.stderr);
        assert_eq!(done.stderr.contains("Input: 9 tokens"), !tokens["input"].is_null(), "{}", done.stderr);
    }
}

/// Whether all numbers are there, some, none, or something that is no number.
fn a_report_says_how_much_is_known_about_usage() {
    let details = |cached: Value, reasoning: Value| {
        json!({"input_tokens": 9, "input_tokens_details": {"cached_tokens": cached, "cache_write_tokens": 0},
            "output_tokens": 4, "output_tokens_details": {"reasoning_tokens": reasoning}})
    };
    for (told, usage, input) in [
        (Some(details(json!(0), json!(0))), "complete", json!(9)),
        (Some(details(json!(0), Value::Null)), "partial", json!(9)),
        (Some(json!({"input_tokens": 9, "output_tokens": 0})), "partial", json!(9)),
        (Some(json!({"input_tokens": 9, "output_tokens": "SECRET"})), "malformed", Value::Null),
        (Some(details(json!(-1), json!(0))), "malformed", json!(9)),
        (Some(details(json!(10), json!(0))), "malformed", json!(9)),
        (Some(json!({"input_tokens": 9})), "malformed", Value::Null),
        (Some(json!({"input_tokens": 9, "output_tokens": 4, "input_tokens_details": "SECRET"})), "malformed", json!(9)),
        (Some(json!("SECRET")), "malformed", Value::Null),
        (Some(json!({})), "missing", Value::Null),
        (Some(Value::Null), "missing", Value::Null),
        (None, "missing", Value::Null),
    ] {
        let sent = told.clone();
        let world = play(move |dialect, _, reply| {
            let mut events = dialect.events(&Turn { text: &["Yes."], ..Turn::default() });
            let last = events.last_mut().unwrap()["response"].as_object_mut().unwrap();
            last.remove("usage");
            last.extend(sent.clone().map(|told| ("usage".into(), told)));
            dialect.send(reply, &events);
        });
        let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--report", "r.json", "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (0, "Yes.\n"), "{}", done.stderr);
        let report = read(&world, "r.json");
        let one = &report["each"][0];
        assert_eq!((&one["usage"], &one["tokens"]["input"]), (&json!(usage), &input), "{told:?}: {one}");
        assert_eq!((&one["http_status"], &one["attempt"], &one["tools"]), (&json!(200), &json!(1), &Value::Null));
        assert_eq!((&report["conversation"], &report["goes_on"]), (&Value::Null, &json!(false)), "{report}");
        assert!(!report.to_string().contains("SECRET"), "{report}");
    }
}

/// Whatever stands between Lemma and a provider can put anything there.
fn a_key_is_no_name_of_a_model() {
    let world = play(|dialect, _, reply| {
        let mut events = dialect.events(&Turn { text: &["Yes."], ..Turn::default() });
        events.last_mut().unwrap()["response"]["model"] = json!("sk-proj-SECRET");
        dialect.send(reply, &events);
    });
    let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--usage", "--report", "r.json", "hello"]), b"");
    let report = read(&world, "r.json");
    assert_eq!((done.code(), &report["served"]["models"]), (0, &json!([])), "{report}");
    assert!(!report.to_string().contains("SECRET") && !done.stderr.contains("SECRET"), "{}", done.stderr);
}

/// The other provider counts in several events.
fn odd_usage_of_the_other_provider_is_called_the_same() {
    for (told, usage) in [
        (json!({"output_tokens": "SECRET"}), "malformed"),
        (json!({"output_tokens": 3, "output_tokens_details": {"thinking_tokens": 4}}), "malformed"),
        (json!("SECRET"), "malformed"),
        (json!({"output_tokens": 3}), "partial"),
        (Value::Null, "missing"),
    ] {
        let world = play(move |dialect, _, reply| {
            let mut events = dialect.events(&Turn { text: &["Yes."], tokens: (9, 1), ..Turn::default() });
            for event in &mut events {
                if let Some(usage) = event.get_mut("usage") {
                    *usage = told.clone();
                } else if let Some(usage) = event.pointer_mut("/message/usage") {
                    usage["output_tokens"] = Value::Null;
                }
            }
            dialect.send(reply, &events);
        });
        let done = finish(&mut world.lemma(&["run", "--provider", "anthropic", "--report", "r.json", "hello"]), b"");
        let report = read(&world, "r.json");
        assert_eq!(report["each"][0]["usage"], usage, "{}: {report}", done.stderr);
        assert!(!report.to_string().contains("SECRET"), "{report}");
    }
}

fn a_run_that_breaks_off_is_reported_too() {
    let world = play(|dialect, _, reply| {
        reply.stream();
        dialect.events(&Turn { text: &["PRIVATE-HALF"], ..Turn::default() })[..2]
            .iter()
            .for_each(|event| reply.event(event));
        reply.end();
    });
    let run = ["run", "--auth", "api-key", "--report", "r.json", "hello"];
    let done = finish(&mut world.lemma(&run), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (1, "PRIVATE-HALF\n"), "{}", done.stderr);
    let report = read(&world, "r.json");
    assert_eq!((&report["reason"], &report["code"]), (&json!("interrupted"), &json!("stream_ended")), "{report}");
    assert_eq!((&report["answer"], &report["requests"]), (&json!("part"), &json!(1)));
    let one = &report["each"][0];
    assert_eq!((&one["fate"], &one["code"]), (&json!("unknown"), &json!("stream_ended")), "{one}");
    // A call can have been on its way.
    assert_eq!((&one["calls"], &one["dollars"], &report["dollars"]), (&Value::Null, &Value::Null, &Value::Null));
    assert_eq!((&one["has_ended"], &one["events"]), (&json!(false), &json!(2)), "{one}");
    assert!(one["ms"]["text"].is_u64() && one["tokens"]["input"].is_null() && report["tokens"]["input"].is_null());
    assert!(!report.to_string().contains("PRIVATE"), "{report}");
    assert_eq!(bodies(&world).len(), 1, "what may have been received is not sent again");
}

fn what_was_turned_away_has_used_nothing() {
    let world = play(|dialect, body, reply| {
        if body.to_string().contains("Step 1 holds") {
            let error = json!({"error": {"code": "rate_limit_exceeded", "message": "SECRET"}});
            return reply.full(429, &[("x-request-id", REQUEST_ID)], &error.to_string());
        }
        dialect.play(reply, &Turn { text: &["Step 1 holds."], tokens: (200, 50), ..Turn::default() });
    });
    let run = ["run", "--auth", "api-key", "--persist", "--usage", "--report", "r.json", "hello"];
    let done = finish(&mut world.lemma(&run), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (1, ""), "{}", done.stderr);
    assert!(done.stderr.contains("There is no answer."), "{}", done.stderr);
    let report = read(&world, "r.json");
    // What an earlier attempt has said went to standard error. It is no answer.
    assert_eq!((&report["answer"], &report["requests"]), (&json!("none"), &json!(2)), "{report}");
    assert_eq!((&report["tokens"]["input"], &report["unknown"]["input"]), (&json!(200), &json!(0)), "{report}");
    let last = &report["each"][1];
    assert_eq!((&last["fate"], &last["code"]), (&json!("rejected"), &json!("rate_limit_exceeded")), "{last}");
    assert_eq!((&last["tokens"]["input"], &last["has_ended"]), (&json!(0), &json!(false)), "{last}");
    assert_eq!((&last["calls"]["notes"], &last["dollars"]), (&json!(0), &json!("0.00")), "{last}");
    assert!(last["trace"].as_str().unwrap().contains(REQUEST_ID) && !report.to_string().contains("SECRET"));
    // Even without a price it is clear what nothing costs.
    let run = ["run", "--auth", "api-key", "--model", "gpt-99", "--usage", "--report", "s.json", "Step 1 holds."];
    let done = finish(&mut world.lemma(&run), b"");
    assert!(done.code() == 1 && !done.stderr.contains("Cost:"), "{}", done.stderr);
    assert_eq!(read(&world, "s.json")["dollars"], "0.00");
}

fn words_that_are_no_answer_are_not_called_one() {
    // Whoever wants to look something up first has not answered yet, and here there is no further request.
    let world = play(|dialect, _, reply| {
        dialect.play(reply, &Turn { text: &["Let me look."], calls: &[("c1", "lookup", &["{}"])], tokens: (9, 1) })
    });
    for (payer, ..) in payers() {
        let run = [&["run", "--persist", "--max-requests", "1", "--report", "r.json"][..], payer, &["hello"]];
        let done = finish(&mut world.lemma(&run.concat()), b"");
        let report = read(&world, "r.json");
        assert_eq!((&report["reason"], &report["answer"]), (&json!("limit"), &json!("part")), "{}", done.stderr);
        assert_eq!(report["each"][0]["fate"], "answered");
        fs::remove_file(world.scratch.path().join("r.json")).unwrap();
    }
    // Neither has a model that stops because it does not want to.
    let world = play(|dialect, _, reply| {
        let mut events = dialect.events(&Turn { text: &["First, take"], tokens: (9, 1), ..Turn::default() });
        let last = events.iter_mut().find(|event| event["type"] == "message_delta").unwrap();
        last["delta"]["stop_reason"] = json!("refusal");
        dialect.send(reply, &events);
    });
    let run = ["run", "--provider", "anthropic", "--report", "r.json", "hello"];
    let done = finish(&mut world.lemma(&run), b"");
    let report = read(&world, "r.json");
    assert_eq!((&report["reason"], &report["answer"]), (&json!("refused"), &json!("part")), "{}", done.stderr);
}

fn a_report_replaces_no_file() {
    let world = plain();
    let connections = world.connections();
    let path = world.scratch.path().join("r.json");
    fs::write(&path, "mine").unwrap();
    let device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    for name in ["r.json", "nowhere/r.json", "home", device] {
        let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--report", name, "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{name}: {}", done.stderr);
        assert!(done.stderr.contains("The report needs a new file"), "{name}: {}", done.stderr);
    }
    // A conversation is no different, and it says so before anything else.
    for run in [&["--report", "r.json"][..], &["--report=r.json"], &["resume", "c0123456789ab", "--report", "r.json"]] {
        let done = finish(&mut world.lemma(run), b"hello\n");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{run:?}: {}", done.stderr);
        assert!(done.stderr.contains("The report needs a new file"), "{run:?}: {}", done.stderr);
    }
    assert_eq!((fs::read_to_string(&path).unwrap().as_str(), world.connections()), ("mine", connections));
}

fn an_answer_that_nobody_gets_is_not_called_delivered() {
    let world = plain();
    let run = ["run", "--auth", "api-key", "--persist", "--usage", "--report", "r.json", "hello"];
    let mut child = world.lemma(&run).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // Whoever was to read it is gone.
    drop(child.stdout.take());
    let done = child.wait_with_output().unwrap();
    assert_eq!(done.status.code(), Some(1));
    let (report, shown) = (read(&world, "r.json"), String::from_utf8(done.stderr).unwrap());
    assert_eq!((&report["is_delivered"], &report["answer"]), (&json!(false), &json!("whole")), "{report}");
    assert!(shown.contains("Standard output has not taken all of it."), "{shown}");
}

fn whoever_answered_and_what_nobody_knows_is_said() {
    // The first request is answered by another model than the second one, and nobody says what that one has used.
    let world = play(|dialect, body, reply| {
        let is_first = !body.to_string().contains("Step 1 holds");
        let turn = match is_first {
            true => Turn { text: &["Step 1 holds."], tokens: (10, 5), ..Turn::default() },
            false => Turn {
                text: &["All of it holds."],
                calls: &[("done", "report", &["{\"status\":\"candidate\",\"addressed\":[]}"])],
                tokens: (10, 5),
            },
        };
        let mut events = dialect.events(&turn);
        let last = events.last_mut().unwrap()["response"].as_object_mut().unwrap();
        last.insert("model".into(), json!(if is_first { "gpt-other" } else { "gpt-6.2-sol" }));
        if !is_first {
            last.remove("usage");
        }
        dialect.send(reply, &events);
    });
    let run = ["run", "--auth", "api-key", "--persist", "--usage", "--report", "r.json", "hello"];
    let done = finish(&mut world.lemma(&run), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let cost = "Cost: that amount has what Lemma set aside in it. Nobody has said how much 1 response used.";
    for expected in ["Model: gpt-6.2-sol, which has answered as gpt-other. ", cost, "Input: at least 10 tokens"] {
        assert!(done.stderr.contains(expected), "{expected} is not in {}", done.stderr);
    }
    let report = read(&world, "r.json");
    assert_eq!(report["served"]["models"], json!(["gpt-other", "gpt-6.2-sol"]));
    assert_eq!((&report["longest_input"], &report["unknown"]["input"]), (&json!(10), &json!(1)));
    // Without a price the amount is unknown too, and a plan has none at all.
    let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--model", "gpt-99", "--usage", "hello"]), b"");
    assert!(done.stderr.contains("\nCost: unknown.\n"), "{}", done.stderr);
    if cfg!(feature = "chatgpt") {
        let done = finish(&mut world.lemma(&["run", "--auth", "chatgpt", "--usage", "hello"]), b"");
        assert!(done.code() == 0 && !done.stderr.contains("Cost:"), "{}", done.stderr);
    }
}

/// The command line has no check of its own, so whatever a model claims there stays its word.
fn a_check_is_the_only_support_there_is() {
    let world = play(|dialect, body, reply| {
        if body.to_string().contains("report") {
            dialect.play(reply, &RING[3])
        } else {
            dialect.play(reply, &Turn { calls: &[], ..RING[3] })
        }
    });
    for more in [&["--persist"][..], &[]] {
        let arguments =
            [&["run", "--auth", "api-key", "--usage", "--report", "r.json"][..], more, &[QUESTION]].concat();
        let done = finish(&mut world.lemma(&arguments), b"");
        assert!(done.code() == 0 && done.stdout.contains(EVIDENCE), "{}", done.stderr);
        assert!(done.stderr.contains("Outcome: answered. Nothing here has checked it."), "{}", done.stderr);
        let report = read(&world, "r.json");
        assert_eq!((&report["reason"], &report["answer"]), (&json!("answered"), &json!("whole")));
        assert_eq!(report["is_supported"], false);
        fs::remove_file(world.scratch.path().join("r.json")).unwrap();
    }
    if cfg!(feature = "demo") {
        let run = ["run", "--demo", "--persist", "--usage", "--report", "r.json", QUESTION];
        let done = finish(&mut world.lemma(&run), b"");
        assert_eq!(done.code(), 0, "{}", done.stderr);
        assert!(done.stderr.contains("Outcome: supported. The answer cites evidence that"), "{}", done.stderr);
        let report = read(&world, "r.json");
        assert_eq!((&report["reason"], &report["is_supported"]), (&json!("supported"), &json!(true)));
        assert_eq!(report["detail"], json!(null), "it says what was checked, and that is about the question");
        assert_eq!(report["checks"], json!({"accepted": 1, "rejected": 1}), "{report}");
        assert_eq!((&report["auth"], &report["asked"]["model"]), (&Value::Null, &Value::Null));
    }
}

fn the_use_of_a_run_can_be_read() {
    let world = play(research);
    let run = ["run", "--auth", "api-key", "--persist", "--usage", PROMPT];
    let done = finish(&mut world.lemma(&run), b"");
    // What goes through a pipe is the answer and nothing else.
    assert_eq!((done.code(), done.stdout.as_str()), (1, &*format!("{ANSWER}\n")), "{}", done.stderr);
    for expected in [
        "Outcome: partial. ",
        "Model: gpt-6.2-sol, which has answered as gpt-fixture. Effort: high.",
        "Work: 4 requests, 0 checks, 2 attempts, $",
        ". 2 responses brought no more than notes.",
        "Cost: that amount is not exact. The provider has not said everything that the price depends on.",
        "Input: 700 tokens, of which 0 came from a cache. The longest request had 300.",
        "Output: 124 tokens, of which 0 were for thinking.",
        "Time: ",
    ] {
        assert!(done.stderr.contains(expected), "{expected} is not in {}", done.stderr);
    }
}

fn formulas_arrive_as_they_were_written() {
    const FORMULA: &str = "Sei 𝔽₂[x]/(x²−1) ≅ 𝔽₂[ε], ∀ε∈R: ε² = 0 ⟹ ε ∈ 𝔫. 환 «ℚ̄» — é ≠ e\u{301}";
    let world = play(|dialect, body, reply| {
        let asked = format!("{FORMULA}\r\n\tline 2\n");
        assert_eq!(dialect.asks(body, &asked), 1, "{body}");
        let text: &[_] = &["∃ 0 ≠ ε", " mit ε² = 0: 𝔫", " ≠ 0 环"];
        dialect.play(reply, &Turn { text, tokens: (1, 1), ..Turn::default() });
    });
    for (payer, ..) in payers() {
        let input = format!("\u{feff}{FORMULA}\r\n\tline 2\n");
        let done = finish(&mut world.lemma(&[&["run"][..], payer, &["-"]].concat()), input.as_bytes());
        assert_eq!((done.code(), done.stdout.as_str()), (0, "∃ 0 ≠ ε mit ε² = 0: 𝔫 ≠ 0 环\n"), "{}", done.stderr);
    }
    assert_eq!(bodies(&world).len(), payers().len());
    // Half a letter is no text, and nothing is sent instead of it.
    let done = finish(&mut world.lemma(&["run", "-"]), b"\xf0\x9d");
    assert!(done.code() == 2 && done.stderr.contains("not UTF-8"), "{}", done.stderr);
    assert_eq!(bodies(&world).len(), payers().len());
}
