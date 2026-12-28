//! What a server says about a failure can quote a key or a question, so none of it is repeated anywhere. Every such text
//! here contains a short word of its own kind. A failed check tells where one was found and how often, and nothing else.

#[cfg(windows)]
use super::dialogs::{Desk, holds, input, user};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    nothing_a_model_service_says_about_a_failure_is_repeated,
    #[cfg(feature = "chatgpt")]
    nothing_the_sign_in_service_says_about_a_failure_is_repeated,
    #[cfg(windows)]
    a_terminal_shows_none_of_it,
];

/// They look as harmless as any code. In this order they stand for a code, a message, a parameter, the name of a request
/// and everything else.
const MARKS: [&str; 5] = ["zanzibar", "marmalade", "periwinkle", "tangerine", "quokka"];
const MARK: &str = MARKS[0];
const MESSAGE: &str = MARKS[1];
const PARAMETER: &str = MARKS[2];
const NAME: &str = MARKS[3];
const OTHER: &str = MARKS[4];

fn unmarked(case: &str, channel: &str, content: &str) {
    let content = content.to_lowercase();
    let count: usize = MARKS.iter().map(|mark| content.matches(mark).count()).sum();
    assert!(count == 0, "{case}: {count} times in {channel}");
}

/// Everything that is on disk, and everything that was sent.
fn unmarked_remains(world: &World) {
    let mut directories = vec![world.scratch.path().to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                let content = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                unmarked("afterwards", "a file", &(content + &path.to_string_lossy()));
            }
        }
    }
    for request in world.server().received() {
        unmarked("afterwards", "a request", &format!("{request:?}"));
    }
}

/// Fails in the way that the last message asks for.
fn talkative(request: &Received, reply: &mut Reply) {
    if request.path != "/v1/responses" {
        return model(request, reply);
    }
    let body = request.json();
    let last = body["input"].as_array().unwrap().iter().rfind(|item| item["role"] == "user").unwrap();
    let error = |code: &str| {
        json!({"message": format!("Bad key {MESSAGE}-1"), "code": code, "param": format!("{PARAMETER}.x"),
            "type": format!("{OTHER}_type")})
    };
    let mut refuse = |status, body: Value| {
        let headers = [("x-request-id", "req_tangerine"), ("retry-after", OTHER), ("x-error", OTHER)];
        reply.full(status, &headers, &body.to_string());
    };
    let fail = |reply: &mut Reply, event: Value| {
        reply.stream_as(NAME);
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Half an"}));
        reply.event(&event);
        reply.end();
    };
    match last["content"].as_str().unwrap() {
        "refused" => refuse(400, json!({"error": error(MARK)})),
        "rejected" => refuse(401, json!({"error": error(MARK)})),
        "forbidden" => refuse(403, json!({"detail": MARK})),
        "no credit" => refuse(429, json!({"error": error("insufficient_quota")})),
        "a new limit" => refuse(429, json!({"error": error("subscription_sharing_zanzibar")})),
        "nested" => refuse(500, json!({"response": {"error": error("zanzibar-1")}, "error": MARK})),
        "a page" => reply.full(502, &[("x-request-id", NAME)], "<html>quokka</html>"),
        "failed" => fail(reply, json!({"type": "response.failed", "response": {"error": error(MARK)}})),
        "failed late" => {
            fail(
                reply,
                json!({"type": "response.failed", "response": {"error": error("zanzibar_usage_limit_exceeded")}}),
            );
        }
        "an error" => fail(reply, json!({"type": "error", "code": MARK, "message": MESSAGE, "param": PARAMETER})),
        "incomplete" => {
            fail(reply, json!({"type": "response.incomplete", "response": {"incomplete_details": {"reason": MARK}}}));
        }
        "unreadable" => {
            reply.stream_as(NAME);
            reply.chunk(b"data: zanzibar\n\n");
            reply.end();
        }
        "dropped" => {
            reply.stream_as(NAME);
            reply.chunk(b"event: zanzibar\n: zanzibar\ndata: {\"type\":\"zanzibar\"}\n\n");
            reply.hang_up();
        }
        "stuck" => {
            reply.stream_as(NAME);
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Half an"}));
            reply.closed_by_client();
        }
        _ => {
            reply.stream_as(NAME);
            let item = message("All good.");
            reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": item}));
            reply.event(&json!({"type": "response.completed", "response": {"error": null}}));
            reply.end();
        }
    }
}

fn nothing_a_model_service_says_about_a_failure_is_repeated() {
    let world = World::new(talkative);
    world.save("host-exposition/openai", OTHER_KEY);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.hello();
    for (number, (case, reason, code, detail)) in [
        ("refused", "failed", Some("http_400"), Some("HTTP 400")),
        ("rejected", "paused", Some("http_401"), Some("HTTP 401")),
        ("forbidden", "failed", Some("http_403"), Some("HTTP 403")),
        // What is known still has its name, and what only looks like a limit still pauses.
        ("no credit", "paused", Some("insufficient_quota"), Some("HTTP 429")),
        ("a new limit", "paused", Some("http_429"), Some("HTTP 429")),
        ("nested", "failed", Some("http_500"), Some("HTTP 500")),
        ("a page", "failed", Some("http_502"), Some("HTTP 502")),
        ("failed", "failed", Some("unknown"), Some("HTTP 200, response.failed with an unfamiliar code")),
        ("failed late", "paused", Some("unknown"), Some("HTTP 200, response.failed with an unfamiliar code")),
        ("an error", "failed", Some("unknown"), Some("HTTP 200, error with an unfamiliar code")),
        ("incomplete", "incomplete", Some("unknown"), Some("HTTP 200, response.incomplete with an unfamiliar code")),
        ("unreadable", "interrupted", Some("unreadable_response"), Some("HTTP 200")),
        ("dropped", "interrupted", Some("connection_lost"), Some("HTTP 200")),
        ("good", "answered", None, None),
        ("stuck", "stopped", None, None),
    ]
    .into_iter()
    .enumerate()
    {
        host.send(&json!({"v": 1, "op": "start", "id": case, "prompt": case}).to_string());
        if case == "stuck" {
            unmarked(case, "the host's events", &json!(host.until("text")).to_string());
            host.send(&json!({"v": 1, "op": "stop", "id": "stop", "run": format!("r{}", number + 1)}).to_string());
        }
        let events = host.until("finished");
        unmarked(case, "the host's events", &json!(events).to_string());
        let end = events.last().unwrap();
        let found = (end["reason"].as_str(), end["code"].as_str(), end["detail"].as_str());
        // What broke off also says when.
        let times = found.2.and_then(|found| found.strip_prefix(detail?)).unwrap_or_default();
        assert_eq!(times.starts_with(", ended after "), reason == "interrupted", "{case}");
        let found = (found.0, found.1, found.2.and_then(|found| found.strip_suffix(times)));
        assert!(found == (Some(reason), code, detail), "{case}: the run ended in another way");
        if case == "stuck" {
            continue;
        }
        for auth in if cfg!(feature = "chatgpt") { &["api-key", "chatgpt"][..] } else { &["api-key"] } {
            let before = world.questions().len();
            let done = finish(&mut world.lemma(&["run", "--auth", auth, case]), b"");
            unmarked(case, "standard output", &done.stdout);
            unmarked(case, "standard error", &done.stderr);
            assert_eq!(
                (done.code(), world.questions().len()),
                (i32::from(case != "good"), before + 1),
                "{case}, {auth}"
            );
        }
    }
    unmarked("all", "the host's standard error", &shut_down(host));
    unmarked_remains(&world);
}

#[cfg(feature = "chatgpt")]
fn nothing_the_sign_in_service_says_about_a_failure_is_repeated() {
    let world = World::new(talkative);
    world.choose("chatgpt", |_| {});
    let name = format!("cli/{}", settings::load(&world.home()).chatgpt.unwrap().account.unwrap());
    let mut expired: Value = serde_json::from_slice(&world.vault().read(&name).unwrap().unwrap()).unwrap();
    *expired.pointer_mut("/standing/signed_in/expires_at").unwrap() = 0.into();
    for (case, status, body, expected) in [
        (
            "a code",
            400,
            json!({"error": MARK, "error_description": MESSAGE}),
            "could not be renewed. Try again later. (HTTP 400)",
        ),
        ("an object", 403, json!({"error": {"code": MARK, "message": MESSAGE, "param": PARAMETER}}), "(HTTP 403)"),
        ("an outage", 503, json!(MARK), "(HTTP 503)"),
        ("nonsense", 200, json!({MARK: MARK}), "(broken_answer)"),
        ("another kind", 200, json!({"access_token": MARK, "token_type": MARK}), "(broken_answer)"),
        ("no client", 401, json!({"error": "invalid_client", "error_description": MESSAGE}), "no longer recognizes"),
        (
            "another person",
            200,
            json!({"access_token": MARK, "id_token": format!("{MARK}.{MARK}.{MARK}")}),
            "signed out",
        ),
        ("the end", 400, json!({"error": "invalid_grant", "error_description": MESSAGE}), "signed out of ChatGPT"),
    ] {
        world.save(&name, &expired.to_string());
        world.issuer.intercept(move |request, reply| {
            let is_renewal = request.path == TOKEN;
            if is_renewal {
                reply.full(status, &[("x-request-id", NAME)], &body.to_string());
            }
            is_renewal
        });
        let done = finish(&mut world.lemma(&["run", "hello"]), b"");
        unmarked(case, "standard output", &done.stdout);
        unmarked(case, "standard error", &done.stderr);
        assert!(done.code() != 0 && done.stderr.contains(expected), "{case}: it ended in another way");
        // The next case replaces what this one has left.
        unmarked_remains(&world);
    }
    assert_eq!(world.questions().len(), 0);
}

#[cfg(windows)]
fn a_terminal_shows_none_of_it() {
    let world = World::new(talkative);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("good");
    for case in ["refused", "failed", "no credit", "dropped"] {
        desk.enter(case);
        unmarked(case, "the terminal", &desk.terminal.text());
    }
    holds(&desk.enter("good again"), &["All good."]);
    let last = world.questions().pop().unwrap();
    assert_eq!(input(&last)[..2], [user("good"), message("All good.")]);

    #[cfg(feature = "chatgpt")]
    {
        desk.enter("/account");
        desk.enter("2");
        let back = world.issuer.authorize(&desk.agree(&world), &Person::new("bob"));
        visit(&back.replace("code=", "error=zanzibar&error_description=marmalade&x="));
        holds(&desk.ready(), &["ChatGPT reported an error."]);
        world.issuer.intercept(|request, reply| {
            let is_exchange = request.path == TOKEN;
            if is_exchange {
                reply.json(400, &json!({"error": MARK, "error_description": MESSAGE}));
            }
            is_exchange
        });
        desk.enter("2");
        let address = desk.agree(&world);
        unmarked("signing in", "the browser's address", &address);
        visit(&world.issuer.authorize(&address, &Person::new("bob")));
        holds(&desk.ready(), &["The request failed (HTTP 400)."]);
        unmarked("signing in", "the terminal", &desk.terminal.text());
    }
    drop(desk);
    unmarked_remains(&world);
}
