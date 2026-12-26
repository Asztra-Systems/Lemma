//! The OpenAI adapter against a scripted server on this computer. The tokens are made up.

mod support;

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::engine::{Control, Conversation, Event, Failure, Job, Limits, Outcome, Provider, run};
use lemma::http::Client;
use lemma::openai::{Credential, Listed, OpenAi, list_models};
use lemma::turn::{Bound, Reason};
use serde_json::{Value, json};
use support::PATIENCE;
use support::server::{Received, Reply, Server};
use zeroize::Zeroizing;

const TOKEN: &str = "synthetic-token";

fn token() -> Zeroizing<String> {
    Zeroizing::new(TOKEN.to_owned())
}

struct Fixed;

impl Credential for Fixed {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(Zeroizing::new(TOKEN.into()))
    }
}

fn provider(server: &Server) -> OpenAi {
    OpenAi {
        client: Arc::new(Client::new(false)),
        api: format!("{}/v1", server.url()),
        model: "gpt-test".into(),
        effort: Some("low"),
        instructions: "Be brief.",
        credential: Box::new(Fixed),
    }
}

fn ask(provider: &mut dyn Provider, conversation: &mut Conversation, control: &Control) -> (Outcome, String) {
    let mut shown = String::new();
    let job = Job { provider, checker: None, control };
    let outcome = run(conversation, "Hello".into(), job, &mut |event| {
        if let Event::Text(text) = event {
            shown.push_str(text);
        }
    });
    (outcome, shown)
}

fn once(server: &Server) -> (Outcome, String) {
    let control = Control::new(false, Limits::standard(false));
    ask(&mut provider(server), &mut Conversation::default(), &control)
}

fn message(text: &str) -> Value {
    json!({"type": "message", "id": "msg_1", "role": "assistant", "phase": "final_answer",
        "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

fn say(reply: &mut Reply, text: &str) {
    reply.stream();
    reply.event(&json!({"type": "response.created", "response": {"id": "resp_1"}}));
    reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": text}));
    reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": message(text)}));
    reply.event(&json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed"}}));
    reply.end();
}

#[test]
fn a_follow_up_carries_the_whole_conversation_over_one_connection() {
    let server = Server::start(|request: &Received, reply| {
        let turn = request.json()["input"].as_array().unwrap().len() / 2;
        say(reply, &format!("Answer {turn}"));
    });
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    for turn in 1..=3 {
        let control = Control::new(false, Limits::standard(false));
        let (outcome, shown) = ask(&mut provider, &mut conversation, &control);
        assert_eq!((outcome.reason, outcome.requests), (Reason::Answered, 1), "{outcome:?}");
        assert_eq!((outcome.answer, shown), (format!("Answer {turn}"), format!("Answer {turn}")));
    }
    let requests = server.requests("/v1/responses");
    assert_eq!((requests.len(), server.received().len(), server.connections()), (3, 3, 1));
    let user = json!({"role": "user", "content": "Hello"});
    let instructions = json!({"role": "developer", "content": "Be brief."});
    assert_eq!(
        requests[2].json(),
        json!({
            "model": "gpt-test", "store": false, "stream": true, "reasoning": {"effort": "low"},
            "input": [instructions, user, message("Answer 1"), user, message("Answer 2"), user],
        })
    );
    for request in requests {
        assert_eq!((request.method.as_str(), request.header("content-type")), ("POST", "application/json"));
        assert_eq!(request.header("authorization"), format!("Bearer {TOKEN}"));
    }
}

#[test]
fn a_rejected_request_is_never_repeated() {
    let error = |code: &str| json!({"error": {"code": code, "message": "SECRET", "type": "x", "param": null}});
    let limit = "subscription_sharing_usage_limit_exceeded";
    let unsupported = "subscription_sharing_unsupported_capability";
    let with_param = json!({"error": {"code": unsupported, "message": "SECRET", "param": "input[1].tools"}});
    let cases = [
        (429, error(limit), Reason::Paused, limit, ""),
        (429, json!({}), Reason::Paused, "http_429", ""),
        (429, error("credit_balance_exhausted"), Reason::Paused, "credit_balance_exhausted", ""),
        (401, error("invalid_api_key"), Reason::Paused, "invalid_api_key", ""),
        (401, json!({"detail": "SECRET"}), Reason::Paused, "http_401", ""),
        (403, json!({"detail": "SECRET"}), Reason::Paused, "http_403", ""),
        (
            503,
            error("subscription_sharing_usage_unavailable"),
            Reason::Paused,
            "subscription_sharing_usage_unavailable",
            "",
        ),
        (400, with_param, Reason::Failed, unsupported, ", parameter input[1].tools"),
        (404, error("model_not_found"), Reason::Failed, "model_not_found", ""),
        (500, error("Bad key sk-1"), Reason::Failed, "http_500", ""),
        (307, json!({}), Reason::Failed, "http_307", ""),
    ];
    for (status, body, reason, code, extra) in cases {
        let answer = body.to_string();
        let server = Server::start(move |_, reply| {
            reply.full(status, &[("x-request-id", "req_7"), ("retry-after", "20")], &answer);
        });
        let (outcome, shown) = once(&server);
        assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)), "{status} {body}");
        let detail = format!("HTTP {status}, request req_7{extra}, retry after 20 s");
        assert_eq!(outcome.detail, Some(detail), "{status} {body}");
        assert!(!format!("{outcome:?}{shown}").contains("SECRET"));
        assert_eq!(server.received().len(), 1, "{status} {body}");
    }
    // A proxy can answer with anything.
    let server = Server::start(|_, reply| reply.full(502, &[("x-request-id", "<b>")], "<html>Bad gateway</html>"));
    let (outcome, _) = once(&server);
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Failed, Some("http_502")));
    assert_eq!(outcome.detail.as_deref(), Some("HTTP 502"));
}

#[test]
fn only_the_last_event_makes_a_response_complete() {
    let partial = |reply: &mut Reply| {
        reply.stream();
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "half an ans"}));
    };
    let ended = Server::start(move |_, reply| {
        partial(reply);
        reply
            .event(&json!({"type": "response.output_item.done", "output_index": 0, "item": message("half an answer")}));
        reply.end();
    });
    let dropped = Server::start(move |_, reply| {
        partial(reply);
        reply.hang_up();
    });
    let cut = Server::start(move |_, reply| {
        partial(reply);
        reply.chunk(b"data: {\"type\":\"response.completed\",\"response\":{}}\n");
        reply.end();
    });
    let limited = Server::start(move |_, reply| {
        partial(reply);
        let error = json!({"code": "subscription_sharing_usage_limit_exceeded", "message": "SECRET"});
        reply.event(&json!({"type": "response.failed", "response": {"error": error}}));
        reply.end();
    });
    for (server, reason, code) in [
        (ended, Reason::Interrupted, "connection_lost"),
        (dropped, Reason::Interrupted, "connection_lost"),
        (cut, Reason::Interrupted, "connection_lost"),
        (limited, Reason::Paused, "subscription_sharing_usage_limit_exceeded"),
    ] {
        let (outcome, shown) = once(&server);
        assert_eq!((outcome.reason, outcome.code.as_deref()), (reason, Some(code)));
        assert_eq!((outcome.answer.as_str(), shown.as_str()), ("", "half an ans"));
        assert_eq!(outcome.detail.as_deref(), Some("HTTP 200, request req_stream"));
        assert_eq!(server.received().len(), 1);
    }
}

#[test]
fn a_response_has_a_limited_size() {
    let (told, sent) = channel();
    let server = Server::start(move |_, reply| {
        reply.stream();
        let event = format!("data: {{\"type\":\"new\",\"x\":\"{}\"}}\n\n", "x".repeat(1 << 20));
        let mut megabytes = 0;
        while !reply.failed() {
            reply.chunk(event.as_bytes());
            megabytes += 1;
        }
        told.send(megabytes).unwrap();
    });
    let (outcome, _) = once(&server);
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Interrupted, Some("response_too_large")));
    // Some of it was still on its way.
    assert!((64..100).contains(&sent.recv_timeout(PATIENCE).unwrap()));
}

#[test]
fn a_deadline_ends_a_silent_response() {
    let server = Server::start(|_, reply| {
        reply.stream();
        reply.closed_by_client();
    });
    let limits = Limits { time: Some(Duration::from_millis(80)), ..Limits::standard(false) };
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &Control::new(false, limits));
    assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Limit(Bound::Time), Some("time")));
}

#[test]
fn stop_ends_a_response_at_once() {
    let (told, waiting) = channel();
    let server = Server::start(move |_, reply| {
        reply.stream();
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "half"}));
        told.send(()).unwrap();
        reply.closed_by_client();
    });
    let control = Arc::new(Control::new(false, Limits::standard(false)));
    let stopper = control.clone();
    let stopping = std::thread::spawn(move || {
        waiting.recv_timeout(PATIENCE).unwrap();
        stopper.stop();
    });
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &control);
    stopping.join().unwrap();
    assert_eq!((outcome.reason, outcome.code, outcome.detail), (Reason::Stopped, None, None));
    assert_eq!(server.received().len(), 1);
}

#[test]
fn a_model_list_keeps_what_is_meant_for_people() {
    let plan = json!({"models": [
        {"slug": "gpt-b", "display_name": "GPT B", "visibility": "list", "new_field": 1},
        {"slug": "gpt-hidden", "display_name": "Hidden", "visibility": "hide"},
        {"slug": "gpt-a", "visibility": "list"},
        {"slug": "bad\u{1b}[2J", "display_name": "Bad", "visibility": "list"},
    ]});
    let key = json!({"object": "list", "data": [{"id": "gpt-z", "object": "model"}, {"id": "bad id"}, {"id": "ft:gpt-a:me::1"}]});
    for (body, expected) in [
        (plan, vec![("gpt-b", Some("GPT B")), ("gpt-a", None)]),
        (key, vec![("gpt-z", None), ("ft:gpt-a:me::1", None)]),
    ] {
        let server = Server::start(move |_, reply| reply.json(200, &body));
        let listed = list_models(&Client::new(false), &server.url(), &mut token(), &Cancel::default()).unwrap();
        let expected: Vec<_> =
            expected.into_iter().map(|(id, name)| Listed { id: id.into(), name: name.map(str::to_owned) }).collect();
        assert_eq!(listed, expected);
        let request = server.received().remove(0);
        assert_eq!((request.method.as_str(), request.path.as_str()), ("GET", "/models"));
        assert_eq!(request.header("authorization"), format!("Bearer {TOKEN}"));
    }
    let list = |server: &Server| {
        list_models(&Client::new(false), &server.url(), &mut token(), &Cancel::default()).unwrap_err()
    };
    let failure = list(&Server::start(|_, reply| reply.json(401, &json!({"error": {"code": "invalid_api_key"}}))));
    assert_eq!((failure.reason, &*failure.code), (Reason::Paused, "invalid_api_key"));
    // A list costs nothing, so nothing is said about usage.
    let servers = [Server::start(|_, reply| reply.full(200, &[], "<html>")), Server::start(|_, reply| reply.hang_up())];
    for server in servers {
        let failure = list(&server);
        assert_eq!((failure.reason, &*failure.code), (Reason::Failed, "broken_answer"));
    }
}

/// A sign-in that can be renewed.
struct Renewable {
    renewals: u32,
}

impl Credential for Renewable {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(Zeroizing::new(format!("access-{}", self.renewals)))
    }

    fn rejected(&mut self, _: &str, _: Failure, _: Option<Instant>, _: &Cancel) -> Failure {
        self.renewals += 1;
        Failure::new(Reason::Paused, "sign_in_renewed")
    }
}

#[test]
fn a_list_is_asked_for_again_after_a_renewal_but_only_once() {
    for (works_with, requests) in [("Bearer access-1", 2), ("Bearer access-9", 2), ("Bearer access-0", 1)] {
        let server = Server::start(move |request, reply| {
            if request.header("authorization") == works_with {
                reply.json(200, &json!({"models": []}));
            } else {
                reply.json(401, &json!({}));
            }
        });
        let mut credential = Renewable { renewals: 0 };
        let listed = list_models(&Client::new(false), &server.url(), &mut credential, &Cancel::default());
        assert_eq!(listed.is_ok(), works_with != "Bearer access-9");
        assert_eq!(server.received().len(), requests, "{works_with}");
    }
}
