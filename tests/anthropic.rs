//! The Anthropic adapter against a scripted server on this computer. The keys are made up.

mod support;
#[path = "anthropic/web.rs"]
mod web;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use lemma::anthropic::{Anthropic, list_models};
use lemma::cancel::Cancel;
use lemma::engine::{
    Control, Conversation, Event, Failure, Fate, Item, Job, Limits, Outcome, Provider, Request, Sample, Served, Show,
    run,
};
use lemma::http::Client;
use lemma::picture::{LEFT_OUT, Picture};
use lemma::provider::{Credential, EFFORTS, Listed, Traits, Vendor};
use lemma::turn::{Bound, Reason};
use lemma::web::Web;
use serde_json::{Value, json};
use support::PATIENCE;
use support::dialect::{Dialect, RING, Ring, Turn};
use support::project::picture;
use support::server::{REQUEST_ID, Received, Reply, Server};
use zeroize::Zeroizing;

const KEY: &str = "sk-ant-synthetic";
/// What a real request is called here.
const TRACE: &str = "req_01AbCdEfGhIjKlMnOpQrStUv";
const SAYS: Dialect = Dialect::Messages;

struct Fixed;

impl Credential for Fixed {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(Zeroizing::new(KEY.into()))
    }
}

fn provider(server: &Server) -> Anthropic {
    Anthropic {
        client: Arc::new(Client::new(false)),
        api: format!("{}/v1", server.url()),
        model: "claude-test".into(),
        traits: Traits {
            efforts: vec!["low".into()],
            adaptive: true,
            context: Some(1_000_000),
            output: Some(128_000),
            tools: true,
            web: None,
            images: Some(true),
        },
        effort: Some("low"),
        instructions: "Be brief.",
        workspace: None,
        tariff: None,
        credential: Box::new(Fixed),
    }
}

fn ask(provider: &mut dyn Provider, conversation: &mut Conversation, control: &Control) -> (Outcome, String) {
    let mut shown = String::new();
    let job = Job { provider, checker: None, control, journal: None };
    let outcome = run(conversation, "Hello".into(), job, &mut |event| {
        if let Event::Text(text) = event {
            shown.push_str(text);
        }
    });
    (outcome, shown)
}

fn plain() -> Control {
    Control::new(false, Limits::standard(false))
}

fn once(server: &Server) -> (Outcome, String) {
    ask(&mut provider(server), &mut Conversation::default(), &plain())
}

/// What one request brings, without anybody who decides what it means.
fn sample(server: &Server) -> (Result<Sample, Failure>, String) {
    let (items, mut shown) = ([Item::User("Hello".into())], String::new());
    let request =
        Request { items: &items, deadline: None, output: None, only_words: false, is_native: false, web: Web::Off };
    let sample = provider(server).sample(&request, &Cancel::default(), &mut |show| {
        if let Show::Text(text) = show {
            shown.push_str(text);
        }
    });
    (sample, shown)
}

/// A server that always sends these events.
fn sending(events: Vec<Value>) -> Server {
    Server::start(move |_, reply| SAYS.send(reply, &events))
}

/// A server that looks at every request before it sends the events for it. The first request is number 1.
fn answering(events: impl Fn(u32) -> Vec<Value> + Send + Sync + 'static) -> Server {
    let count = AtomicU32::new(0);
    Server::start(move |request, reply| {
        let number = count.fetch_add(1, Ordering::SeqCst) + 1;
        match SAYS.flaw(request) {
            None => SAYS.send(reply, &events(number)),
            Some(flaw) => reply.full(400, &[], &flaw),
        }
    })
}

fn begin(index: usize, block: Value) -> Value {
    json!({"type": "content_block_start", "index": index, "content_block": block})
}

fn delta(index: usize, delta: Value) -> Value {
    json!({"type": "content_block_delta", "index": index, "delta": delta})
}

fn text(piece: &str) -> Value {
    delta(0, json!({"type": "text_delta", "text": piece}))
}

fn end(index: usize) -> Value {
    json!({"type": "content_block_stop", "index": index})
}

/// A whole response around these blocks.
fn whole(blocks: Vec<Value>, stop: &str) -> Vec<Value> {
    let usage = json!({"input_tokens": 10, "output_tokens": 1});
    let start = json!({"type": "message_start", "message": {"model": "claude-test-1", "usage": usage}});
    let change = json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"output_tokens": 5}});
    [vec![start], blocks, vec![change, json!({"type": "message_stop"})]].concat()
}

fn said(words: &str) -> Vec<Value> {
    vec![begin(0, json!({"type": "text", "text": ""})), text(words), end(0)]
}

fn call(index: usize, id: &str, pieces: &[&str]) -> Vec<Value> {
    let mut events = vec![begin(index, json!({"type": "tool_use", "id": id, "name": "f", "input": {}}))];
    events.extend(pieces.iter().map(|piece| delta(index, json!({"type": "input_json_delta", "partial_json": piece}))));
    events.push(end(index));
    events
}

#[test]
fn a_follow_up_carries_the_whole_conversation_over_one_connection() {
    let answer = |turn: u32| format!("Antwort {turn}: ∀x ∈ ℚ, 𝔭 ⊂ A.");
    let server = answering(move |turn| whole(said(&answer(turn)), "end_turn"));
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    for turn in 1..=2 {
        let (outcome, shown) = ask(&mut provider, &mut conversation, &plain());
        assert_eq!((outcome.reason, outcome.requests), (Reason::Answered, 1), "{outcome:?}");
        assert_eq!((outcome.answer, shown), (answer(turn), answer(turn)));
    }
    let requests = server.requests("/v1/messages");
    assert_eq!((requests.len(), server.received().len(), server.connections()), (2, 2, 1));
    let user = json!({"role": "user", "content": [{"type": "text", "text": "Hello"}]});
    let said = json!({"role": "assistant", "content": [{"type": "text", "text": answer(1)}]});
    // A greeting offers no tools, and says nothing about anything that is off.
    let mut expected = json!({
        "model": "claude-test", "max_tokens": 64_000, "stream": true, "system": "Be brief.",
        "thinking": {"type": "adaptive"}, "output_config": {"effort": "low"}, "messages": [user],
    });
    assert_eq!(requests[0].json(), expected);
    expected["messages"] = json!([user, said, user]);
    assert_eq!(requests[1].json(), expected);
    for request in requests {
        assert_eq!((request.method.as_str(), request.header("content-type")), ("POST", "application/json"));
        assert_eq!(request.header("authorization"), format!("Bearer {KEY}"));
        assert_eq!(request.header("anthropic-version"), "2026-10-21");
        for other in ["x-api-key", "anthropic-beta", "anthropic-workspace-id"] {
            assert!(!request.headers.contains_key(other), "{other}");
        }
        assert!(!format!("{}{}", request.path, request.body).contains("sk-ant"));
    }
}

#[test]
fn a_request_says_only_what_its_model_understands() {
    let server = sending(whole(said("Hi."), "end_turn"));
    let cases = [
        (Traits::default(), None, 32_000, None),
        (Traits { output: Some(4096), ..Traits::default() }, None, 4096, None),
        (Traits { output: Some(64_001), adaptive: true, ..Traits::default() }, None, 64_000, Some("adaptive")),
        (Traits::default(), Some("max"), 32_000, None),
    ];
    for (number, (traits, effort, tokens, thinking)) in cases.into_iter().enumerate() {
        let workspace = Some("wrkspc_1".to_owned());
        let mut provider = Anthropic { traits, effort, workspace, ..provider(&server) };
        ask(&mut provider, &mut Conversation::default(), &plain());
        let request = &server.received()[number];
        let body = request.json();
        let word = |path: &str| body.pointer(path).and_then(Value::as_str);
        assert_eq!((&body["max_tokens"], word("/thinking/type")), (&json!(tokens), thinking));
        assert_eq!(word("/output_config/effort"), effort);
        assert_eq!(request.header("anthropic-workspace-id"), "wrkspc_1");
        // However hard it thinks, that turns on nothing else.
        assert!(body.get("tools").is_none());
    }
}

#[test]
fn a_rejected_request_is_never_repeated() {
    let error = |kind: &str| json!({"type": "error", "error": {"type": kind, "message": "SECRET"}});
    let mut spend = error("rate_limit_error");
    spend["error"]["details"] = json!({"error_code": "enforced_spend_limit_reached"});
    let says = |words: &str| json!({"error": {"type": "invalid_request_error", "message": words}});
    let cases = [
        (400, error("invalid_request_error"), Reason::Failed, "invalid_request_error"),
        (400, says("SECRET: prompt is too long: 9 tokens"), Reason::Failed, "context_length_exceeded"),
        (400, says("SECRET anthropic-workspace-id header"), Reason::Paused, "workspace_required"),
        (400, says("SECRET reached your API usage limits: 9"), Reason::Paused, "enforced_spend_limit_reached"),
        (401, error("authentication_error"), Reason::Paused, "authentication_error"),
        (401, json!({}), Reason::Paused, "http_401"),
        (402, error("billing_error"), Reason::Paused, "billing_error"),
        (403, error("permission_error"), Reason::Paused, "permission_error"),
        (404, error("not_found_error"), Reason::Failed, "not_found_error"),
        (413, error("request_too_large"), Reason::Failed, "request_too_large"),
        // It does not have to be the provider itself that says so.
        (413, json!("SECRET"), Reason::Failed, "request_too_large"),
        (429, error("rate_limit_error"), Reason::Paused, "rate_limit_error"),
        (429, spend, Reason::Paused, "enforced_spend_limit_reached"),
        (500, error("api_error"), Reason::Failed, "api_error"),
        (504, error("timeout_error"), Reason::Failed, "timeout_error"),
        (529, error("overloaded_error"), Reason::Paused, "overloaded_error"),
        (529, error("Bad key sk-1"), Reason::Paused, "http_529"),
        (307, json!({}), Reason::Failed, "http_307"),
    ];
    for (status, body, reason, code) in cases {
        let answer = body.to_string();
        let server = Server::start(move |_, reply| {
            reply.full(status, &[("request-id", TRACE), ("retry-after", "20"), ("location", "/elsewhere")], &answer);
        });
        let (outcome, shown) = once(&server);
        assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)), "{status} {body}");
        assert_eq!(outcome.detail, Some(format!("HTTP {status}, request {TRACE}, retry after 20 s")));
        assert!(!format!("{outcome:?}{shown}").contains("SECRET"));
        assert_eq!(server.received().len(), 1, "{status} {body}");
        let is_refusal = (400..500).contains(&status);
        let expected = if is_refusal { Fate::Rejected } else { Fate::Unknown };
        assert_eq!(sample(&server).0.unwrap_err().fate, expected, "{status}");
    }
}

#[test]
fn only_the_last_event_makes_a_response_complete() {
    let good = whole(said("half an answer"), "end_turn");
    let cut = |count: usize| good[..count].to_vec();
    let with = |place: usize, event: Value| {
        let mut events = good.clone();
        events.insert(place, event);
        events
    };
    let failure = |kind: &str| {
        let error = json!({"type": "error", "error": {"type": kind, "message": "SECRET"}});
        [cut(4), vec![error]].concat()
    };
    let lost = (Reason::Interrupted, "stream_ended");
    let odd = (Reason::Interrupted, "unreadable_response");
    let strange = (Reason::Failed, "unsupported_content");
    let arguments = json!({"type": "input_json_delta", "partial_json": "{}"});
    let remote = json!({"type": "server_tool_use", "id": "s1", "name": "web_search"});
    let cases = [
        ("no end of the block", cut(3), lost),
        ("no stop reason", cut(4), lost),
        ("no last event", cut(5), lost),
        ("overloaded", failure("overloaded_error"), (Reason::Paused, "overloaded_error")),
        ("an error nobody knows", failure("sk-ant-new"), (Reason::Failed, "unknown")),
        ("a second beginning", with(1, good[0].clone()), odd),
        ("a block before the beginning", good[1..].to_vec(), odd),
        ("a block twice", with(2, good[1].clone()), odd),
        ("a block out of turn", with(1, begin(1, json!({"type": "text", "text": ""}))), odd),
        ("a piece of no block", with(1, text("x")), odd),
        ("a piece after the end", with(4, text("x")), odd),
        ("an end twice", with(4, end(0)), odd),
        ("a piece of something else", with(3, delta(0, arguments)), odd),
        ("an open block", [cut(3), good[4..].to_vec()].concat(), odd),
        ("no reason to stop", [cut(4), vec![good[5].clone()]].concat(), odd),
        ("a new kind of block", with(4, begin(1, json!({"type": "remote_action"}))), strange),
        ("a tool that nobody has offered", with(4, begin(1, remote)), strange),
    ];
    for (name, events, (reason, code)) in cases {
        let server = sending(events);
        let (outcome, shown) = once(&server);
        assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)), "{name}");
        assert!(outcome.answer.is_empty() && !format!("{outcome:?}{shown}").contains("SECRET"), "{name}");
        let detail = outcome.detail.unwrap();
        let times = detail.strip_prefix(&format!("HTTP 200, request {REQUEST_ID}")).unwrap();
        assert_eq!(times.starts_with(", ended after "), reason == Reason::Interrupted, "{name}: {detail}");
        assert_eq!(server.received().len(), 1, "{name}");
    }
    // What is new and changes nothing is left alone, and so is everything after the end.
    let mut events = with(1, json!({"type": "ping"}));
    events.insert(2, json!({"type": "something_new", "index": 7}));
    events.insert(5, delta(0, json!({"type": "citations_delta", "citation": {}})));
    events.push(text("too late"));
    let (outcome, shown) = once(&sending(events));
    assert_eq!((outcome.reason, outcome.answer), (Reason::Answered, shown.clone()));
    assert_eq!(shown, "half an answer");
}

#[test]
fn a_stream_may_break_anywhere() {
    let words = "∀x: \"𝔭\"\r\n\\ ⊂ A";
    let pieces = ["{\"s\":\"a\\", "\"\\\\ ℚ\"", ",\"n\":[1,{}]}"];
    let events = whole([said(words), call(1, "c1", &pieces)].concat(), "tool_use");
    let written = |event: &Value| format!("event: {}\ndata: {event}\n\n", event["type"].as_str().unwrap());
    let stream: String = events.iter().map(written).collect();
    for stream in [stream.clone(), stream.replace('\n', "\r\n")] {
        for size in [1, 2, 3, 7, 64, 1 << 20] {
            let bytes = stream.clone().into_bytes();
            let server = Server::start(move |_, reply| {
                reply.stream();
                bytes.chunks(size).for_each(|chunk| reply.chunk(chunk));
                reply.end();
            });
            let (sample, shown) = sample(&server);
            let calls = sample.unwrap().calls;
            assert_eq!((shown.as_str(), calls.len(), &calls[0].arguments), (words, 1, &pieces.concat()), "{size}");
            let arguments: Value = serde_json::from_str(&calls[0].arguments).unwrap();
            assert_eq!(arguments, json!({"s": "a\"\\ ℚ", "n": [1, {}]}));
        }
    }
}

#[test]
fn a_call_needs_whole_arguments() {
    for (pieces, expected) in [
        // A tool that takes nothing.
        (&[][..], Some("{}")),
        (&["", ""], Some("{}")),
        (&["{", "}"], Some("{}")),
        (&["", "{\"a\":1}"], Some("{\"a\":1}")),
        (&["{\"a\":"], None),
        (&["{}", "{}"], None),
        (&["[1]"], None),
        (&["1"], None),
    ] {
        let (sample, _) = sample(&sending(whole(call(0, "c1", pieces), "tool_use")));
        let arguments = sample.map(|sample| sample.calls[0].arguments.clone()).map_err(|failure| failure.code);
        assert_eq!(arguments, expected.map(str::to_owned).ok_or("unreadable_response".into()), "{pieces:?}");
    }
    // Two calls cannot have one name, because their results could not be told apart.
    let twice = [call(0, "c1", &[]), call(1, "c1", &[])].concat();
    assert_eq!(sample(&sending(whole(twice, "tool_use"))).0.unwrap_err().code, "unreadable_response");
    // The end of a block and even the end of the message mean nothing unless the reason is the right one.
    for stop in ["end_turn", "stop_sequence", "something_new"] {
        let failure = sample(&sending(whole(call(0, "c1", &[]), stop))).0.unwrap_err();
        assert_eq!((failure.reason, &*failure.code), (Reason::Failed, "unexpected_stop"), "{stop}");
    }
    assert_eq!(sample(&sending(whole(said("Hm."), "tool_use"))).0.unwrap_err().code, "unexpected_stop");
}

#[test]
fn arguments_have_a_limited_size() {
    const CALL: usize = 1 << 20;
    let calls = |count: usize, extra: usize| {
        // Two pieces that fill a call exactly, or with some bytes more.
        let filler = "x".repeat(CALL - 8 + extra);
        let (first, second) = filler.split_at(CALL / 2);
        let pieces = [&*format!("{{\"a\":\"{first}"), &*format!("{second}\"}}")];
        let blocks = (0..count).flat_map(|index| call(index, &format!("c{index}"), &pieces)).collect();
        sample(&sending(whole(blocks, "tool_use"))).0.map(|sample| sample.calls.len()).map_err(|failure| failure.code)
    };
    assert_eq!((calls(1, 0), calls(1, 1)), (Ok(1), Err("response_too_large".into())));
    assert_eq!((calls(4, 0), calls(5, 0)), (Ok(4), Err("response_too_large".into())));
}

#[test]
fn every_way_to_stop_has_a_meaning() {
    for (stop, reason, code) in [
        ("max_tokens", Reason::Incomplete, "max_output_tokens"),
        ("model_context_window_exceeded", Reason::Incomplete, "context_length_exceeded"),
        ("pause_turn", Reason::Incomplete, "unexpected_pause"),
        ("refusal", Reason::Refused, "refusal"),
        ("schema_enforcement_failed", Reason::Failed, "schema_enforcement_failed"),
        ("stop_sequence", Reason::Failed, "unexpected_stop"),
        ("something_new", Reason::Failed, "unexpected_stop"),
    ] {
        for persist in [false, true] {
            // There is a call, which must not happen.
            let blocks = [said("Some."), call(1, "c1", &[])].concat();
            let server = sending(whole(blocks, stop));
            let control = Control::new(persist, Limits::standard(persist));
            let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &control);
            assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)), "{stop} {persist}");
            assert_eq!((outcome.checks, server.received().len()), (0, 1), "{stop} {persist}");
        }
        // Whatever has stopped it, the numbers are there.
        let usage = match sample(&sending(whole(said("Some."), stop))).0 {
            Ok(sample) => sample.usage,
            Err(failure) => failure.usage.filter(|_| failure.fate == Fate::Ended).map(|usage| *usage),
        };
        assert_eq!(usage.map(|usage| (usage.input, usage.output)), Some((10, 5)), "{stop}");
    }
    // A block that never ended does not hide why the response did.
    for (stop, reason, code) in [
        ("max_tokens", Reason::Incomplete, "max_output_tokens"),
        ("refusal", Reason::Refused, "refusal"),
        ("tool_use", Reason::Interrupted, "unreadable_response"),
    ] {
        let mut events = whole(call(0, "c1", &["{"]), stop);
        events.remove(3);
        let (outcome, _) = once(&sending(events));
        assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)), "{stop}");
    }
    for blocks in [vec![], said(""), said("\n\n")] {
        let (outcome, _) = once(&sending(whole(blocks, "end_turn")));
        assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Incomplete, Some("empty_response")));
    }
}

#[test]
fn a_refusal_leaves_nothing_behind_that_goes_back() {
    let server = answering(|_| whole(said("I will not"), "refusal"));
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    for _ in 0..2 {
        let (outcome, _) = ask(&mut provider, &mut conversation, &plain());
        assert_eq!(outcome.reason, Reason::Refused, "{outcome:?}");
    }
    assert!(!server.received()[1].body.contains("I will not"));
    // The question stays, so the next one has to say that nobody is to answer it any more.
    let job = Job { provider: &mut provider, checker: None, control: &plain(), journal: None };
    run(&mut conversation, "Something else".into(), job, &mut |_| {});
    let turns = server.received()[2].json()["messages"].clone();
    let texts: Vec<_> = turns[0]["content"].as_array().unwrap().iter().map(|block| block["text"].clone()).collect();
    assert_eq!((turns.as_array().unwrap().len(), texts.len()), (1, 3), "{turns}");
    assert!(texts[1].as_str().unwrap().contains("ended early") && texts[2] == "Something else", "{turns}");
}

/// Anthropic writes such texts between calls, but does not take them back.
#[test]
fn a_blank_text_does_not_go_back() {
    let server = answering(|number| match number {
        1 => whole([said("\n\n"), call(1, "c1", &[])].concat(), "tool_use"),
        _ => whole(said("Done."), "end_turn"),
    });
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &plain());
    assert_eq!((outcome.reason, outcome.requests), (Reason::Answered, 2));
    let said = server.received()[1].json()["messages"][1]["content"].clone();
    assert_eq!(said, json!([{"type": "tool_use", "id": "c1", "name": "f", "input": {}}]));
}

/// Two calls in one answer, and the results in the other order.
#[test]
fn results_follow_their_calls_in_order_whenever_they_arrive() {
    let server = answering(|number| match number {
        1 => whole([call(0, "a", &["{}"]), call(1, "b", &["{}"])].concat(), "tool_use"),
        _ => whole(said("Done."), "end_turn"),
    });
    let first = sample(&server).0.unwrap();
    let result = |call: &str| Item::Result {
        call: call.into(),
        output: format!("of {call}"),
        failed: call == "b",
        picture: None,
    };
    let mut items = vec![Item::User("Hello".into()), Item::Model(first.replay), result("b"), result("a")];
    items.push(Item::Guidance("More.".into()));
    let mut provider = provider(&server);
    let mut again = |items: &[Item]| {
        let request =
            Request { items, deadline: None, output: None, only_words: false, is_native: false, web: Web::Off };
        provider.sample(&request, &Cancel::default(), &mut |_| {}).map(|sample| sample.text)
    };
    assert_eq!(again(&items), Ok("Done.".into()));
    let expected = json!({"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "a", "content": "of a"},
        {"type": "tool_result", "tool_use_id": "b", "content": "of b", "is_error": true},
        {"type": "text", "text": "More."},
    ]});
    assert_eq!(server.requests("/v1/messages")[1].json()["messages"][2], expected);
    // One that is missing, that nobody has asked for or that comes twice does not even leave.
    for strange in [vec![result("a")], vec![result("a"), result("b"), result("c")], vec![result("a"), result("a")]] {
        items.truncate(2);
        items.extend(strange);
        assert_eq!(again(&items).unwrap_err().code, "unmatched_result");
    }
    assert_eq!(server.received().len(), 2);
}

#[test]
fn a_picture_stands_next_to_the_words_of_its_result() {
    let server = answering(|number| match number {
        1 => whole(call(0, "a", &["{}"]), "tool_use"),
        _ => whole(said("Done."), "end_turn"),
    });
    let first = sample(&server).0.unwrap();
    let image = picture(30, 20, "");
    let picture = Some(Arc::new(Picture::read(&image, 30, 20).unwrap()));
    let result = Item::Result { call: "a".into(), output: "page 1".into(), failed: false, picture };
    let items = [Item::User("Hello".into()), Item::Model(first.replay), result];
    for (images, second) in [
        (
            Some(true),
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": image["data"]}}),
        ),
        (Some(false), json!({"type": "text", "text": LEFT_OUT})),
        (None, json!({"type": "text", "text": LEFT_OUT})),
    ] {
        let mut provider = provider(&server);
        provider.traits.images = images;
        let request =
            Request { items: &items, deadline: None, output: None, only_words: false, is_native: false, web: Web::Off };
        provider.sample(&request, &Cancel::default(), &mut |_| {}).unwrap();
        let expected = json!([{"type": "tool_result", "tool_use_id": "a", "content": [
            {"type": "text", "text": "page 1"}, second]}]);
        assert_eq!(server.requests("/v1/messages").last().unwrap().json()["messages"][2]["content"], expected);
    }
}

#[test]
fn thoughts_go_back_as_they_came_and_nowhere_else() {
    let thought = |index, words: &str, signature: &str| {
        vec![
            begin(index, json!({"type": "thinking", "thinking": "", "signature": ""})),
            delta(index, json!({"type": "thinking_delta", "thinking": words})),
            delta(index, json!({"type": "signature_delta", "signature": signature})),
            end(index),
        ]
    };
    let hidden = json!({"type": "redacted_thinking", "data": "PRIVATE+/=", "new": {"b": 1, "a": 2}});
    let blocks = [
        thought(0, "", "U0lH/+="),
        vec![begin(1, hidden.clone()), end(1)],
        thought(2, "PRIVATE \t ℚ", "sig2"),
        vec![begin(3, json!({"type": "text", "text": "Wait, "})), end(3)],
        call(4, "toolu_first", &["{\"a\":", " 1 , \"b\":0}"]),
    ]
    .concat();
    let first = whole(blocks, "tool_use");
    let server = answering(move |number| if number == 1 { first.clone() } else { SAYS.events(&RING[1]) });
    let mut shown = String::new();
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    let (control, ring) = (plain(), Ring::default());
    let job = Job { provider: &mut provider, checker: Some(&ring), control: &control, journal: None };
    let outcome = run(&mut conversation, "Hello".into(), job, &mut |event| {
        if let Event::Text(text) = event {
            shown.push_str(text);
        }
    });
    assert_eq!(outcome.requests, 2, "{outcome:?}");
    assert!(shown.starts_with("Wait, ") && !format!("{shown}{outcome:?}").contains("PRIVATE"), "{shown}");
    let second = server.received().remove(1);
    assert_eq!(
        second.json()["messages"][1],
        json!({"role": "assistant", "content": [
            {"type": "thinking", "thinking": "", "signature": "U0lH/+="},
            hidden,
            {"type": "thinking", "thinking": "PRIVATE \t ℚ", "signature": "sig2"},
            {"type": "text", "text": "Wait, "},
            {"type": "tool_use", "id": "toolu_first", "name": "f", "input": {"a": 1, "b": 0}},
        ]})
    );
    // Not even the spaces between its fields change.
    assert!(second.body.contains(r#""input":{"a": 1 , "b":0}"#), "{}", second.body);
    assert!(!second.body.contains("lemma_prefix"), "a private note was sent");
}

/// Anthropic refuses thoughts from under other instructions or tools. A conversation goes on without them.
#[test]
fn thoughts_stay_away_once_the_tools_change() {
    let server = answering(|number| {
        let thought = json!({"type": "thinking", "thinking": format!("thought {number}"), "signature": "sig"});
        let answer = json!({"type": "text", "text": "Not yet."});
        whole(vec![begin(0, thought), end(0), begin(1, answer), end(1)], "end_turn")
    });
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    ask(&mut provider, &mut conversation, &plain());
    // Persist offers a report from here on, and its second attempt still does.
    ask(&mut provider, &mut conversation, &Control::new(true, Limits { requests: Some(2), time: None, cost: None }));
    // Another version of Lemma has something else to say.
    provider.instructions = "Be very brief.";
    ask(&mut provider, &mut conversation, &plain());
    let requests = server.received();
    let thoughts = |request: &Received| -> Vec<u32> {
        (1..=4).filter(|number| request.body.contains(&format!("thought {number}"))).collect()
    };
    let thoughts: Vec<_> = requests.iter().map(thoughts).collect();
    assert_eq!(thoughts, [vec![], vec![], vec![2], vec![]]);
    // Everything that was said is still there.
    assert_eq!(requests[3].body.matches("Not yet.").count(), 3);
}

#[test]
fn what_a_response_has_used_counts_once() {
    let stream = |first: &Value, later: &[Value]| {
        let start = json!({"type": "message_start", "message": {"usage": first}});
        let change =
            |usage: &Value| json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": usage});
        let last = json!({"type": "message_stop"});
        sending([vec![start], said("Hi."), later.iter().map(change).collect(), vec![last]].concat())
    };
    let used = |first: &Value, later: &[Value]| {
        let usage = sample(&stream(first, later)).0.unwrap().usage;
        usage.map(|usage| (usage.input, usage.cached, usage.written, usage.output, usage.reasoning))
    };
    let first = json!({"input_tokens": 80, "cache_read_input_tokens": 1024, "cache_creation_input_tokens": 2048,
        "cache_creation": {"ephemeral_5m_input_tokens": 1536, "ephemeral_1h_input_tokens": 512}, "output_tokens": 1});
    let all = Some((3152, Some(1024), Some(2048), 11, None));
    assert_eq!(used(&first, &[json!({"output_tokens": 6}), json!({"output_tokens": 11})]), all);
    // Later numbers count from the beginning as well. A field that is missing or null keeps its value.
    let later = json!({"input_tokens": 80, "cache_read_input_tokens": null, "output_tokens": 11});
    assert_eq!(used(&first, &[later]), all);
    let details = json!({"output_tokens": 11, "output_tokens_details": {"thinking_tokens": 4}});
    assert_eq!(used(&first, &[details]), Some((3152, Some(1024), Some(2048), 11, Some(4))));
    // Nobody has said anything about a cache.
    let short = json!({"input_tokens": 7, "output_tokens": 1});
    assert_eq!(used(&short, &[json!({"output_tokens": 2})]), Some((7, None, None, 2, None)));
    // Whoever has only counted before anything was written has not counted.
    assert_eq!(used(&short, &[json!({})]), None);
    assert_eq!(sample(&stream(&short, &[])).0.unwrap_err().usage, None);
    // What a request costs depends on how and where it was served.
    let served = |extra: Value| {
        let mut first = first.clone();
        first.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        sample(&stream(&first, &[json!({"output_tokens": 6})])).0.unwrap().usage.unwrap().served
    };
    for (extra, how) in [
        (json!({}), Served::Usual),
        (json!({"service_tier": "standard", "inference_geo": "global"}), Served::Usual),
        (json!({"inference_geo": "not_available"}), Served::Usual),
        (json!({"service_tier": "standard", "inference_geo": "us"}), Served::Regional),
        (json!({"inference_geo": "elsewhere"}), Served::Otherwise),
        (json!({"service_tier": "priority"}), Served::Otherwise),
        (json!({"service_tier": "batch", "inference_geo": "us"}), Served::Otherwise),
    ] {
        assert_eq!(served(extra.clone()), how, "{extra}");
    }
    // What is missing or makes no sense is not none.
    let many = json!({"input_tokens": 1, "cache_read_input_tokens": "many"});
    for (first, later) in [
        (&json!({}), json!({"output_tokens": 11})),
        (&json!({"input_tokens": 1}), json!({})),
        (&first, json!({"output_tokens": -1})),
        (&first, json!({"output_tokens": 1.5})),
        (&first, json!({"output_tokens": u64::MAX})),
        (&many, json!({"output_tokens": 11})),
    ] {
        assert_eq!(used(first, std::slice::from_ref(&later)), None, "{first} {later}");
    }
}

#[test]
fn stop_and_the_deadline_end_a_response_at_once() {
    for is_stopped in [true, false] {
        let ((told, waiting), (left, gone)) = (channel(), channel());
        let server = Server::start(move |_, reply: &mut Reply| {
            reply.stream();
            whole(said("half"), "end_turn")[..3].iter().for_each(|event| reply.event(event));
            told.send(()).unwrap();
            left.send(reply.closed_by_client()).unwrap();
        });
        let time = Some(Duration::from_millis(if is_stopped { 60_000 } else { 500 }));
        let control = Arc::new(Control::new(true, Limits { time, ..Limits::standard(true) }));
        let stopper = control.clone();
        let stopping = std::thread::spawn(move || {
            waiting.recv_timeout(PATIENCE).unwrap();
            if is_stopped {
                stopper.stop();
            }
        });
        let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &control);
        stopping.join().unwrap();
        let expected = if is_stopped { Reason::Stopped } else { Reason::Limit(Bound::Time) };
        assert_eq!((outcome.reason, server.received().len()), (expected, 1));
        assert!(gone.recv_timeout(PATIENCE).unwrap(), "the connection is still open");
    }
}

#[test]
fn a_turn_without_words_or_calls_is_no_answer() {
    let (outcome, _) = once(&sending(SAYS.events(&Turn::default())));
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Incomplete, Some("empty_response")));
}

/// Whether words are the answer depends on what is called next to them. Either way it is known how many there were.
#[test]
fn words_next_to_a_call_are_counted() {
    const TEXT: &[&str] = &["Let me", " check."];
    let turns = [
        (Turn { text: TEXT, calls: &[("c1", "check", &["{}"])], ..Turn::default() }, "", 13),
        (Turn { text: TEXT, calls: &[("c1", "note", &["{}"])], ..Turn::default() }, "Let me check.", 0),
        (Turn { text: TEXT, calls: &[("c1", "report", &["{}"])], ..Turn::default() }, "Let me check.", 0),
    ];
    for (turn, text, remarks) in turns {
        let sample = sample(&sending(SAYS.events(&turn))).0.unwrap();
        assert_eq!((sample.text.as_str(), sample.remarks), (text, remarks), "{:?}", turn.calls);
    }
}

fn listed(server: &Server, workspace: Option<&str>) -> Result<Vec<Listed>, Failure> {
    let mut key = Zeroizing::new(KEY.to_owned());
    list_models(&Client::new(false), &format!("{}/v1", server.url()), workspace, &mut key, &Cancel::default())
}

fn described(id: &str, capabilities: Value) -> Value {
    json!({"type": "model", "id": id, "display_name": format!("The {id}"), "lifecycle": "active",
        "max_input_tokens": 1_000_000, "max_tokens": 128_000, "capabilities": capabilities})
}

#[test]
fn a_model_list_comes_in_pages() {
    let supported = |is: bool| json!({"supported": is});
    let all = json!({"effort": {"supported": true, "low": supported(true), "medium": supported(true),
        "high": supported(true), "xhigh": null, "max": supported(false)},
        "thinking": {"supported": true, "types": {"adaptive": supported(true)}}});
    let without = json!({"effort": {"supported": false, "low": supported(true)}, "thinking": null});
    let mut retired = described("claude-old", all.clone());
    retired["lifecycle"] = "retired".into();
    let mut unlimited = described("claude-opus-5-6", Value::Null);
    unlimited["max_tokens"] = 0.into();
    unlimited["max_input_tokens"] = Value::Null;
    let first = json!([described("claude-a", all), retired, described("bad\u{1b}[2J", Value::Null)]);
    let second = json!([described("claude-b", without), described("claude-c", Value::Null), unlimited]);
    let server = Server::start(move |request, reply| match request.path.as_str() {
        "/v1/models?limit=100" => reply.json(200, &json!({"data": first, "has_more": true, "last_id": "claude-old"})),
        "/v1/models?limit=100&after_id=claude-old" => reply.json(200, &json!({"data": second, "has_more": false})),
        _ => reply.full(404, &[], ""),
    });
    let list = listed(&server, None).unwrap();
    let ids: Vec<_> = list.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["claude-a", "claude-b", "claude-c", "claude-opus-5-6"]);
    assert_eq!(list[0].name.as_deref(), Some("The claude-a"));
    let traits: Vec<_> = list.into_iter().map(|model| model.traits.unwrap()).collect();
    let efforts = ["low", "medium", "high"].map(str::to_owned).to_vec();
    assert_eq!(
        traits[0],
        Traits {
            efforts,
            adaptive: true,
            context: Some(1_000_000),
            output: Some(128_000),
            tools: true,
            web: None,
            images: None
        }
    );
    assert_eq!(
        traits[1],
        Traits {
            efforts: vec![],
            adaptive: false,
            context: Some(1_000_000),
            output: Some(128_000),
            tools: true,
            web: None,
            images: None
        }
    );
    // The list says nothing about these. One is in the documentation, and nobody guesses about the other.
    assert_eq!(traits[2], Traits { context: Some(1_000_000), output: Some(128_000), ..Traits::default() });
    let known = Vendor::Anthropic.facts().traits;
    assert_eq!((&traits[3], traits[3].efforts.len()), (&known("claude-opus-5-6"), EFFORTS.len()));
    // A name that only looks like a known one is not known.
    assert_eq!(known("claude-opus-5-6-new"), Traits::default());
    for request in server.received() {
        assert_eq!((request.method.as_str(), request.header("authorization")), ("GET", &*format!("Bearer {KEY}")));
        assert_eq!(request.header("anthropic-version"), "2026-10-21");
    }
}

#[test]
fn a_model_list_that_never_ends_is_given_up() {
    let page = |last: Value| json!({"data": [], "has_more": true, "last_id": last});
    for (last, requests) in [(json!("claude-a"), 2), (Value::Null, 1), (json!("a&b=c"), 1)] {
        let body = page(last);
        let answer = body.clone();
        let server = Server::start(move |_, reply| reply.json(200, &answer));
        assert_eq!(listed(&server, None).unwrap_err().code, "broken_answer", "{body}");
        assert_eq!(server.received().len(), requests, "{body}");
    }
    // There is a limit to the number of pages, and to the size of all of them together.
    for (size, requests) in [(1, 20), (1 << 20, 4)] {
        let number = AtomicU32::new(0);
        let server = Server::start(move |_, reply| {
            let mut page = page(format!("m{}", number.fetch_add(1, Ordering::SeqCst)).into());
            page["more"] = "x".repeat(size).into();
            reply.json(200, &page);
        });
        assert_eq!(listed(&server, None).unwrap_err().code, "broken_answer");
        assert_eq!(server.received().len(), requests);
    }
}

#[test]
fn a_model_list_that_is_refused_says_why() {
    for (status, kind, workspace, code) in [
        (401, "authentication_error", None, "authentication_error"),
        (403, "permission_error", None, "permission_error"),
        (429, "rate_limit_error", None, "rate_limit_error"),
        (529, "overloaded_error", None, "overloaded_error"),
        // Nothing else can be wrong with a request that has nothing but a key.
        (400, "invalid_request_error", None, "workspace_required"),
        (400, "invalid_request_error", Some("wrkspc_1"), "invalid_request_error"),
        // Unless it says so itself.
        (400, "billing_error", None, "billing_error"),
        (307, "x", None, "http_307"),
    ] {
        let body = json!({"error": {"type": kind, "message": "SECRET"}}).to_string();
        let server = Server::start(move |_, reply| {
            reply.full(status, &[("location", "/elsewhere"), ("request-id", TRACE)], &body);
        });
        let failure = listed(&server, workspace).unwrap_err();
        assert_eq!(failure.code, code, "{status}");
        assert!(!format!("{failure:?}").contains("SECRET"));
        let requests = server.received();
        assert_eq!((requests.len(), requests[0].header("anthropic-workspace-id")), (1, workspace.unwrap_or_default()));
    }
    let nothing = Server::start(|_, reply| reply.json(200, &json!({"data": [], "has_more": false})));
    assert_eq!(listed(&nothing, None), Ok(vec![]));
}
