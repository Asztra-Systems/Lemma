//! Two providers on one computer. Whoever names one of them never gets the other, neither its key nor its models.

use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_one_shot_uses_the_provider_that_it_names,
    what_does_not_go_together_opens_nothing,
    between_two_keys_nobody_guesses,
    a_one_shot_says_what_its_model_does_not_offer,
    a_host_names_its_provider_once,
    a_host_without_a_key_for_its_provider_gets_no_other,
    conversations_stay_with_their_provider,
    trouble_with_one_provider_never_reaches_the_other,
    a_dollar_limit_reaches_every_request_of_a_key,
];

pub const CLAUDE_KEY: &str = "sk-ant-synthetic-key-of-the-cli";
pub const HOST_CLAUDE_KEY: &str = "sk-ant-synthetic-host-key";
pub const NEW_CLAUDE_KEY: &str = "sk-ant-synthetic-replacement";
/// Works only together with a workspace.
pub const WIDE_KEY: &str = "sk-ant-synthetic-organization";

/// Anthropic next to OpenAI, each as strict as the real one about what it accepts.
pub fn either(request: &Received, reply: &mut Reply) {
    if !request.headers.contains_key("anthropic-version") {
        return model(request, reply);
    }
    let refuse = |reply: &mut Reply, status, kind: &str| {
        let error = json!({"type": "error", "error": {"type": kind, "message": "SECRET"}});
        reply.full(status, &[("request-id", "req_01AbCdEfGhIjKlMnOpQrStUv")], &error.to_string());
    };
    let is_from = |key: &str| request.header("authorization") == format!("Bearer {key}");
    match request.header("anthropic-workspace-id") {
        "wrkspc_right" if is_from(WIDE_KEY) => {}
        _ if is_from(WIDE_KEY) => return refuse(reply, 400, "invalid_request_error"),
        "" if [CLAUDE_KEY, HOST_CLAUDE_KEY, NEW_CLAUDE_KEY].into_iter().any(is_from) => {}
        _ => return refuse(reply, 401, "authentication_error"),
    }
    let supported = |words: &[&str]| -> Value {
        let mut effort = json!({"supported": !words.is_empty()});
        for word in ["low", "medium", "high", "xhigh", "max"] {
            effort[word] = json!({"supported": words.contains(&word)});
        }
        json!({"effort": effort, "thinking": {"types": {"adaptive": {"supported": true}}}})
    };
    let listed = |id: &str, name: &str, capabilities: Value| {
        json!({"type": "model", "id": id, "display_name": name,
        "lifecycle": "active", "max_tokens": 64_000, "capabilities": capabilities})
    };
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/models?limit=100") => {
            let first =
                listed("claude-opus-5-6", "Claude Opus 5.6", supported(&["low", "medium", "high", "xhigh", "max"]));
            reply.json(200, &json!({"data": [first], "has_more": true, "last_id": "claude-opus-5-6"}));
        }
        ("GET", "/v1/models?limit=100&after_id=claude-opus-5-6") => {
            let second = [
                listed("claude-new-1", "Claude New 1", supported(&["low", "high"])),
                listed("claude-plain", "Claude Plain", Value::Null),
            ];
            reply.json(200, &json!({"data": second, "has_more": false, "last_id": "claude-plain"}));
        }
        ("POST", "/v1/messages") => {
            if let Some(flaw) = Dialect::Messages.flaw(request) {
                panic!("{flaw}: {}", request.body);
            }
            let body = request.json();
            let last = body["messages"].as_array().unwrap().last().unwrap()["content"].as_array().unwrap().last();
            match last.unwrap()["text"].as_str().unwrap() {
                "hello" => claude_says(reply, "Hello from Claude."),
                "limit" => refuse(reply, 429, "rate_limit_error"),
                "overloaded" => refuse(reply, 529, "overloaded_error"),
                "no credit" => refuse(reply, 402, "billing_error"),
                "elsewhere" => reply.full(307, &[("location", "/v1/responses")], ""),
                other => claude_says(reply, &format!("Claude heard {other}.")),
            }
        }
        _ => reply.full(404, &[], ""),
    }
}

pub fn claude_says(reply: &mut Reply, text: &str) {
    let mut events = Dialect::Messages.events(&Turn { text: &["?"], ..Turn::default() });
    events[3]["delta"]["text"] = text.into();
    Dialect::Messages.send(reply, &events);
}

pub fn claude(model: &str, name: &str, effort: Option<&str>) -> Choice {
    let (model, name, effort) = (model.into(), name.into(), effort.map(str::to_owned));
    Choice { account: None, model, name, effort, traits: None }
}

/// A user who has set up everything there is.
pub fn with_everything() -> World {
    let world = World::new(either);
    world.save("cli/anthropic", CLAUDE_KEY);
    let last = settings::load(&world.home()).auth.unwrap();
    world.choose(&last, |settings| {
        settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", Some("high")));
    });
    world.accesses();
    world
}

/// The questions that Anthropic has got.
pub fn asked_claude(world: &World) -> Vec<Received> {
    world.server().requests("/v1/messages")
}

fn a_one_shot_uses_the_provider_that_it_names() {
    let world = with_everything();
    let saved = fs::read(world.home().join("cli/settings.json")).unwrap();
    let anthropic = ("Claude Opus 5.6 - High - Anthropic API key", "Hello from Claude.\n", "anthropic", CLAUDE_KEY);
    let openai = ("GPT-6.2 Sol - High - OpenAI API key", "Hello from the model.\n", "openai", OTHER_KEY);
    for (arguments, (line, answer, record, key)) in [
        (&["run", "--provider", "anthropic", "--auth", "api-key", "-"][..], anthropic),
        (&["run", "--provider=anthropic", "-"], anthropic),
        (&["run", "--auth", "api-key", "--provider", "openai", "-"], openai),
    ] {
        let before = world.server().received().len();
        let done = finish(&mut world.lemma(arguments), b"hello");
        assert_eq!((done.code(), done.stdout.as_str()), (0, answer), "{}", done.stderr);
        assert_eq!(done.stderr, format!("lemma: {line}\n"));
        // One request, no list of models, and nobody has looked at another key.
        let requests = world.server().received().split_off(before);
        assert_eq!((requests.len(), requests[0].header("authorization")), (1, &*format!("Bearer {key}")));
        let accesses = world.accesses();
        assert!(accesses.iter().all(|access| *access == format!("read cli/{record}")), "{accesses:?}");
    }
    let body = asked_claude(&world)[0].json();
    assert_eq!((&body["model"], &body["output_config"]["effort"]), (&json!("claude-opus-5-6"), &json!("high")));
    assert!(body.get("tools").is_none() && body.get("reasoning").is_none(), "{body}");
    // It has changed no choice and saved no conversation.
    assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), saved);
    assert!(!world.home().join("cli/conversations.db").exists());
}

fn what_does_not_go_together_opens_nothing() {
    let world = with_everything();
    let connections = world.connections();
    let plan = if cfg!(feature = "chatgpt") { "A ChatGPT plan does not pay for Anthropic." } else { "API keys only" };
    for (arguments, expected) in [
        (&["run", "--provider", "anthropic", "--auth", "chatgpt", "hello"][..], plan),
        (&["run", "--auth", "chatgpt", "--provider", "anthropic", "hello"], plan),
        (&["run", "--provider", "claude", "hello"], "--provider takes openai or anthropic"),
        (&["run", "--provider", CLAUDE_KEY, "hello"], "--provider takes openai or anthropic"),
        (&["serve", "--stdio", "--provider", "other"], "--provider takes openai or anthropic"),
        (&["run", "--provider", "anthropic", "--max-cost", "much", "hello"], "such as 0.50"),
    ] {
        let done = finish(&mut world.lemma(arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.contains(expected) && !done.stderr.contains("sk-"), "{}", done.stderr);
        assert!(!world.was_needed(), "{arguments:?}");
    }
    assert_eq!((world.connections(), world.accesses().len()), (connections, 0));
}

fn a_dollar_limit_reaches_every_request_of_a_key() {
    let world = with_everything();
    for (provider, path, tier, bound) in [
        ("openai", "/v1/responses", "default", "max_output_tokens"),
        ("anthropic", "/v1/messages", "standard_only", "max_tokens"),
    ] {
        let ask = |more: &[&str]| {
            let before = world.server().requests(path).len();
            let arguments = [&["run", "--provider", provider, "--auth", "api-key", "hello"][..], more].concat();
            let done = finish(&mut world.lemma(&arguments), b"");
            let bodies: Vec<Value> =
                world.server().requests(path).split_off(before).iter().map(|request| request.json()).collect();
            (done, bodies)
        };
        // Nobody asked for a limit, so nothing about the request changes.
        let (done, bodies) = ask(&[]);
        assert_eq!((done.code(), bodies.len()), (0, 1), "{}", done.stderr);
        assert!(bodies[0].get("service_tier").is_none(), "{}", bodies[0]);
        let (done, bodies) = ask(&["--max-cost", "2"]);
        assert_eq!((done.code(), bodies.len()), (0, 1), "{}", done.stderr);
        assert_eq!(bodies[0]["service_tier"], tier);
        let plenty = bodies[0][bound].as_u64().unwrap();
        // Less money buys less output, and what buys no useful answer sends nothing.
        let (done, bodies) = ask(&["--max-cost", "0.15"]);
        assert_eq!((done.code(), bodies.len()), (0, 1), "{}", done.stderr);
        assert!((4_096..plenty).contains(&bodies[0][bound].as_u64().unwrap()), "{} of {plenty}", bodies[0][bound]);
        let (done, bodies) = ask(&["--max-cost", "0.001"]);
        assert_eq!((done.code(), done.stdout.as_str(), bodies.len()), (1, "", 0), "{}", done.stderr);
        assert!(done.stderr.contains("Cost limit reached"), "{}", done.stderr);
        // Persist has a limit without anybody typing one.
        let (done, bodies) = ask(&["--persist"]);
        assert!(!bodies.is_empty() && bodies.iter().all(|body| body["service_tier"] == tier), "{}", done.stderr);
    }
}

fn between_two_keys_nobody_guesses() {
    let world = with_everything();
    // The last choice counts if it is what somebody asks for.
    world.choose("anthropic_api_key", |_| {});
    assert_eq!(finish(&mut world.lemma(&["run", "hello"]), b"").stdout, "Hello from Claude.\n");
    // This has always meant the key for OpenAI. A script that says so gets no other payer when somebody adds one.
    let old = &["run", "--auth", "api-key", "hello"];
    assert_eq!(finish(&mut world.lemma(old), b"").stdout, "Hello from the model.\n");
    if cfg!(feature = "chatgpt") {
        // Either OpenAI payer would do, and neither was the last choice.
        world.accesses();
        let before = world.server().received().len();
        let done = finish(&mut world.lemma(&["run", "--provider", "openai", "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
        assert!(done.stderr.contains("More than one account or key fits"), "{}", done.stderr);
        assert_eq!((world.server().received().len(), world.accesses().len()), (before, 0));
    }
    world.choose("chatgpt", |_| {});
    assert_eq!(finish(&mut world.lemma(old), b"").stdout, "Hello from the model.\n");
    let before = world.server().received().len();
    let done = finish(&mut world.lemma(&["run", "--provider", "openai", "hello"]), b"");
    if cfg!(feature = "chatgpt") {
        assert!(done.stderr.contains("Using ChatGPT plan"), "{}", done.stderr);
    } else {
        // The same settings mean the plan elsewhere. This build does not have it, and a key is no replacement.
        assert!(done.code() == 2 && done.stderr.contains("This build uses API keys only."), "{}", done.stderr);
        assert_eq!(world.server().received().len(), before);
    }
    assert_eq!(
        finish(&mut world.lemma(&["run", "--provider", "anthropic", "hello"]), b"").stdout,
        "Hello from Claude.\n"
    );
    // One that was never set up is not replaced by one that was.
    let world = World::new(either);
    let done = finish(&mut world.lemma(&["run", "--provider", "anthropic", "hello"]), b"");
    assert_eq!((done.code(), world.server().requests("/v1/responses").len()), (2, 0));
    assert!(done.stderr.contains("No model is connected for this yet"), "{}", done.stderr);
}

fn a_one_shot_says_what_its_model_does_not_offer() {
    let world = with_everything();
    let run = |arguments: &[&str]| {
        let done =
            finish(&mut world.lemma(&[&["run", "--provider", "anthropic"], arguments, &["hello"]].concat()), b"");
        (done.code(), done.stderr)
    };
    world.choose("anthropic_api_key", |settings| {
        settings.anthropic_api_key = Some(claude("claude-new-1", "Claude New 1", Some("max")));
    });
    let (code, stderr) = run(&[]);
    assert!(code == 2 && stderr.contains("This effort is not known to be available for this model"), "{stderr}");
    world.choose("anthropic_api_key", |settings| {
        settings.anthropic_api_key = Some(claude("claude-new-1", "Claude New 1", None));
    });
    let (code, stderr) = run(&["--persist"]);
    assert!(code == 2 && stderr.contains("Persist needs a model that is known to use tools"), "{stderr}");
    assert_eq!(asked_claude(&world).len(), 0);
    // For an ordinary question nobody has to know any of that.
    assert_eq!(run(&[]).0, 0);
    // A limit in dollars that nobody can keep is not promised, and nobody has to find that out alone.
    let mut able = claude("claude-new-1", "Claude New 1", None);
    able.traits = Some(lemma::provider::Traits { tools: true, context: Some(200_000), ..Default::default() });
    world.choose("anthropic_api_key", |settings| settings.anthropic_api_key = Some(able));
    let (code, stderr) = run(&["--persist", "--max-requests", "1"]);
    assert!(code == 1 && stderr.contains("so there is no limit in dollars"), "{stderr}");
    let body = asked_claude(&world)[0].json();
    assert!(body.get("output_config").is_none() && body.get("thinking").is_none(), "{body}");
}

const HELLO: &str = r#"{"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}"#;

/// A host program that wants this provider, or says nothing about it.
fn desk(world: &World, provider: Option<&str>) -> Host {
    let mut arguments = vec!["serve", "--stdio", "--profile", "exposition"];
    arguments.extend(provider.into_iter().flat_map(|provider| ["--provider", provider]));
    Host::start(&mut world.lemma(&arguments))
}

fn call(host: &mut Host, mut command: Value) -> Value {
    command["v"] = 1.into();
    host.send(&command.to_string());
    loop {
        let event = host.event();
        if event.get("id") == command.get("id") {
            return event;
        }
    }
}

fn a_host_names_its_provider_once() {
    let world = with_everything();
    world.save("host-exposition/anthropic", HOST_CLAUDE_KEY);
    world.save("host-exposition/openai", OTHER_KEY);
    world.accesses();
    for (number, is_durable) in [false, true].into_iter().enumerate() {
        let mut host = desk(&world, Some("anthropic"));
        if is_durable {
            let ready = call(&mut host, serde_json::from_str(HELLO).unwrap());
            assert_eq!((&ready["provider"], &ready["durable"]), (&json!("anthropic"), &json!(true)), "{ready}");
        } else {
            host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
            assert_eq!(
                host.line(),
                READY.replace(r#""capabilities""#, r#""provider":"anthropic","capabilities""#),
                "the new field has moved something else"
            );
        }
        for auth in ["chatgpt", "anthropic", "cli"] {
            host.send(&start("s1", Some(auth)));
            assert_eq!(host.event()["code"], "auth_not_allowed", "{auth}");
        }
        host.send(&start("s2", Some("api_key")));
        let events = host.until("finished");
        assert_eq!(
            (text(&events), &events.last().unwrap()["reason"]),
            ("Hello from Claude.".into(), &json!("answered"))
        );
        let output = json!(events).to_string() + &shut_down(host);
        assert!(!output.contains("sk-") && !output.contains("Bearer"), "{output}");
        let questions = asked_claude(&world);
        assert_eq!(questions.len(), number + 1);
        assert_eq!(questions[number].header("authorization"), format!("Bearer {HOST_CLAUDE_KEY}"));
        assert_eq!(questions[number].json()["model"], "claude-opus-5-6");
    }
    let accesses = world.accesses();
    assert!(accesses.iter().all(|access| access.ends_with(" host-exposition/anthropic")), "{accesses:?}");
    assert_eq!(world.server().requests("/v1/responses").len(), 0);
    // Whoever says nothing gets what there was before, to the letter.
    for provider in [None, Some("openai")] {
        let mut host = desk(&world, provider);
        host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
        assert_eq!(host.line() == READY, provider.is_none());
        host.send(&start("s1", None));
        assert_eq!(text(&host.until("finished")), "Hello from the model.");
        shut_down(host);
    }
}

fn a_host_without_a_key_for_its_provider_gets_no_other() {
    let world = with_everything();
    world.save("host-exposition/openai", OTHER_KEY);
    world.save("host-other/anthropic", HOST_CLAUDE_KEY);
    world.accesses();
    let connections = world.connections();
    for hello in [r#"{"v":1,"op":"hello","id":"h1"}"#, HELLO] {
        let mut host = desk(&world, Some("anthropic"));
        call(&mut host, serde_json::from_str(hello).unwrap());
        for (auth, code) in [(None, "api_key_required"), (Some("chatgpt"), "auth_not_allowed")] {
            host.send(&start("s1", auth));
            assert_eq!(host.line(), error("s1", code));
        }
        shut_down(host);
    }
    let accesses = world.accesses();
    assert!(accesses.iter().all(|access| access == "read host-exposition/anthropic"), "{accesses:?}");
    assert_eq!(world.connections(), connections);
}

fn conversations_stay_with_their_provider() {
    let world = with_everything();
    world.save("host-exposition/anthropic", HOST_CLAUDE_KEY);
    world.save("host-exposition/openai", OTHER_KEY);
    let ask = |provider: &str, id: &str, conversation: Option<&Value>| {
        let mut host = desk(&world, Some(provider));
        host.send(HELLO);
        host.event();
        let mut start = json!({"op": "start", "id": id, "prompt": format!("a question for {provider}")});
        if let Some(conversation) = conversation {
            start["conversation"] = conversation.clone();
        }
        let accepted = call(&mut host, start);
        if accepted["event"] == "accepted" {
            host.until("finished");
        }
        shut_down(host);
        accepted
    };
    let (ours, theirs) = (ask("anthropic", "s1", None), ask("openai", "s2", None));
    let before = world.server().received().len();
    for (provider, own, other, submission) in [("anthropic", &ours, &theirs, "s2"), ("openai", &theirs, &ours, "s1")] {
        let mut host = desk(&world, Some(provider));
        host.send(HELLO);
        host.event();
        let list = call(&mut host, json!({"op": "list", "id": "l1"}));
        assert_eq!(list["conversations"].as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list["conversations"][0]["id"], own["conversation"]);
        for command in [
            json!({"op": "history", "id": "x1", "conversation": other["conversation"]}),
            json!({"op": "usage", "id": "x2", "conversation": other["conversation"]}),
            json!({"op": "start", "id": "x3", "conversation": other["conversation"], "prompt": "hello"}),
            json!({"op": "start", "id": "x9", "conversation": other["conversation"], "prompt": "hello", "payer": list["payer"]}),
            json!({"op": "stop", "id": "x10", "run": other["run"]}),
            json!({"op": "queue", "id": "x4", "conversation": other["conversation"], "prompt": "hello"}),
            json!({"op": "attach", "id": "x5", "run": other["run"]}),
            json!({"op": "resume", "id": "x6", "run": other["run"]}),
            json!({"op": "status", "id": "x7", "run": other["run"]}),
            json!({"op": "start", "id": submission, "prompt": format!("a question for {provider}")}),
        ] {
            let reply = call(&mut host, command.clone());
            assert_eq!((&reply["event"], &reply["code"]), (&json!("error"), &json!("payer_changed")), "{command}");
        }
        shut_down(host);
    }
    assert_eq!(world.server().received().len(), before);
    // Each goes on with its own, and with nothing else.
    ask("anthropic", "s3", Some(&ours["conversation"]));
    let body = asked_claude(&world).last().unwrap().json();
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    assert!(!body.to_string().contains("openai"), "{body}");
}

fn trouble_with_one_provider_never_reaches_the_other() {
    let world = with_everything();
    for (question, expected) in [
        ("limit", "HTTP 429, request req_01"),
        ("overloaded", "HTTP 529, request req_01"),
        ("no credit", "HTTP 402, request req_01"),
        ("elsewhere", "HTTP 307"),
    ] {
        for persist in [&[][..], &["--persist"]] {
            let before = world.server().received().len();
            let arguments = [&["run", "--provider", "anthropic"], persist, &[question]].concat();
            let done = finish(&mut world.lemma(&arguments), b"");
            assert_eq!((done.code(), done.stdout.as_str()), (1, ""), "{question}: {}", done.stderr);
            assert!(done.stderr.contains(expected) && !done.stderr.contains("SECRET"), "{question}: {}", done.stderr);
            assert!(!done.stderr.contains("OpenAI") && !done.stderr.contains("ChatGPT"), "{}", done.stderr);
            assert_eq!(world.server().received().len(), before + 1, "{question}");
        }
    }
    assert_eq!(world.server().requests("/v1/responses").len(), 0);
    assert!(world.accesses().iter().all(|access| access == "read cli/anthropic"));
}
