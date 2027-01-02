//! The same scripted answers in the words of either provider, and what each of them would say about a request.

use std::sync::atomic::{AtomicU32, Ordering};

use lemma::engine::{Checked, Checker, Tool};
use serde_json::{Value, json};

use super::server::{Received, Reply};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Responses,
    Messages,
}

/// One answer: text in pieces, then calls, each with a name, a tool and its arguments in pieces.
#[derive(Clone, Copy, Default)]
pub struct Turn {
    pub text: &'static [&'static str],
    pub calls: &'static [(&'static str, &'static str, &'static [&'static str])],
    /// Input and output.
    pub tokens: (u64, u64),
}

pub const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";
pub const EVIDENCE: &str = "qx2-square-zero(0,1)";
pub const CHECK: &str = "check_square_zero";

/// A wrong witness, an honest failure, the right witness, and the answer.
pub const RING: [Turn; 4] = [
    Turn { text: &[], calls: &[("first", CHECK, &["{\"a\":", "1,\"b\":", "0}"])], tokens: (120, 15) },
    Turn {
        text: &["I tried 1, but its square is 1. ", "That attempt failed, so I have no witness yet."],
        calls: &[],
        tokens: (180, 26),
    },
    Turn { text: &[], calls: &[("second", CHECK, &["{\"a\":", "0,\"b\":", "1}"])], tokens: (230, 16) },
    Turn {
        text: &["x works. It is nonzero, and its square is 0 in ", "ℚ[x]/(x²). Evidence: ", "qx2-square-zero(0,1)"],
        calls: &[("finish", "report", &["{\"status\":", "\"complete\"}"])],
        tokens: (280, 38),
    },
];

impl Dialect {
    pub const ALL: [Self; 2] = [Self::Responses, Self::Messages];

    pub fn path(self) -> &'static str {
        match self {
            Self::Responses => "/v1/responses",
            Self::Messages => "/v1/messages",
        }
    }

    pub fn id(self, name: &str) -> String {
        match self {
            Self::Responses => format!("call_{name}"),
            Self::Messages => format!("toolu_{name}"),
        }
    }

    /// Everything that a stream contains. The last event is the one that makes the answer count.
    pub fn events(self, turn: &Turn) -> Vec<Value> {
        match self {
            Self::Responses => responses(self, turn),
            Self::Messages => messages(self, turn),
        }
    }

    /// What comes instead of the last event if the server fails in the middle of its work.
    pub fn failure(self, words: &str) -> Value {
        match self {
            Self::Responses => {
                let error = json!({"code": "server_error", "message": words});
                json!({"type": "response.failed", "response": {"id": "resp_1", "status": "failed", "error": error}})
            }
            Self::Messages => json!({"type": "error", "error": {"type": "overloaded_error", "message": words}}),
        }
    }

    pub fn play(self, reply: &mut Reply, turn: &Turn) {
        self.send(reply, &self.events(turn));
    }

    pub fn send(self, reply: &mut Reply, events: &[Value]) {
        reply.stream();
        events.iter().for_each(|event| reply.event(event));
        reply.end();
    }

    /// What the server has against a request. The real one is at least as strict.
    pub fn flaw(self, request: &Received) -> Option<String> {
        let body = request.json();
        // Tokens for a plan are the only ones that begin like this. A plan accepts less than a key does.
        let is_plan = request.header("authorization").starts_with("Bearer access-");
        let known: &[_] = match self {
            Self::Responses if is_plan => &["input", "model", "reasoning", "store", "stream", "tool_choice"],
            Self::Responses => &[
                "include",
                "input",
                "max_output_tokens",
                "model",
                "reasoning",
                "service_tier",
                "store",
                "stream",
                "tool_choice",
                "tools",
            ],
            Self::Messages => &[
                "max_tokens",
                "messages",
                "model",
                "output_config",
                "service_tier",
                "stream",
                "system",
                "thinking",
                "tool_choice",
                "tools",
            ],
        };
        let tier = if let Self::Responses = self { "default" } else { "standard_only" };
        if body.get("service_tier").is_some_and(|value| value != tier) {
            return Some("a tier with other prices".into());
        }
        if body.get("max_output_tokens").is_some_and(|tokens| tokens.as_u64().is_none_or(|tokens| tokens < 16)) {
            return Some("max_output_tokens".into());
        }
        let without = if let Self::Responses = self { json!("none") } else { json!({"type": "none"}) };
        if body.get("tool_choice").is_some_and(|choice| *choice != without || self.offered(&body) == 0) {
            return Some("tool_choice".into());
        }
        let strange = body.as_object()?.keys().find(|field| !known.contains(&field.as_str()));
        if let Some(field) = strange {
            return Some(format!("the field {field}"));
        }
        match self {
            Self::Responses => flaw_of_input(&body),
            Self::Messages => flaw_of_messages(request, &body),
        }
    }

    /// How many tools a request offers.
    pub fn offered(self, body: &Value) -> usize {
        match self {
            Self::Responses => list(&body["input"]).flat_map(|item| list(&item["tools"])).count(),
            Self::Messages => list(&body["tools"]).count(),
        }
    }

    /// The results that a request carries, in order, with the name of each call.
    pub fn results(self, body: &Value) -> Vec<(String, String)> {
        // A picture stands there as its address, which has all of it.
        let words = |part: &Value| match (part["text"].as_str(), part["image_url"].as_str(), &part["source"]) {
            (Some(text), None, Value::Null) => text.to_owned(),
            (None, Some(address), Value::Null) if part["type"] == "input_image" => address.to_owned(),
            (None, None, source) if part["type"] == "image" && source["type"] == "base64" => {
                format!("data:{};base64,{}", source["media_type"].as_str().unwrap(), source["data"].as_str().unwrap())
            }
            _ => panic!("no part of a result: {part}"),
        };
        let field = |item: &Value, name: &str| match &item[name] {
            Value::Array(parts) => parts.iter().map(words).collect::<Vec<_>>().join("\n"),
            text => text.as_str().unwrap().to_owned(),
        };
        match self {
            Self::Responses => list(&body["input"])
                .filter(|item| item["type"] == "function_call_output")
                .map(|item| (field(item, "call_id"), field(item, "output")))
                .collect(),
            Self::Messages => list(&body["messages"])
                .flat_map(|message| list(&message["content"]))
                .filter(|block| block["type"] == "tool_result")
                .map(|block| (field(block, "tool_use_id"), field(block, "content")))
                .collect(),
        }
    }

    /// How often a request contains exactly this from the user.
    pub fn asks(self, body: &Value, question: &str) -> usize {
        match self {
            Self::Responses => {
                list(&body["input"]).filter(|item| item["role"] == "user" && item["content"] == question).count()
            }
            Self::Messages => list(&body["messages"])
                .filter(|message| message["role"] == "user")
                .flat_map(|message| list(&message["content"]))
                .filter(|block| block["text"] == question)
                .count(),
        }
    }
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn responses(dialect: Dialect, turn: &Turn) -> Vec<Value> {
    let mut events = vec![json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress"}})];
    let mut output = Vec::new();
    if !turn.text.is_empty() {
        for piece in turn.text {
            events.push(json!({"type": "response.output_text.delta", "output_index": 0, "delta": piece}));
        }
        let content = json!([{"type": "output_text", "text": turn.text.concat(), "annotations": []}]);
        output.push(json!({"type": "message", "id": "msg_1", "role": "assistant", "content": content}));
    }
    for (id, name, pieces) in turn.calls {
        let index = output.len();
        for piece in *pieces {
            events
                .push(json!({"type": "response.function_call_arguments.delta", "output_index": index, "delta": piece}));
        }
        let id = dialect.id(id);
        output.push(json!({"type": "function_call", "call_id": id, "name": name, "arguments": pieces.concat()}));
    }
    for (index, item) in output.iter().enumerate() {
        events.push(json!({"type": "response.output_item.done", "output_index": index, "item": item}));
    }
    let (input, written) = turn.tokens;
    let usage = json!({"input_tokens": input, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": written,
        "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": input + written});
    // The last event repeats everything. None of it counts twice.
    let response =
        json!({"id": "resp_1", "status": "completed", "model": "gpt-fixture", "output": output, "usage": usage});
    events.push(json!({"type": "response.completed", "response": response}));
    events
}

fn messages(dialect: Dialect, turn: &Turn) -> Vec<Value> {
    let (input, written) = turn.tokens;
    let usage = json!({"input_tokens": input, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0,
        "output_tokens": 1});
    let message = json!({"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-fixture",
        "content": [], "stop_reason": null, "stop_sequence": null, "usage": usage});
    let mut events = vec![json!({"type": "message_start", "message": message}), json!({"type": "ping"})];
    let mut blocks = 0;
    let mut block = |first: Value, deltas: Vec<Value>| {
        events.push(json!({"type": "content_block_start", "index": blocks, "content_block": first}));
        for delta in deltas {
            events.push(json!({"type": "content_block_delta", "index": blocks, "delta": delta}));
        }
        events.push(json!({"type": "content_block_stop", "index": blocks}));
        blocks += 1;
    };
    if !turn.text.is_empty() {
        let deltas = turn.text.iter().map(|text| json!({"type": "text_delta", "text": text})).collect();
        block(json!({"type": "text", "text": ""}), deltas);
    }
    for (id, name, pieces) in turn.calls {
        let deltas = pieces.iter().map(|piece| json!({"type": "input_json_delta", "partial_json": piece})).collect();
        block(json!({"type": "tool_use", "id": dialect.id(id), "name": name, "input": {}}), deltas);
    }
    let stop = if turn.calls.is_empty() { "end_turn" } else { "tool_use" };
    let delta = json!({"stop_reason": stop, "stop_sequence": null});
    events.push(json!({"type": "message_delta", "delta": delta, "usage": {"output_tokens": written}}));
    events.push(json!({"type": "message_stop"}));
    events
}

fn flaw_of_input(body: &Value) -> Option<String> {
    let mut open: Vec<&Value> = Vec::new();
    for item in list(&body["input"]) {
        match item["type"].as_str() {
            Some("function_call") => open.push(&item["call_id"]),
            Some("function_call_output") => {
                let Some(place) = open.iter().position(|id| **id == item["call_id"]) else {
                    return Some("a result without a call".into());
                };
                open.remove(place);
            }
            _ if item["role"] == "user" && !open.is_empty() => return Some("a call without a result".into()),
            _ => {}
        }
    }
    if !open.is_empty() {
        return Some("a call without a result".into());
    }
    (body["store"] != false).then(|| "a stored response".into())
}

/// Every call of a tool at Anthropic needs its result, unless Anthropic is still to make it. Then the tool has to be
/// offered, and nothing but the results of other calls may follow. No request ends with words of the model.
fn flaw_of_remote_calls(body: &Value) -> Option<String> {
    let messages: Vec<_> = list(&body["messages"]).collect();
    let blocks = |message: &&Value| list(&message["content"]).cloned().collect::<Vec<_>>();
    let results: Vec<_> = messages.iter().flat_map(blocks).map(|block| block["tool_use_id"].clone()).collect();
    let is_offered = |name: &Value| list(&body["tools"]).any(|tool| tool["name"] == *name && tool["type"].is_string());
    for (number, message) in messages.iter().enumerate() {
        for call in blocks(message).iter().filter(|block| block["type"] == "server_tool_use") {
            let rest = messages[number + 1..].iter().flat_map(blocks);
            let goes_on = number + 2 >= messages.len() && rest.into_iter().all(|block| block["type"] == "tool_result");
            if !(results.contains(&call["id"]) || goes_on && is_offered(&call["name"])) {
                return Some(format!("{} was found without a corresponding result", call["id"]));
            }
        }
    }
    let last = blocks(messages.last()?).pop()?;
    let is_pause = last["type"] == "server_tool_use" || last["tool_use_id"].is_string();
    (messages.last()?["role"] == "assistant" && !(is_pause && is_offered(&json!("web_search"))))
        .then(|| "the last role".into())
}

fn flaw_of_messages(request: &Received, body: &Value) -> Option<String> {
    let flaw = |words: &str| Some(words.to_owned());
    if request.header("anthropic-version") != "2026-10-21" || request.headers.contains_key("x-api-key") {
        return flaw("the headers");
    }
    if body["max_tokens"].as_u64().is_none_or(|tokens| tokens == 0) {
        return flaw("max_tokens");
    }
    if body["messages"][0]["role"] != "user" {
        return flaw("the first role");
    }
    if let Some(flaw) = flaw_of_remote_calls(body) {
        return Some(flaw);
    }
    let mut open: Vec<Value> = Vec::new();
    for message in list(&body["messages"]) {
        let content: Vec<_> = list(&message["content"]).collect();
        if content.is_empty() || content.iter().any(|block| block["type"] == "text" && block["text"] == "") {
            return flaw("an empty block");
        }
        let ids = |kind: &str, field: &str| -> Vec<Value> {
            content.iter().filter(|block| block["type"] == kind).map(|block| block[field].clone()).collect()
        };
        match message["role"].as_str() {
            Some("assistant") if open.is_empty() => open = ids("tool_use", "id"),
            Some("user") => {
                let results = ids("tool_result", "tool_use_id");
                let come_first = content.iter().take(results.len()).all(|block| block["type"] == "tool_result");
                if results != open || !come_first {
                    return flaw("results that do not follow their calls");
                }
                open.clear();
            }
            _ => return flaw("the order of the messages"),
        }
    }
    if open.is_empty() { None } else { flaw("a call without a result") }
}

/// Squares `a + bx` in ℚ[x]/(x²), and counts how often it does.
#[derive(Default)]
pub struct Ring(pub AtomicU32);

impl Ring {
    pub const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    pub fn checks(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Checker for Ring {
    fn tool(&self) -> Tool {
        Tool {
            name: CHECK,
            about: "Check whether a + bx is a nonzero element of Q[x]/(x^2) whose square is zero.",
            schema: r#"{"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"}},"required":["a","b"],"additionalProperties":false}"#,
        }
    }

    fn check(&self, arguments: &str) -> Checked {
        self.0.fetch_add(1, Ordering::SeqCst);
        let candidate: Value = serde_json::from_str(arguments).unwrap_or_default();
        let is_complete = candidate.as_object().is_some_and(|fields| fields.len() == 2);
        let field = |name: &str| candidate[name].as_i64().filter(|_| is_complete);
        let (Some(a), Some(b)) = (field("a"), field("b")) else {
            let (summary, output) = ("the candidate could not be read".into(), r#"{"accepted":false}"#.into());
            return Checked { accepted: false, evidence: None, summary, output, failed: true, is_known: false };
        };
        let accepted = a == 0 && b != 0;
        let evidence = accepted.then(|| format!("qx2-square-zero({a},{b})"));
        let summary = format!("the square of {a} + {b}x is {} + {}x", a * a, 2 * a * b);
        let output = json!({"accepted": accepted, "square": [a * a, 2 * a * b], "evidence": evidence}).to_string();
        Checked { accepted, evidence, summary, output, failed: false, is_known: false }
    }
}
