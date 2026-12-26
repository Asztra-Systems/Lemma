//! OpenAI's Responses API, the same for a ChatGPT plan and for an API key.
//!
//! A response counts once `response.completed` has arrived. Until then its text is on display and nothing more.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;
use zeroize::Zeroizing;

use crate::cancel::Cancel;
use crate::engine::{Call, Failure, Item, Provider, REPORT, Request, Sample};
use crate::http::{self, Client, Response, Trouble, is_harmless};
use crate::sse::Decoder;
use crate::turn::{Bound, Reason};

/// Everything that one response may send. Its last event repeats the complete output.
const RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const ERROR_BYTES: usize = 64 * 1024;
const LIST_BYTES: usize = 4 * 1024 * 1024;
const LIST_TIME: Duration = Duration::from_secs(30);

/// Authorizes requests.
pub trait Credential: Send {
    /// Called before every request. Checks each time that the user still allows it.
    fn bearer(&mut self, deadline: Option<Instant>, cancel: &Cancel) -> Result<Zeroizing<String>, Failure>;

    /// Called once the server has rejected this bearer. The request is not repeated, whatever this finds out.
    fn rejected(&mut self, _: &str, failure: Failure, _: Option<Instant>, _: &Cancel) -> Failure {
        failure
    }
}

/// A key that nobody has saved yet.
impl Credential for Zeroizing<String> {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(self.clone())
    }
}

pub struct OpenAi {
    pub client: Arc<Client>,
    /// Such as `https://api.openai.com/v1`.
    pub api: String,
    pub model: String,
    pub effort: Option<&'static str>,
    pub instructions: &'static str,
    pub credential: Box<dyn Credential>,
}

impl Provider for OpenAi {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        text: &mut dyn FnMut(&str),
    ) -> Result<Sample, Failure> {
        let body = body(&self.model, self.effort, self.instructions, request.items);
        let url = format!("{}/responses", self.api);
        let bearer = self.credential.bearer(request.deadline, cancel)?;
        let post = http::Request { url: &url, bearer: Some(&bearer), body: Some(("application/json", body)) };
        let response = self.client.send(post, request.deadline, cancel)?;
        if response.status == 401 {
            return Err(self.credential.rejected(&bearer, rejection(response), request.deadline, cancel));
        }
        if response.status != 200 {
            return Err(rejection(response));
        }
        let detail = trace(&response);
        receive(response, text).map_err(|failure| Failure { detail: Some(detail), ..failure })
    }
}

fn receive(mut response: Response, text: &mut dyn FnMut(&str)) -> Result<Sample, Failure> {
    let (mut decoder, mut reply) = (Decoder::default(), Reply::default());
    let mut total = 0;
    while let Some(chunk) = response.chunk()? {
        total += chunk.len();
        let mut end = None;
        let taken = decoder.push(&chunk, &mut |event| {
            if end.is_none() {
                end = reply.event(event, text).transpose();
            }
        });
        if let Some(end) = end {
            let sample = end?;
            response.recycle();
            return Ok(sample);
        }
        if taken.is_err() || total > RESPONSE_BYTES {
            return Err(Trouble::TooLarge.into());
        }
    }
    Err(Trouble::Broken.into())
}

/// Names a response for whoever has to look into it.
fn trace(response: &Response) -> String {
    let mut trace = format!("HTTP {}", response.status);
    if let Some(id) = &response.id {
        trace += &format!(", request {id}");
    }
    trace
}

/// Explains a response that is not a stream. Its body may have any shape.
fn rejection(response: Response) -> Failure {
    let (status, wait) = (response.status, response.retry_after);
    let mut detail = trace(&response);
    let error: Value =
        response.bytes(ERROR_BYTES).ok().and_then(|body| serde_json::from_slice(&body).ok()).unwrap_or_default();
    let code = error_field(&error, "code");
    if let Some(parameter) = error_field(&error, "param") {
        detail += &format!(", parameter {parameter}");
    }
    if let Some(seconds) = wait {
        detail += &format!(", retry after {seconds} s");
    }
    let pause = matches!(status, 401 | 403 | 429) || code.is_some_and(is_pause);
    Failure {
        reason: if pause { Reason::Paused } else { Reason::Failed },
        code: code.map_or_else(|| format!("http_{status}"), str::to_owned).into(),
        detail: Some(detail),
    }
}

/// What trouble means for anything but a question. That costs nobody anything and can simply be asked again.
pub fn unanswered(trouble: Trouble) -> Failure {
    match trouble {
        Trouble::Late => Failure::new(Reason::Failed, "no_answer"),
        Trouble::Broken | Trouble::TooLarge => Failure::new(Reason::Failed, "broken_answer"),
        trouble => trouble.into(),
    }
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Stopped => Self::new(Reason::Stopped, "stopped"),
            Trouble::Late => Self::new(Reason::Limit(Bound::Time), "time"),
            Trouble::Unreachable => Self::new(Reason::Failed, "unreachable"),
            Trouble::Untrusted => Self::new(Reason::Failed, "untrusted"),
            Trouble::Broken => Self::new(Reason::Interrupted, "connection_lost"),
            Trouble::TooLarge => Self::new(Reason::Interrupted, "response_too_large"),
        }
    }
}

/// How much a model may think, for requests and for people. Every known model accepts all of these.
pub const EFFORTS: [(&str, &str); 5] =
    [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra High"), ("max", "Max")];

/// Known models and their names, beginning with what OpenAI recommends for everyday work and its other current ones.
pub const MODELS: [(&str, &str); 8] = [
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    ("gpt-6.3-astra", "GPT-6.3 Astra"),
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6-luna", "GPT-6 Luna"),
    ("gpt-6.2-astra", "GPT-6.2 Astra"),
    ("gpt-6.1-sol", "GPT-6.1 Sol"),
    ("gpt-6-astra", "GPT-6 Astra"),
    ("gpt-6-sol", "GPT-6 Sol"),
];

/// A model that can be chosen.
#[derive(Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: Option<String>,
}

/// Asks which models a plan or key can use, in the server's order. This runs no model.
pub fn list_models(
    client: &Client,
    api: &str,
    credential: &mut dyn Credential,
    cancel: &Cancel,
) -> Result<Vec<Listed>, Failure> {
    /// A plan gets the first list, a key the second.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum List {
        Plan { models: Vec<PlanModel> },
        Key { data: Vec<KeyModel> },
    }
    #[derive(Deserialize)]
    struct PlanModel {
        slug: String,
        display_name: Option<String>,
        visibility: Option<String>,
    }
    #[derive(Deserialize)]
    struct KeyModel {
        id: String,
    }
    let url = format!("{api}/models");
    let mut is_first = true;
    let response = loop {
        let bearer = credential.bearer(None, cancel)?;
        let get = http::Request { url: &url, bearer: Some(&bearer), body: None };
        let response = client.send(get, Some(Instant::now() + LIST_TIME), cancel).map_err(unanswered)?;
        match response.status {
            200 => break response,
            401 => {
                let failure = credential.rejected(&bearer, rejection(response), None, cancel);
                // Unlike a question, this may be asked twice.
                if failure.code != "sign_in_renewed" || !std::mem::take(&mut is_first) {
                    return Err(failure);
                }
            }
            _ => return Err(rejection(response)),
        }
    };
    let list = response.bytes(LIST_BYTES).map_err(unanswered)?;
    let list = serde_json::from_slice(&list).map_err(|_| unanswered(Trouble::Broken))?;
    let listed: Vec<Listed> = match list {
        List::Plan { models } => models
            .into_iter()
            .filter(|model| model.visibility.as_deref() == Some("list"))
            .map(|model| Listed { id: model.slug, name: model.display_name })
            .collect(),
        List::Key { data } => data.into_iter().map(|model| Listed { id: model.id, name: None }).collect(),
    };
    Ok(listed.into_iter().filter(|model| is_harmless(&model.id)).collect())
}

fn body(model: &str, effort: Option<&str>, instructions: &str, items: &[Item]) -> Vec<u8> {
    #[derive(Serialize)]
    struct Body<'a> {
        model: &'a str,
        input: Input<'a>,
        store: bool,
        stream: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<Reasoning<'a>>,
    }
    #[derive(Serialize)]
    struct Reasoning<'a> {
        effort: &'a str,
    }
    let reasoning = effort.map(|effort| Reasoning { effort });
    let body = Body { model, input: Input { instructions, items }, store: false, stream: true, reasoning };
    serde_json::to_vec(&body).expect("plain data")
}

/// The whole conversation. The server keeps none of it.
struct Input<'a> {
    instructions: &'a str,
    items: &'a [Item],
}

impl Serialize for Input<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Message<'a> {
            role: &'a str,
            content: &'a str,
        }
        #[derive(Serialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Entry<'a> {
            AdditionalTools { role: &'a str, tools: [Function<'a>; 1] },
            FunctionCallOutput { call_id: &'a str, output: &'a str },
        }
        #[derive(Serialize)]
        #[serde(tag = "type", rename = "function")]
        struct Function<'a> {
            name: &'a str,
            description: &'a str,
            parameters: &'a RawValue,
            strict: bool,
        }
        let mut input = serializer.serialize_seq(None)?;
        input.serialize_element(&Message { role: "developer", content: self.instructions })?;
        for item in self.items {
            match item {
                Item::User(content) => input.serialize_element(&Message { role: "user", content })?,
                Item::Guidance(content) => input.serialize_element(&Message { role: "developer", content })?,
                Item::Offer(tool) => {
                    let parameters = serde_json::from_str(tool.schema).map_err(serde::ser::Error::custom)?;
                    let function = Function { name: tool.name, description: tool.about, parameters, strict: true };
                    input.serialize_element(&Entry::AdditionalTools { role: "developer", tools: [function] })?;
                }
                Item::Model(items) => {
                    for item in items {
                        input.serialize_element(item)?;
                    }
                }
                Item::Result { call, output } => {
                    input.serialize_element(&Entry::FunctionCallOutput { call_id: call, output })?;
                }
            }
        }
        input.end()
    }
}

/// One response while it arrives.
#[derive(Default)]
struct Reply {
    /// Finished output items by their place in the output, exactly as they came.
    items: BTreeMap<usize, Box<RawValue>>,
    /// The items whose text is on display.
    shown: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Output {
    Message {
        phase: Option<String>,
        #[serde(default)]
        content: Vec<Part>,
    },
    FunctionCall {
        call_id: String,
        name: String,
        arguments: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
    refusal: Option<String>,
}

impl Reply {
    /// Takes one event and returns the complete response with the last one.
    fn event(&mut self, data: &[u8], text: &mut dyn FnMut(&str)) -> Result<Option<Sample>, Failure> {
        #[derive(Deserialize)]
        struct Kind<'a> {
            #[serde(borrow, default, rename = "type")]
            kind: Cow<'a, str>,
        }
        #[derive(Deserialize)]
        struct Delta {
            output_index: usize,
            delta: String,
        }
        #[derive(Deserialize)]
        struct Done {
            output_index: usize,
            item: Box<RawValue>,
        }
        #[derive(Deserialize)]
        struct Completed {
            response: Whole,
        }
        #[derive(Deserialize)]
        struct Whole {
            output: Option<Vec<Box<RawValue>>>,
        }
        if data == b"[DONE]" {
            return Ok(None);
        }
        let Kind { kind } = serde_json::from_slice(data).map_err(unreadable)?;
        match &*kind {
            "response.output_text.delta" | "response.refusal.delta" => {
                let Delta { output_index, delta } = parse(data)?;
                self.show(output_index, &delta, text);
            }
            "response.output_item.done" => {
                let Done { output_index, item } = parse(data)?;
                self.keep(output_index, item, text)?;
            }
            "response.completed" => {
                let Completed { response } = parse(data)?;
                for (index, item) in response.output.into_iter().flatten().enumerate() {
                    if !self.items.contains_key(&index) {
                        self.keep(index, item, text)?;
                    }
                }
                return self.finish().map(Some);
            }
            "response.incomplete" => {
                let event: Value = parse(data)?;
                let reason = event.pointer("/response/incomplete_details/reason").and_then(Value::as_str);
                let code = reason.filter(|reason| is_harmless(reason)).unwrap_or("unknown");
                return Err(Failure::new(Reason::Incomplete, code.to_owned()));
            }
            "response.failed" | "error" => {
                let event: Value = parse(data)?;
                let code = error_field(&event, "code").unwrap_or("unknown");
                return Err(Failure::new(
                    if is_pause(code) { Reason::Paused } else { Reason::Failed },
                    code.to_owned(),
                ));
            }
            _ => {}
        }
        Ok(None)
    }

    fn show(&mut self, index: usize, piece: &str, text: &mut dyn FnMut(&str)) {
        if piece.is_empty() {
            return;
        }
        if self.shown.last() != Some(&index) {
            if !self.shown.is_empty() {
                text("\n\n");
            }
            self.shown.push(index);
        }
        text(piece);
    }

    fn keep(&mut self, index: usize, item: Box<RawValue>, text: &mut dyn FnMut(&str)) -> Result<(), Failure> {
        if let Output::Message { content, .. } = parse(item.get().as_bytes())?
            && !self.shown.contains(&index)
        {
            self.show(index, &words(&content), text);
        }
        self.items.insert(index, item);
        Ok(())
    }

    fn finish(&mut self) -> Result<Sample, Failure> {
        let (mut answer, mut unmarked, mut remarks) = (String::new(), String::new(), String::new());
        let (mut calls, mut refused) = (Vec::new(), false);
        for item in self.items.values() {
            match parse(item.get().as_bytes())? {
                Output::Message { phase, content } => {
                    let is_refusal = content.iter().any(|part| part.refusal.is_some());
                    refused |= is_refusal;
                    let target = match phase.as_deref() {
                        _ if is_refusal => &mut answer,
                        Some("final_answer") => &mut answer,
                        Some("commentary") => &mut remarks,
                        _ => &mut unmarked,
                    };
                    if !target.is_empty() {
                        target.push_str("\n\n");
                    }
                    target.push_str(&words(&content));
                }
                Output::FunctionCall { call_id, name, arguments } => calls.push(Call { id: call_id, name, arguments }),
                Output::Other => {}
            }
        }
        // Whoever asks for a check is not done, so unmarked text next to that is a remark. A report asks for nothing.
        let text = if !answer.is_empty() || calls.iter().any(|call: &Call| call.name != REPORT.name) {
            answer
        } else if !unmarked.is_empty() || !calls.is_empty() {
            unmarked
        } else {
            remarks
        };
        if text.is_empty() && calls.is_empty() && !refused {
            return Err(Failure::new(Reason::Incomplete, "empty_response"));
        }
        Ok(Sample { text, refused, calls, replay: std::mem::take(&mut self.items).into_values().collect() })
    }
}

fn words(content: &[Part]) -> String {
    content.iter().filter_map(|part| part.text.as_deref().or(part.refusal.as_deref())).collect()
}

fn parse<T: DeserializeOwned>(data: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(data).map_err(unreadable)
}

fn unreadable(_: serde_json::Error) -> Failure {
    Failure::new(Reason::Interrupted, "unreadable_response")
}

/// A field of an error, wherever this kind of message keeps it. The error's own text is never used: it can quote what
/// the user wrote or part of their key.
pub(crate) fn error_field<'a>(error: &'a Value, name: &str) -> Option<&'a str> {
    let place = ["/response/error/", "/error/", "/"].iter().find_map(|place| error.pointer(&format!("{place}{name}")));
    place?.as_str().filter(|value| is_harmless(value))
}

/// Whether the user can go on once their plan, account or key allows it again.
fn is_pause(code: &str) -> bool {
    match code {
        "subscription_sharing_unsupported_capability" | "subscription_sharing_route_not_supported" => false,
        "credit_balance_exhausted" | "insufficient_quota" | "invalid_api_key" | "slow_down" => true,
        _ => {
            code.starts_with("subscription_sharing_")
                || code.starts_with("chatpass_")
                || code.ends_with("_spend_limit_exceeded")
                || code.ends_with("_usage_limit_exceeded")
                || code == "rate_limit_exceeded"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Tool;
    use serde_json::{Value, json};

    fn raw(json: &str) -> Box<RawValue> {
        RawValue::from_string(json.to_owned()).unwrap()
    }

    #[test]
    fn a_request_contains_the_whole_history_in_order() {
        // An unusual layout, to show that the item goes back exactly as it came.
        let reasoning = r#"{"type":"reasoning",  "id":"rs_1","summary":[],"encrypted_content":"abc=="}"#;
        let tool = Tool { name: "check", about: "Checks.", schema: r#"{"type":"object","properties":{}}"# };
        let items = [
            Item::Offer(tool),
            Item::User("prove \"it\"".into()),
            Item::Model(vec![raw(reasoning), raw(r#"{"type":"function_call","call_id":"c1"}"#)]),
            Item::Result { call: "c1".into(), output: "accepted".into() },
            Item::Guidance("note".into()),
        ];
        let body = body("gpt-x", Some("high"), "be brief", &items);
        assert!(String::from_utf8(body.clone()).unwrap().contains(reasoning));
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "model": "gpt-x",
                "input": [
                    {"role": "developer", "content": "be brief"},
                    {"type": "additional_tools", "role": "developer", "tools": [{
                        "type": "function", "name": "check", "description": "Checks.",
                        "parameters": {"type": "object", "properties": {}}, "strict": true,
                    }]},
                    {"role": "user", "content": "prove \"it\""},
                    {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "abc=="},
                    {"type": "function_call", "call_id": "c1"},
                    {"type": "function_call_output", "call_id": "c1", "output": "accepted"},
                    {"role": "developer", "content": "note"},
                ],
                "store": false,
                "stream": true,
                "reasoning": {"effort": "high"},
            })
        );
    }

    #[test]
    fn effort_is_left_to_the_model_unless_chosen() {
        let body = body("gpt-x", None, "", &[]);
        assert!(serde_json::from_slice::<Value>(&body).unwrap().get("reasoning").is_none());
    }

    /// Feeds events until one ends the response. Returns that end and the text shown on the way.
    fn play(events: &[Value]) -> (Option<Result<Sample, Failure>>, String) {
        let (mut reply, mut shown) = (Reply::default(), String::new());
        for event in events {
            let result = reply.event(event.to_string().as_bytes(), &mut |text| shown.push_str(text));
            if let Some(end) = result.transpose() {
                return (Some(end), shown);
            }
        }
        (None, shown)
    }

    fn delta(index: u32, text: &str) -> Value {
        json!({"type": "response.output_text.delta", "output_index": index, "content_index": 0, "delta": text})
    }

    fn done(index: u32, item: &Value) -> Value {
        json!({"type": "response.output_item.done", "output_index": index, "item": item})
    }

    fn message(phase: Value, text: &str) -> Value {
        json!({"type": "message", "id": "msg", "role": "assistant", "status": "completed", "phase": phase,
            "content": [{"type": "output_text", "text": text, "annotations": []}]})
    }

    fn call(arguments: &str) -> Value {
        json!({"type": "function_call", "id": "fc", "call_id": "c1", "name": "check", "arguments": arguments,
            "status": "completed"})
    }

    fn completed(output: &[Value]) -> Value {
        json!({"type": "response.completed", "response": {"id": "resp", "status": "completed", "output": output}})
    }

    fn failure(result: Option<Result<Sample, Failure>>) -> (Reason, String) {
        let failure = result.expect("the response has not ended").expect_err("the response counts as complete");
        (failure.reason, failure.code.into_owned())
    }

    #[test]
    fn text_is_shown_as_it_arrives_and_counts_once_it_is_complete() {
        let answer = message(json!("final_answer"), "Hello.");
        let events = [
            json!({"type": "response.created", "response": {"id": "resp"}}),
            json!({"type": "response.output_item.added", "output_index": 0, "item": message(json!(null), "")}),
            delta(0, "Hel"),
            delta(0, "lo."),
            json!({"type": "response.output_text.done", "output_index": 0, "content_index": 0, "text": "Hello."}),
            done(0, &answer),
        ];
        let (end, shown) = play(&events);
        assert!(end.is_none(), "complete without response.completed");
        assert_eq!(shown, "Hello.");
        let (end, shown) = play(&[&events[..], &[completed(&[answer])]].concat());
        let sample = end.unwrap().unwrap();
        assert_eq!((sample.text.as_str(), shown.as_str(), sample.calls.len()), ("Hello.", "Hello.", 0));
        assert_eq!(sample.replay.len(), 1);
    }

    #[test]
    fn every_item_is_kept_the_way_it_was_streamed() {
        let reasoning = json!({"type": "reasoning", "id": "rs", "summary": [], "encrypted_content": "secret=="});
        let stripped = json!({"type": "reasoning", "id": "rs", "summary": []});
        let (answer, unknown) = (message(json!(null), "x"), json!({"type": "brand_new_item", "a": [1]}));
        // The second item was never streamed. The last event has the only copy.
        let (end, _) =
            play(&[done(0, &reasoning), done(2, &answer), completed(&[stripped, unknown.clone(), answer.clone()])]);
        let replay: Vec<Value> =
            end.unwrap().unwrap().replay.iter().map(|item| serde_json::from_str(item.get()).unwrap()).collect();
        assert_eq!(replay, [reasoning, unknown, answer]);
    }

    #[test]
    fn a_remark_that_accompanies_a_call_is_no_answer() {
        let (remark, answer) = (message(json!("commentary"), "Let me check."), message(json!("final_answer"), "Yes."));
        for remark in [&remark, &message(json!(null), "Let me check.")] {
            let events = [delta(0, "Let me check."), done(0, remark), done(1, &call("{}")), completed(&[])];
            let (end, shown) = play(&events);
            let sample = end.unwrap().unwrap();
            assert_eq!((sample.text.as_str(), shown.as_str()), ("", "Let me check."));
            assert_eq!(sample.calls, [Call { id: "c1".into(), name: "check".into(), arguments: "{}".into() }]);
        }
        let events = [delta(0, "Let me check."), done(0, &remark), delta(1, "Yes."), done(1, &answer), completed(&[])];
        let (end, shown) = play(&events);
        assert_eq!((end.unwrap().unwrap().text.as_str(), shown.as_str()), ("Yes.", "Let me check.\n\nYes."));
        // Commentary is all there is, so it is the answer.
        let (end, _) = play(&[done(0, &remark), completed(&[])]);
        assert_eq!(end.unwrap().unwrap().text, "Let me check.");
        // A final answer may come together with a call, such as a report.
        let (end, _) = play(&[done(0, &call("{}")), done(1, &answer), completed(&[])]);
        assert_eq!(end.unwrap().unwrap().text, "Yes.");
    }

    #[test]
    fn a_call_exists_only_in_a_complete_response() {
        let events = [
            json!({"type": "response.function_call_arguments.delta", "output_index": 0, "delta": "{\"n\":"}),
            json!({"type": "response.function_call_arguments.done", "output_index": 0, "arguments": "{\"n\":1}"}),
            done(0, &call("{\"n\":1}")),
        ];
        assert!(play(&events).0.is_none());
        let failed = json!({"type": "response.failed", "response": {"error": {"code": "server_error"}}});
        let (end, _) = play(&[&events[..], &[failed]].concat());
        assert_eq!(failure(end), (Reason::Failed, "server_error".into()));
    }

    #[test]
    fn text_that_was_never_streamed_is_still_shown() {
        let (end, shown) = play(&[done(0, &message(json!(null), "All at once.")), completed(&[])]);
        assert_eq!((end.unwrap().unwrap().text.as_str(), shown.as_str()), ("All at once.", "All at once."));
        let (end, shown) = play(&[completed(&[message(json!(null), "Only at the end.")])]);
        assert_eq!((end.unwrap().unwrap().text.as_str(), shown.as_str()), ("Only at the end.", "Only at the end."));
    }

    #[test]
    fn a_refusal_is_shown_and_kept() {
        let item = json!({"type": "message", "role": "assistant",
            "content": [{"type": "refusal", "refusal": "I can't help with that."}]});
        let refusal = json!({"type": "response.refusal.delta", "output_index": 0, "content_index": 0,
            "delta": "I can't help with that."});
        for events in [vec![refusal, done(0, &item), completed(&[])], vec![completed(std::slice::from_ref(&item))]] {
            let (end, shown) = play(&events);
            let sample = end.unwrap().unwrap();
            assert!(sample.refused);
            assert_eq!((sample.text.as_str(), shown.as_str()), ("I can't help with that.", "I can't help with that."));
            // The model needs it back to know what it said.
            assert_eq!(sample.replay.len(), 1);
            assert_eq!(serde_json::from_str::<Value>(sample.replay[0].get()).unwrap(), item);
        }
        let silent = json!({"type": "message", "content": [{"type": "refusal", "refusal": ""}]});
        assert!(play(&[completed(&[silent])]).0.unwrap().unwrap().refused);
        assert!(!play(&[completed(&[message(json!(null), "Yes.")])]).0.unwrap().unwrap().refused);
    }

    #[test]
    fn text_beside_a_report_is_the_answer_unless_it_is_marked_as_a_remark() {
        let report = json!({"type": "function_call", "call_id": "r1", "name": "report",
            "arguments": "{\"status\":\"complete\"}"});
        for (phase, others, text) in [
            (json!(null), vec![&report], "It is 3."),
            (json!("final_answer"), vec![&report], "It is 3."),
            (json!("commentary"), vec![&report], ""),
            (json!(null), vec![&report, &call("{}")], ""),
        ] {
            let output: Vec<Value> =
                [message(phase.clone(), "It is 3.")].into_iter().chain(others.into_iter().cloned()).collect();
            let sample = play(&[completed(&output)]).0.unwrap().unwrap();
            assert_eq!((sample.text.as_str(), sample.calls.len()), (text, output.len() - 1), "{phase}");
        }
    }

    #[test]
    fn a_response_without_words_or_calls_is_no_answer() {
        let reasoning = json!({"type": "reasoning", "summary": [], "encrypted_content": "x"});
        for output in [vec![], vec![reasoning], vec![message(json!(null), "")]] {
            assert_eq!(failure(play(&[completed(&output)]).0), (Reason::Incomplete, "empty_response".into()));
        }
    }

    #[test]
    fn an_incomplete_response_says_why() {
        let incomplete = |details: Value| {
            let response = json!({"status": "incomplete", "incomplete_details": details});
            play(&[delta(0, "half"), json!({"type": "response.incomplete", "response": response})]).0
        };
        let reason = incomplete(json!({"reason": "max_output_tokens"}));
        assert_eq!(failure(reason), (Reason::Incomplete, "max_output_tokens".into()));
        assert_eq!(failure(incomplete(json!(null))), (Reason::Incomplete, "unknown".into()));
    }

    #[test]
    fn a_failure_in_the_stream_pauses_or_ends_the_run() {
        let limit = "subscription_sharing_usage_limit_exceeded";
        for event in [
            json!({"type": "response.failed", "response": {"error": {"code": limit, "message": "SECRET"}}}),
            json!({"type": "error", "code": limit, "message": "SECRET", "param": null}),
            json!({"type": "error", "error": {"type": "x", "code": limit, "message": "SECRET"}}),
        ] {
            let (end, shown) = play(&[delta(0, "half"), event]);
            let failure = end.unwrap().unwrap_err();
            assert_eq!((failure.reason, &*failure.code), (Reason::Paused, limit));
            assert!(!format!("{failure:?}{shown}").contains("SECRET"));
        }
        // A code is shown to people and hosts, so it has to look like one.
        for code in [json!(null), json!("Bad key sk-123"), json!("x".repeat(101)), json!("")] {
            let event = json!({"type": "response.failed", "response": {"error": {"code": code}}});
            assert_eq!(failure(play(&[event]).0), (Reason::Failed, "unknown".into()));
        }
    }

    #[test]
    fn what_is_new_is_ignored_and_what_is_broken_is_not() {
        let mut reply = Reply::default();
        for data in [r#"{"type":"response.some_new_event","delta":{"a":1}}"#, r#"{"no_type":1}"#, "[DONE]"] {
            assert!(reply.event(data.as_bytes(), &mut |_| panic!()).unwrap().is_none(), "{data}");
        }
        for data in ["{", r#"{"type":"response.output_text.delta","delta":7}"#, r#"{"type":"response.completed"}"#] {
            let failure = reply.event(data.as_bytes(), &mut |_| panic!()).unwrap_err();
            assert_eq!((failure.reason, &*failure.code), (Reason::Interrupted, "unreadable_response"), "{data}");
        }
        // A call without its ID could never be answered.
        let call = json!({"type": "function_call", "name": "check", "arguments": "{}"});
        let (end, _) = play(&[done(0, &call), completed(&[])]);
        assert_eq!(failure(end), (Reason::Interrupted, "unreadable_response".into()));
    }
}
