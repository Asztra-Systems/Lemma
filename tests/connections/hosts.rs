//! Host programs with a key of their own that keep conversations.

use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_host_keeps_conversations_for_its_own_key,
    another_key_shows_everything_and_pays_for_nothing,
    another_key_goes_on_once_somebody_names_it,
    somebody_agrees_to_one_key_and_no_other,
    what_one_key_owes_is_nothing_for_the_next,
    a_question_that_failed_can_go_on_with_another_key,
    hosts_and_the_cli_have_nothing_in_common,
    a_host_request_that_left_is_not_repeated,
    whoever_watches_goes_on_when_the_key_changes,
];

const HELLO: &str = r#"{"v":1,"op":"hello","id":"h1","capabilities":["durable","attach","history","usage"]}"#;

pub struct Desk(pub Host);

impl Desk {
    pub fn open(world: &World, profile: &str) -> Self {
        Self::greet(world, profile, HELLO).0
    }

    /// The second one is what Lemma says to this greeting.
    pub fn greet(world: &World, profile: &str, hello: &str) -> (Self, Value) {
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", profile]));
        host.send(hello);
        let ready = host.event();
        assert_eq!((&ready["durable"], &ready["auth_methods"]), (&json!(true), &json!(["api_key"])), "{ready}");
        (Self(host), ready)
    }

    pub fn call(&mut self, command: Value) -> Value {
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
    pub fn ask(&mut self, id: &str, prompt: &str, conversation: Option<&str>) -> (String, String) {
        let mut start = json!({"op": "start", "id": id, "prompt": prompt});
        if let Some(conversation) = conversation {
            start["conversation"] = conversation.into();
        }
        let accepted = self.call(start);
        assert_eq!((&accepted["event"], &accepted["auth"]), (&json!("accepted"), &json!("api_key")), "{accepted}");
        self.end(&accepted["run"]);
        (accepted["run"].as_str().unwrap().into(), accepted["conversation"].as_str().unwrap().into())
    }

    /// Waits until this run has ended or waits for somebody.
    pub fn end(&mut self, run: &Value) -> Value {
        loop {
            let event = self.0.event();
            if event["run"] == *run && matches!(event["event"].as_str(), Some("finished" | "paused")) {
                return event;
            }
        }
    }

    /// Who would pay for something new.
    fn payer(&mut self) -> Option<String> {
        self.call(json!({"op": "list", "id": "who", "limit": 1}))["payer"].as_str().map(str::to_owned)
    }

    pub fn refusal(&mut self, command: Value) -> String {
        let reply = self.call(command);
        assert_eq!(reply["event"], "error", "{reply}");
        reply["code"].as_str().unwrap().into()
    }
}

/// Everything that lets somebody look at a conversation and a run that they know about, or that holds something back.
fn looks(run: &str, conversation: &str) -> Vec<Value> {
    let mut looks = vec![
        json!({"op": "history", "id": "x1", "conversation": conversation}),
        json!({"op": "usage", "id": "x2", "conversation": conversation}),
        json!({"op": "list", "id": "x5", "before": conversation}),
        json!({"op": "attach", "id": "x9", "run": run, "after_seq": 1}),
    ];
    let acts = ["status", "usage", "attach", "pause", "stop", "revoke_background"];
    looks.extend(acts.map(|op| json!({"op": op, "id": format!("y-{op}"), "run": run})));
    looks
}

/// Everything that could cost something, now or later.
fn spends(run: &str, conversation: &str) -> Vec<Value> {
    vec![
        json!({"op": "start", "id": "x3", "conversation": conversation, "prompt": "hello"}),
        json!({"op": "queue", "id": "x4", "conversation": conversation, "prompt": "hello"}),
        json!({"op": "steer", "id": "x6", "run": run, "prompt": "hello"}),
        json!({"op": "set_persist", "id": "x7", "run": run, "on": true}),
        json!({"op": "allow_background", "id": "x8", "run": run, "seconds": 60}),
        json!({"op": "resume", "id": "y-resume", "run": run}),
    ]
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

fn another_key_shows_everything_and_pays_for_nothing() {
    let world = World::new(|_, reply| say(reply, "A private answer."));
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (run, conversation) = desk.ask("s1", "a private question", None);
    let first = desk.payer().unwrap();
    shut_down(desk.0);
    let record = world.vault().read("host-exposition/openai").unwrap().unwrap();
    let again = json!({"op": "start", "id": "s1", "prompt": "a private question"});
    let named = |key: &str| json!({"id": "another", "key": key}).to_string();
    let connections = world.connections();
    let everything_is_there = |desk: &mut Desk| {
        let list = desk.call(json!({"op": "list", "id": "l1"}));
        assert_eq!(
            (&list["conversations"][0]["id"], &list["conversations"][0]["payer"]),
            (&json!(conversation), &json!(first))
        );
        for look in looks(&run, &conversation).into_iter().chain([again.clone()]) {
            let reply = desk.call(look.clone());
            assert_ne!(reply["event"], "error", "{look}: {reply}");
        }
        let history = desk.call(json!({"op": "history", "id": "h2", "conversation": conversation}));
        assert_eq!(text(history["events"].as_array().unwrap()), "A private answer.");
        assert_eq!(desk.call(json!({"op": "status", "id": "t1", "run": run}))["payer"], json!(first));
    };
    // Another key in the same place, and the same one after it was deleted.
    for record in [NEW_KEY.to_owned(), named(NEW_KEY), named(HOST_KEY), HOST_KEY.to_owned()] {
        world.save("host-exposition/openai", &record);
        let mut desk = Desk::open(&world, "exposition");
        assert_ne!(desk.payer().unwrap(), first);
        everything_is_there(&mut desk);
        for spend in spends(&run, &conversation) {
            assert_eq!(desk.refusal(spend.clone()), "payer_changed", "{spend}");
        }
        shut_down(desk.0);
    }
    // Without any key it is still there to be read.
    world.forget("host-exposition/openai");
    world.accesses();
    let mut desk = Desk::open(&world, "exposition");
    assert_eq!(desk.payer(), None);
    everything_is_there(&mut desk);
    for spend in spends(&run, &conversation).into_iter().chain([json!({"op": "start", "id": "s9", "prompt": "hello"})])
    {
        assert_eq!(desk.refusal(spend.clone()), "api_key_required", "{spend}");
    }
    assert!(world.accesses().iter().all(|access| access.ends_with(" host-exposition/openai")));
    assert_eq!((world.questions().len(), world.connections()), (1, connections), "looking at it has cost something");
    // Whoever puts the first key back goes on as before.
    support::vault::save(&world.vault(), "host-exposition/openai", &record);
    assert_eq!(desk.payer().unwrap(), first);
    desk.ask("s2", "And then?", Some(&conversation));
    // While this session goes on, somebody takes the key away. That is noticed at once.
    world.save("host-exposition/openai", NEW_KEY);
    assert_eq!(desk.refusal(spends(&run, &conversation).remove(0)), "payer_changed");
    shut_down(desk.0);
    assert_eq!(world.questions().len(), 2);
}

/// An answer after thoughts that only the account that has paid for them can use.
fn think(reply: &mut Reply, seal: &str, text: &str) {
    reply.stream();
    let thought = json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": seal});
    for (place, item) in [thought, message(text)].into_iter().enumerate() {
        reply.event(&json!({"type": "response.output_item.done", "output_index": place, "item": item}));
    }
    reply.event(&json!({"type": "response.completed", "response": {"status": "completed"}}));
    reply.end();
}

fn another_key_goes_on_once_somebody_names_it() {
    let world = World::new(|request, reply| {
        let is_first = request.header("authorization") == format!("Bearer {HOST_KEY}");
        think(reply, if is_first { "sealed-for-one" } else { "sealed-for-two" }, "Hello from the model.");
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (old, conversation) = desk.ask("s1", "Let t be the class of x modulo x².", None);
    desk.ask("s2", "What is t²?", Some(&conversation));
    let first = desk.payer().unwrap();
    assert!(world.questions()[1].body.contains("sealed-for-one"));
    let usage = json!({"op": "usage", "id": "u1", "run": old});
    let before = desk.call(usage.clone());
    // One that never begins costs nobody anything.
    let held = desk.call(json!({"op": "queue", "id": "q1", "conversation": conversation, "prompt": "Never mind."}));
    assert_eq!(desk.call(json!({"op": "stop", "id": "q2", "run": held["run"]}))["state"], "finished");
    // An earlier version has not said who has paid for a run.
    let look = rusqlite::Connection::open(world.home().join("host-exposition/conversations.db")).unwrap();
    assert_eq!(look.execute("UPDATE run SET work = json_remove(work, '$.payer') WHERE key < 3", []).unwrap(), 2);

    world.save("host-exposition/openai", NEW_KEY);
    let second = desk.payer().unwrap();
    assert!(first != second && [&first, &second].iter().all(|payer| !payer.contains("synthetic")));
    let mut start = json!({"op": "start", "id": "s3", "prompt": "And t³?", "conversation": conversation});
    assert_eq!(desk.refusal(start.clone()), "payer_changed");
    start["payer"] = second.clone().into();
    let accepted = desk.call(start.clone());
    assert_eq!(accepted["event"], "accepted", "{accepted}");
    desk.end(&accepted["run"]);
    // Everything that was said is there, and nothing that only the other account can use.
    let sent = &world.questions()[2];
    assert_eq!(sent.header("authorization"), format!("Bearer {NEW_KEY}"));
    assert!(
        ["class of x", "What is t²?", "Hello from the model.", "And t³?"].iter().all(|text| sent.body.contains(text))
    );
    assert!(!sent.body.contains("sealed-for"), "{}", sent.body);
    // The one who was named goes on without another word, in this process and the next one.
    desk.ask("s4", "And t⁴?", Some(&conversation));
    shut_down(desk.0);
    let mut desk = Desk::open(&world, "exposition");
    desk.ask("s5", "And t⁵?", Some(&conversation));
    let last = world.questions().pop().unwrap().body;
    assert!(last.contains("sealed-for-two") && !last.contains("sealed-for-one"), "{last}");

    // Each has paid for what was asked in its name.
    let repeated = desk.call(start);
    assert_eq!((&repeated["run"], &repeated["state"]), (&accepted["run"], &json!("finished")));
    assert_eq!(desk.call(usage), before);
    let all = desk.call(json!({"op": "usage", "id": "u2", "conversation": conversation}));
    let share = |payer: &str, count: u32| json!({"payer": payer, "runs": count, "requests": count, "unresolved": 0});
    assert_eq!((&all["requests"], &all["payers"]), (&json!(5), &json!([share(&first, 2), share(&second, 3)])));
    let list = desk.call(json!({"op": "list", "id": "l1"}));
    assert_eq!((&list["payer"], &list["conversations"][0]["payer"]), (&json!(second), &json!(second)));
    // An earlier version only knows one payer for all of it. It must not go on with the first one.
    let payer: String = look.query_row("SELECT payer FROM conversation", [], |row| row.get(0)).unwrap();
    assert_eq!(payer, second);
    // It also leaves out what it does not know, and then the run is for whoever pays by now.
    assert_eq!(look.execute("UPDATE run SET work = json_remove(work, '$.payer') WHERE key = 6", []).unwrap(), 1);
    let still = desk.call(json!({"op": "usage", "id": "u3", "conversation": conversation}));
    assert_eq!(still["payers"], all["payers"]);
    drop(look);
    // The first one is somebody else by now.
    assert_eq!(desk.refusal(json!({"op": "resume", "id": "r1", "run": old})), "payer_changed");
    shut_down(desk.0);
    assert_eq!(world.questions().len(), 5);
}

fn somebody_agrees_to_one_key_and_no_other() {
    let world = World::new(|_, reply| say(reply, "Hello from the model."));
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let (_, conversation) = desk.ask("s1", "hello", None);
    let first = desk.payer().unwrap();
    world.save("host-exposition/openai", NEW_KEY);
    let second = desk.payer().unwrap();
    // Before their word arrives, another process saves a third one.
    world.save("host-exposition/openai", OTHER_KEY);
    for payer in [&second, &first, "", "another"] {
        for place in [Some(&conversation), None] {
            let start = json!({"op": "start", "id": "s2", "prompt": "Go on.", "payer": payer, "conversation": place});
            assert_eq!(desk.refusal(start), "payer_changed", "{payer:?} {place:?}");
        }
    }
    assert_eq!(world.questions().len(), 1);
    // This is about who pays from now on, so nothing else has room for it.
    let payer = desk.payer().unwrap();
    for op in ["queue", "resume", "history"] {
        let command = json!({"op": op, "id": "q1", "prompt": "hi", "conversation": conversation, "payer": payer});
        assert_eq!(desk.refusal(command), "invalid_request", "{op}");
    }
    let accepted =
        desk.call(json!({"op": "start", "id": "s2", "prompt": "Go on.", "payer": payer, "conversation": conversation}));
    assert_eq!(accepted["event"], "accepted", "{accepted}");
    desk.end(&accepted["run"]);
    shut_down(desk.0);
    assert_eq!(world.questions()[1].header("authorization"), format!("Bearer {OTHER_KEY}"));
}

fn what_one_key_owes_is_nothing_for_the_next() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && request.header("authorization") == format!("Bearer {HOST_KEY}") {
            held.hold();
        }
        say(reply, "Hello from the model.");
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let first = desk.payer().unwrap();
    let start = json!({"op": "start", "id": "s1", "prompt": "hold"});
    let accepted = desk.call(start.clone());
    gate.reached(1);
    // Nobody hears that it was accepted. The process ends, and then there is another key.
    desk.0.child.kill().unwrap();
    drop(desk);
    gate.open();
    world.save("host-exposition/openai", NEW_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let again = desk.call(start);
    assert_eq!((&again["run"], &again["reason"]), (&accepted["run"], &json!("interrupted")));
    let second = desk.payer().unwrap();
    let next = json!({"op": "start", "id": "s2", "prompt": "Once more.", "payer": second, "conversation": again["conversation"]});
    let next = desk.call(next);
    assert_eq!(desk.end(&next["run"])["reason"], "answered");
    let all = desk.call(json!({"op": "usage", "id": "u1", "conversation": again["conversation"]}));
    let share =
        |payer: &str, unresolved: u32| json!({"payer": payer, "runs": 1, "requests": 1, "unresolved": unresolved});
    assert_eq!((&all["unresolved"], &all["payers"]), (&json!(1), &json!([share(&first, 1), share(&second, 0)])));
    shut_down(desk.0);
    assert_eq!(world.questions().len(), 2);
}

/// There is no answer yet, so there is nothing that a new window could leave out.
fn a_question_that_failed_can_go_on_with_another_key() {
    let world = World::new(|request, reply| {
        if request.header("authorization") == format!("Bearer {HOST_KEY}") {
            return reply.json(401, &json!({"error": {"type": "invalid_request_error", "code": "invalid_api_key"}}));
        }
        say(reply, "Hello from the model.");
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = Desk::open(&world, "exposition");
    let accepted = desk.call(json!({"op": "start", "id": "s1", "prompt": "What is t²?"}));
    assert_ne!(desk.end(&accepted["run"])["reason"], "answered");
    world.save("host-exposition/openai", NEW_KEY);
    desk.call(json!({"op": "stop", "id": "x1", "run": accepted["run"]}));
    let payer = desk.payer().unwrap();
    let next = json!({"op": "start", "id": "s2", "prompt": "Again.", "payer": payer, "conversation": accepted["conversation"]});
    let next = desk.call(next);
    let end = desk.end(&next["run"]);
    assert_eq!(end["reason"], "answered", "{end}");
    shut_down(desk.0);
    let sent = world.questions().pop().unwrap();
    assert!(sent.body.contains("What is t²?") && sent.body.contains("Again."));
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
    for attempt in looks(&run, &conversation).into_iter().chain(spends(&run, &conversation)) {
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

fn whoever_watches_goes_on_when_the_key_changes() {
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
    let end = second.0.until("finished").pop().unwrap();
    assert_eq!((&end["reason"], &end["run"]), (&json!("answered"), &accepted["run"]));
    shut_down(first.0);
    shut_down(second.0);
}
