//! Host programs with a key of their own that keep conversations.

use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_host_keeps_conversations_for_its_own_key,
    a_replaced_host_key_opens_nothing,
    hosts_and_the_cli_have_nothing_in_common,
    a_host_request_that_left_is_not_repeated,
    a_host_with_another_key_sees_nothing_more,
];

const HELLO: &str = r#"{"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}"#;

struct Desk(Host);

impl Desk {
    fn open(world: &World, profile: &str) -> Self {
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", profile]));
        host.send(HELLO);
        let ready = host.event();
        assert_eq!((&ready["durable"], &ready["auth_methods"]), (&json!(true), &json!(["api_key"])), "{ready}");
        Self(host)
    }

    fn call(&mut self, command: Value) -> Value {
        let mut command = command;
        command["v"] = 1.into();
        self.0.send(&command.to_string());
        loop {
            let event = self.0.event();
            if event.get("id") == command.get("id") {
                return event;
            }
        }
    }

    /// Asks something and waits for the answer. Returns the run and its conversation.
    fn ask(&mut self, id: &str, prompt: &str, conversation: Option<&str>) -> (String, String) {
        let mut start = json!({"op": "start", "id": id, "prompt": prompt});
        if let Some(conversation) = conversation {
            start["conversation"] = conversation.into();
        }
        let accepted = self.call(start);
        assert_eq!((&accepted["event"], &accepted["auth"]), (&json!("accepted"), &json!("api_key")), "{accepted}");
        self.0.until("finished");
        (accepted["run"].as_str().unwrap().into(), accepted["conversation"].as_str().unwrap().into())
    }

    fn refusal(&mut self, command: Value) -> String {
        let reply = self.call(command);
        assert_eq!(reply["event"], "error", "{reply}");
        reply["code"].as_str().unwrap().into()
    }
}

/// Everything that somebody could try with a conversation and a run that they know about.
fn attempts(run: &str, conversation: &str) -> Vec<Value> {
    let mut attempts = vec![
        json!({"op": "history", "id": "x1", "conversation": conversation}),
        json!({"op": "usage", "id": "x2", "conversation": conversation}),
        json!({"op": "start", "id": "x3", "conversation": conversation, "prompt": "hello"}),
        json!({"op": "queue", "id": "x4", "conversation": conversation, "prompt": "hello"}),
        json!({"op": "list", "id": "x5", "before": conversation}),
        json!({"op": "steer", "id": "x6", "run": run, "prompt": "hello"}),
        json!({"op": "set_persist", "id": "x7", "run": run, "on": true}),
        json!({"op": "allow_background", "id": "x8", "run": run, "seconds": 60}),
        json!({"op": "attach", "id": "x9", "run": run, "after_seq": 1}),
    ];
    let acts = ["status", "usage", "attach", "resume", "pause", "stop", "revoke_background"];
    attempts.extend(acts.map(|op| json!({"op": op, "id": format!("y-{op}"), "run": run})));
    attempts
}

fn a_host_keeps_conversations_for_its_own_key() {
    let world = World::new(|_, reply| say(reply, "Hello from the model."));
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (_, conversation) = desk.ask("s1", "Let t be the class of x modulo x².", None);
    shut_down(desk.0);
    let connections = world.connections();
    let mut desk = Desk::open(&world, "exposition");
    let list = desk.call(json!({"op": "list", "id": "l1"}));
    assert_eq!(list["conversations"][0]["id"], json!(conversation));
    let history = desk.call(json!({"op": "history", "id": "h2", "conversation": conversation}));
    assert_eq!(text(history["events"].as_array().unwrap()), "Hello from the model.");
    assert_eq!(world.connections(), connections, "looking at a conversation has contacted somebody");
    desk.ask("s2", "What is t²?", Some(&conversation));
    shut_down(desk.0);
    let questions = world.questions();
    assert_eq!(questions.len(), 2);
    let body = questions[1].json();
    let input = &body["input"].as_array().unwrap()[1..];
    let user = |text: &str| json!({"role": "user", "content": text});
    let expected = [user("Let t be the class of x modulo x²."), message("Hello from the model."), user("What is t²?")];
    assert_eq!(input, expected);
    assert!(questions.iter().all(|question| question.header("authorization") == format!("Bearer {HOST_KEY}")));
    // The key got its identity, and nothing that belongs to the CLI was touched.
    assert!(world.accesses().iter().all(|access| access.ends_with(" host-exposition/openai")));
    let record: Value =
        serde_json::from_slice(&world.vault().read("host-exposition/openai").unwrap().unwrap()).unwrap();
    assert_eq!((record["key"].as_str(), record["id"].is_string()), (Some(HOST_KEY), true));
    // What is on the disk names nobody and could not pay for anything.
    let names = fs::read_dir(world.home().join("host-exposition")).unwrap().map(|entry| entry.unwrap().path());
    for path in names.filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("conversations.db")) {
        let content = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
        for secret in [HOST_KEY, "sk-", "Bearer"] {
            assert!(!content.contains(secret), "{}", path.display());
        }
    }
}

fn a_replaced_host_key_opens_nothing() {
    let world = World::new(|_, reply| say(reply, "A private answer."));
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (run, conversation) = desk.ask("s1", "a private question", None);
    shut_down(desk.0);
    let first = world.vault().read("host-exposition/openai").unwrap().unwrap();
    let again = json!({"op": "start", "id": "s1", "prompt": "a private question"});
    let named = |key: &str| json!({"id": "another", "key": key}).to_string();
    // Another key in the same place, and the same one after it was deleted.
    for record in [NEW_KEY.to_owned(), named(NEW_KEY), named(HOST_KEY), HOST_KEY.to_owned()] {
        world.save("host-exposition/openai", &record);
        let mut desk = Desk::open(&world, "exposition");
        assert_eq!(desk.call(json!({"op": "list", "id": "l1"}))["conversations"], json!([]));
        for attempt in attempts(&run, &conversation).into_iter().chain([again.clone()]) {
            assert_eq!(desk.refusal(attempt.clone()), "payer_changed", "{attempt}");
        }
        shut_down(desk.0);
    }
    world.forget("host-exposition/openai");
    let mut desk = Desk::open(&world, "exposition");
    for attempt in attempts(&run, &conversation).into_iter().chain([again.clone(), json!({"op": "list", "id": "l1"})]) {
        assert_eq!(desk.refusal(attempt.clone()), "api_key_required", "{attempt}");
    }
    // It was only closed. Whoever puts the first key back has everything again, and nothing was asked in between.
    support::vault::save(&world.vault(), "host-exposition/openai", &first);
    let again = desk.call(again);
    assert_eq!((&again["run"], &again["state"]), (&json!(run), &json!("finished")));
    assert_eq!(world.questions().len(), 1);
    // While this session goes on, somebody takes the key away. That is noticed at once.
    world.save("host-exposition/openai", NEW_KEY);
    assert_eq!(desk.refusal(json!({"op": "status", "id": "t1", "run": run})), "payer_changed");
    shut_down(desk.0);
}

fn hosts_and_the_cli_have_nothing_in_common() {
    let world = World::new(|_, reply| say(reply, "Hello from the model."));
    world.save("host-exposition/openai", HOST_KEY);
    // Even with the same key, another program is somebody else.
    world.save("host-other/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (run, conversation) = desk.ask("s1", "hello", None);
    shut_down(desk.0);
    let copied = world.vault().read("host-exposition/openai").unwrap().unwrap();
    support::vault::save(&world.vault(), "host-other/openai", &copied);
    world.accesses();
    let mut desk = Desk::open(&world, "other");
    assert_eq!(desk.call(json!({"op": "list", "id": "l1"}))["conversations"], json!([]));
    for attempt in attempts(&run, &conversation) {
        let code = desk.refusal(attempt.clone());
        assert!(["unknown_run", "unknown_conversation"].contains(&code.as_str()), "{attempt}: {code}");
    }
    // The CLI cannot be asked for anything either, and neither can the other way around.
    for auth in ["chatgpt", "cli"] {
        let start = json!({"op": "start", "id": "s2", "prompt": "hello", "auth": auth});
        assert_eq!(desk.refusal(start), "auth_not_allowed");
    }
    shut_down(desk.0);
    assert!(world.accesses().iter().all(|access| access.ends_with(" host-other/openai")));
    let done = finish(&mut world.lemma(&["history", &conversation]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (1, ""));
    assert_eq!(finish(&mut world.lemma(&["history"]), b"").stdout, "There are no saved conversations.\n");
    // Without a profile there is no place for conversations.
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio"]));
    host.send(HELLO);
    let ready = host.event();
    assert_eq!((&ready["durable"], &ready["code"]), (&json!(false), &json!("api_key_required")));
    host.send(&start("s1", None));
    assert_eq!(host.line(), error("s1", "api_key_required"));
    shut_down(host);
}

fn a_host_request_that_left_is_not_repeated() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && request.body.contains("hold") {
            held.hold();
        }
        say(reply, "Hello from the model.");
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let start = json!({"op": "start", "id": "s1", "prompt": "hold"});
    let accepted = desk.call(start.clone());
    gate.reached(1);
    // The endpoint has the request, and nobody is there for the answer.
    desk.0.child.kill().unwrap();
    drop(desk);
    gate.open();
    let mut desk = Desk::open(&world, "exposition");
    let again = desk.call(start);
    assert_eq!(
        (&again["run"], &again["state"], &again["reason"]),
        (&accepted["run"], &json!("finished"), &json!("interrupted"))
    );
    let usage = desk.call(json!({"op": "usage", "id": "u1", "run": accepted["run"]}));
    assert_eq!((&usage["requests"], &usage["unresolved"], &usage["auth"]), (&json!(1), &json!(1), &json!("api_key")));
    shut_down(desk.0);
    assert_eq!(world.questions().len(), 1);
}

fn a_host_with_another_key_sees_nothing_more() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            held.hold();
        }
        say(reply, "A private answer.");
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut first = Desk::open(&world, "exposition");
    let accepted = first.call(json!({"op": "start", "id": "s1", "prompt": "hello"}));
    gate.reached(1);
    let mut second = Desk::open(&world, "exposition");
    let attached = second.call(json!({"op": "attach", "id": "a1", "run": accepted["run"]}));
    assert_eq!(attached["state"], "active");
    assert_eq!(second.0.event()["event"], "accepted");
    let attached = second.call(json!({"op": "attach", "id": "a2", "run": accepted["run"], "after_seq": 1}));
    assert_eq!(attached["state"], "active");
    world.save("host-exposition/openai", NEW_KEY);
    gate.open();
    first.0.until("finished");
    let end = json!({"v": 1, "event": "error", "id": "a2", "code": "payer_changed", "retryable": false});
    assert_eq!(second.0.event(), end);
    shut_down(first.0);
    shut_down(second.0);
}
