//! OpenAI's Responses API, the same for a ChatGPT plan and for an API key.
//!
//! A response counts once `response.completed` has arrived. Until then its text is on display and nothing more.

mod native;

pub use native::is_known_to as is_native;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde::ser::SerializeSeq;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::cancel::Cancel;
use crate::context::NOTE;
use crate::context::Room;
use crate::engine::{
    Call, Cause, Failure, Fate, Item, Naming, Native, Provider, REMARK, REPORT, Request, Rest, Sample, Served, Show,
    Told, Usage,
};
use crate::http::{self, Client, Trouble, is_harmless};
use crate::picture::{self, LEFT_OUT};
use crate::price::{self, Rates, Tariff};
use crate::provider::{
    Credential, EFFORTS, Facts, LIST_BYTES, LIST_TIME, Listed, Meaning, REMOVED, Removals, Thoughts, Traits, ask,
    naming, receive, rejection, tokens, unanswered, with_usage,
};
use crate::turn::Reason;
use crate::web::{self, Act, Counts, Marks, Stage, Web};

pub const FACTS: Facts = Facts {
    word: "openai",
    name: "OpenAI",
    api: "https://api.openai.com/v1",
    keys: "https://platform.openai.com/settings/organization/api-keys",
    billing: &["OpenAI API key"],
    models: &MODELS,
    // Its list says nothing about what a model can do, so nobody is kept from trying Persist.
    traits: |model| {
        let is_known = MODELS.iter().any(|(known, _)| *known == model);
        let efforts = EFFORTS.iter().filter(|_| is_known).map(|(effort, _)| (*effort).to_owned());
        let (context, output) = (is_known.then_some(1_050_000), is_known.then_some(128_000));
        let images = is_known.then_some(true);
        Traits { efforts: efforts.collect(), context, output, tools: true, images, ..Traits::default() }
    },
    tariff,
    effort: Some("medium"),
};

/// Beginning with what OpenAI recommends for everyday work and its other current ones.
const MODELS: [(&str, &str); 8] = [
    ("gpt-6.2-sol", "GPT-6.2 Sol"),
    ("gpt-6.3-astra", "GPT-6.3 Astra"),
    ("gpt-6.1-terra", "GPT-6.1 Terra"),
    ("gpt-6-luna", "GPT-6 Luna"),
    ("gpt-6.2-astra", "GPT-6.2 Astra"),
    ("gpt-6.1-sol", "GPT-6.1 Sol"),
    ("gpt-6-astra", "GPT-6 Astra"),
    ("gpt-6-sol", "GPT-6 Sol"),
];

/// From https://developers.openai.com/api/docs/pricing for the standard tier. `written` is the price for keeping
/// something in the cache for half an hour, which happens without anybody asking for it.
fn tariff(model: &str) -> Option<Tariff> {
    let (usual, long) = match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => ([8_000, 400, 10_000, 40_000], [16_000, 800, 20_000, 60_000]),
        "gpt-6.2-sol" | "gpt-6.1-sol" => ([2_000, 100, 2_500, 10_000], [4_000, 200, 5_000, 15_000]),
        "gpt-6.1-terra" => ([1_000, 50, 1_250, 5_000], [2_000, 100, 2_500, 7_500]),
        "gpt-6-luna" => ([100, 10, 125, 500], [200, 20, 250, 750]),
        "gpt-6-astra" => ([10_000, 1_000, 12_500, 50_000], [20_000, 2_000, 25_000, 75_000]),
        "gpt-6-sol" => ([2_000, 200, 2_500, 10_000], [4_000, 400, 5_000, 15_000]),
        _ => return None,
    };
    let rates = |[input, cached, written, output]: [i64; 4]| Rates::new(input, cached, written, output);
    // Another region has another address, and Lemma only uses the one that has none.
    Some(Tariff { usual: rates(usual), long: Some((272_000, rates(long))), regional: 100, search: price::SEARCH })
}

pub struct OpenAi {
    pub client: Arc<Client>,
    /// Such as `https://api.openai.com/v1`.
    pub api: String,
    pub model: String,
    pub effort: Option<&'static str>,
    pub instructions: &'static str,
    /// Missing if a plan pays.
    pub tariff: Option<Tariff>,
    pub credential: Box<dyn Credential>,
    /// Somebody wants to know what becomes of the model's thoughts.
    pub measures: bool,
    /// Whether OpenAI may keep the model at a question by itself here.
    pub native: bool,
}

impl Provider for OpenAi {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        show: &mut dyn FnMut(Show<'_>),
    ) -> Result<Sample, Failure> {
        let mut thoughts = self.measures.then(|| Box::new(sent(request.items)));
        let reply = self.exchange(request, cancel, show, thoughts.as_deref_mut());
        match reply {
            Ok(sample) => Ok(Sample { thoughts, ..sample }),
            // What has not left has taken nothing along.
            Err(failure) if failure.fate == Fate::Unsent => Err(failure),
            Err(failure) => Err(Failure { thoughts, ..failure }),
        }
    }

    fn measure(&mut self) {
        self.measures = true;
    }

    fn room(&self) -> Room {
        (FACTS.traits)(&self.model).room(self.instructions)
    }

    fn tariff(&self) -> Option<Tariff> {
        self.tariff
    }

    fn native(&self) -> Option<Native> {
        self.native.then_some(native::NATIVE)
    }

    /// Its guide describes both for its current models. Whether a plan can do it depends on the model and the account, and
    /// nothing but the answer to a question says so.
    fn searches(&self, web: Web) -> bool {
        web.is_on()
    }

    /// Its guide calls whatever comes before a call commentary, and an answer ends the reply.
    fn answers_beside_calls(&self) -> bool {
        false
    }

    fn is_timed(&self, items: &[Item]) -> bool {
        native::is_timed(items)
    }
}

impl OpenAi {
    fn exchange(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        show: &mut dyn FnMut(Show<'_>),
        thoughts: Option<&mut Thoughts>,
    ) -> Result<Sample, Failure> {
        let unsent = |failure| Failure { fate: Fate::Unsent, ..failure };
        if request.is_native && !self.native {
            return Err(unsent(Failure::new(Reason::Paused, "native_unsupported")));
        }
        let body = body(&self.model, self.effort, self.instructions, request);
        let url = format!("{}/responses", self.api);
        let bearer = self.credential.bearer(request.deadline, cancel).map_err(unsent)?;
        let body = Some(("application/json", body));
        let post = http::Request { url: &url, bearer: Some(&bearer), headers: &[], body };
        let response = ask(&self.client, post, request.deadline, cancel)?;
        if response.status == 401 {
            let failure = self.credential.rejected(&bearer, rejection(response, explain), request.deadline, cancel);
            return Err(Failure { fate: Fate::Rejected, ..failure });
        }
        if response.status != 200 {
            return Err(rejection(response, explain));
        }
        let mut reply = Reply { thoughts, is_native: request.is_native, ..Reply::default() };
        let result = receive(response, COMPLETED, show, &mut |event, show| reply.event(event, show));
        let web = reply.web();
        let result = result.map_err(|failure| Failure { web, ..failure });
        with_usage(result, reply.has_odd_usage)
    }
}

/// The thoughts that a request contains. This looks at what is there and copies nothing of it.
fn sent(items: &[Item]) -> Thoughts {
    let blocks = items.iter().filter_map(|item| if let Item::Model(blocks) = item { Some(blocks) } else { None });
    let (mut thoughts, all) = (Thoughts::default(), blocks.flatten().filter_map(|block| sealed(block)));
    for sealed in all {
        thoughts.sent += 1;
        thoughts.sealed += u32::from(sealed > 0);
        thoughts.sealed_bytes += sealed;
    }
    thoughts
}

/// How long the sealed part of a thought is, if this is one. Nothing if it has none.
fn sealed(item: &RawValue) -> Option<u64> {
    #[derive(Deserialize)]
    struct Thought<'a> {
        #[serde(borrow, default, rename = "type")]
        kind: Option<&'a RawValue>,
        #[serde(borrow, default)]
        encrypted_content: Option<&'a RawValue>,
    }
    let Thought { kind, encrypted_content } = serde_json::from_str(item.get()).ok()?;
    let is_thought = kind?.get() == "\"reasoning\"";
    // The marks around it do not count.
    let text = encrypted_content.map(RawValue::get).filter(|text| text.starts_with('"'));
    is_thought.then(|| text.map_or(0, |text| text.len() as u64 - 2))
}

/// What the provider says about thoughts that it has left out. The reasons are only counted, and those that have another
/// name than Lemma knows count together.
fn removals(report: Option<&Value>) -> Removals {
    let records = match report {
        None | Some(Value::Null) => return Removals::Unavailable,
        Some(Value::Array(records)) => records,
        Some(_) => return Removals::Malformed,
    };
    let mut counts = [0; REMOVED.len()];
    for record in records {
        let (Some(kind), Some(action)) = (record["type"].as_str(), record["action"].as_str()) else {
            return Removals::Malformed;
        };
        if (kind, action) == ("reasoning", "removed") {
            let known = REMOVED.iter().position(|reason| record["reason"] == *reason);
            counts[known.unwrap_or(REMOVED.len() - 1)] += 1;
        }
    }
    Removals::Known(counts)
}

/// What an error means that came instead of a stream.
fn explain(status: u16, error: &Value) -> Meaning {
    let code = error_field(error, "code");
    Meaning {
        pauses: matches!(status, 401 | 403 | 429) || code.is_some_and(is_pause),
        is_refusal: matches!(
            code,
            Some("subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable")
        ),
        code: match code {
            // Without any code this can be a key that may do nothing else. With an unknown one it can be anything.
            Some(code) if status == 403 => meant(code).unwrap_or("forbidden").into(),
            code => code.and_then(meant).map_or_else(|| format!("http_{status}").into(), Cow::Borrowed),
        },
        told: told(error, None),
    }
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
        let get = http::Request { url: &url, bearer: Some(&bearer), headers: &[], body: None };
        let response = client.send(get, Some(Instant::now() + LIST_TIME), cancel).map_err(unanswered)?;
        match response.status {
            200 => break response,
            401 => {
                let failure = credential.rejected(&bearer, rejection(response, explain), None, cancel);
                // Unlike a question, this may be asked twice.
                if failure.code != "sign_in_renewed" || !std::mem::take(&mut is_first) {
                    return Err(failure);
                }
            }
            _ => return Err(rejection(response, explain)),
        }
    };
    let list = response.bytes(LIST_BYTES).map_err(unanswered)?;
    let list = serde_json::from_slice(&list).map_err(|_| unanswered(Trouble::Broken))?;
    let listed: Vec<Listed> = match list {
        List::Plan { models } => models
            .into_iter()
            .filter(|model| model.visibility.as_deref() == Some("list"))
            .map(|model| Listed { id: model.slug, name: model.display_name, traits: None })
            .collect(),
        List::Key { data } => data.into_iter().map(|model| Listed { id: model.id, name: None, traits: None }).collect(),
    };
    Ok(listed.into_iter().filter(|model| is_harmless(&model.id)).collect())
}

fn body(model: &str, effort: Option<&str>, instructions: &str, request: &Request<'_>) -> Vec<u8> {
    #[derive(Serialize)]
    struct Body<'a> {
        model: &'a str,
        input: Input<'a>,
        store: bool,
        stream: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<Reasoning<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_output_tokens: Option<u64>,
        /// Without it a project can have chosen another tier for everything, at another price.
        #[serde(skip_serializing_if = "Option::is_none")]
        service_tier: Option<&'a str>,
        /// The tools stay where they are, so everything that was read before can be found again.
        #[serde(skip_serializing_if = "Option::is_none")]
        tool_choice: Option<&'a str>,
        /// Only what runs at OpenAI. Everything else is offered where it belongs in the history.
        #[serde(skip_serializing_if = "Option::is_none")]
        tools: Option<[Hosted<'a>; 1]>,
        /// The addresses of what a search has brought come only if somebody asks for them. The thoughts come without it as
        /// well, but nobody says that they still do for whoever asks for something else.
        #[serde(skip_serializing_if = "Option::is_none")]
        include: Option<&'a [&'a str]>,
        /// This is only for a question that OpenAI itself keeps the model at.
        #[serde(skip_serializing_if = "Option::is_none")]
        max_tool_calls: Option<u64>,
    }
    #[derive(Serialize)]
    #[serde(untagged)]
    enum Reasoning<'a> {
        Fixed { effort: &'a str },
        Native(&'a RawValue),
    }
    #[derive(Serialize)]
    struct Hosted<'a> {
        r#type: &'a str,
        /// Whether a search may fetch anything, or has to do with what OpenAI has kept.
        #[serde(skip_serializing_if = "Option::is_none")]
        external_web_access: Option<bool>,
    }
    let is_native = request.is_native;
    let reasoning = match effort {
        // The two exclude each other.
        _ if is_native => Some(Reasoning::Native(serde_json::from_str(native::SETTINGS).expect("it is JSON"))),
        effort => effort.map(|effort| Reasoning::Fixed { effort }),
    };
    let (max_output_tokens, service_tier) = (request.output, request.output.map(|_| "default"));
    let input = Input { instructions, items: request.items, sees: (FACTS.traits)(model).images == Some(true) };
    let has_tools = || request.items.iter().any(|item| matches!(item, Item::Offer(_)));
    let tool_choice = (request.only_words && has_tools()).then_some("none");
    let (store, stream) = (false, true);
    let hosted = |r#type, external_web_access| Some([Hosted { r#type, external_web_access }]);
    const SOUGHT: [&str; 2] = ["reasoning.encrypted_content", "web_search_call.action.sources"];
    // A model that does not think can turn down a request that asks for its thoughts.
    let sought = if effort.is_some() { &SOUGHT[..] } else { &SOUGHT[1..] };
    let (tools, include) = match request.web {
        _ if is_native => (hosted("clock", None), Some(&["reasoning.encrypted_content"][..])),
        Web::Off => (None, None),
        web => (hosted("web_search", Some(web == Web::Live)), Some(sought)),
    };
    let body = Body {
        model,
        input,
        store,
        stream,
        reasoning,
        max_output_tokens,
        service_tier,
        tool_choice,
        tools,
        include,
        max_tool_calls: is_native.then_some(native::LOOKS),
    };
    serde_json::to_vec(&body).expect("plain data")
}

/// The whole conversation. The server keeps none of it.
struct Input<'a> {
    instructions: &'a str,
    items: &'a [Item],
    /// The model takes pictures.
    sees: bool,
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
            FunctionCallOutput { call_id: &'a str, output: Words<'a> },
        }
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Words<'a> {
            All(&'a str),
            Parts([Part<'a>; 2]),
        }
        #[derive(Serialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Part<'a> {
            InputText { text: &'a str },
            InputImage { image_url: String },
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
        let first_shown = if self.sees { picture::first_shown(self.items) } else { self.items.len() };
        for (place, item) in self.items.iter().enumerate() {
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
                Item::Result { call, output, picture, .. } => {
                    let more = picture.as_ref().map(|picture| match &*picture.data {
                        data if place >= first_shown && !data.is_empty() => {
                            Part::InputImage { image_url: picture.url() }
                        }
                        _ => Part::InputText { text: LEFT_OUT },
                    });
                    let words = |more| Words::Parts([Part::InputText { text: output }, more]);
                    let output = more.map_or(Words::All(output), words);
                    input.serialize_element(&Entry::FunctionCallOutput { call_id: call, output })?;
                }
            }
        }
        input.end()
    }
}

/// One response while it arrives.
#[derive(Default)]
struct Reply<'a> {
    /// Finished output items by their place in the output, exactly as they came.
    items: BTreeMap<usize, Box<RawValue>>,
    /// The items whose text is on display.
    shown: Vec<usize>,
    /// For the text of each item, by its place.
    marks: BTreeMap<usize, Marks>,
    /// Missing if nobody wants to know.
    thoughts: Option<&'a mut Thoughts>,
    /// Like [`Course::has_odd_usage`].
    has_odd_usage: bool,
    is_native: bool,
    /// The searches and pages that somebody has been told of, by their places. Those are true that have ended.
    looked: BTreeMap<usize, bool>,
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
    ReasoningDeadline {
        #[serde(default)]
        deadline: Value,
    },
    WebSearchCall,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Part {
    text: Option<String>,
    refusal: Option<String>,
}

impl Reply<'_> {
    /// Takes one event and returns the complete response with the last one.
    fn event(&mut self, data: &[u8], show: &mut dyn FnMut(Show<'_>)) -> Result<Option<Sample>, Failure> {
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
            usage: Option<Value>,
            model: Option<String>,
            service_tier: Option<String>,
            reasoning: Option<Value>,
            /// Whatever is wrong with this is no reason to give up an answer.
            input_transformations: Option<Box<RawValue>>,
        }
        if data == b"[DONE]" {
            return Ok(None);
        }
        let Kind { kind } = serde_json::from_slice(data).map_err(unreadable)?;
        match &*kind {
            "response.output_text.delta" | "response.refusal.delta" => {
                let Delta { output_index, delta } = parse(data)?;
                self.show(output_index, &delta, show);
            }
            // The other events about a search say nothing more than these two.
            "response.output_item.added" => {
                if let Ok(Done { output_index, item }) = parse(data) {
                    self.look(output_index, &item, true, show);
                }
            }
            "response.output_item.done" => {
                let Done { output_index, item } = parse(data)?;
                self.keep(output_index, item, show)?;
            }
            COMPLETED => {
                // Nobody can read it, but the provider has said that this is all.
                let Completed { response } = parse(data).map_err(|failure| Failure { fate: Fate::Ended, ..failure })?;
                // Only the end of a response says what it has cost. Numbers before that would count some of it twice.
                let served = served(response.service_tier.as_deref());
                self.has_odd_usage = is_odd(response.usage.as_ref());
                let usage = response.usage.as_ref().and_then(usage).map(|usage| Usage { served, ..usage });
                let report = || match response.input_transformations.map(|report| serde_json::from_str(report.get())) {
                    None => Removals::Unavailable,
                    Some(report) => report.map_or(Removals::Malformed, |report| removals(Some(&report))),
                };
                self.hear(report, response.reasoning.as_ref());
                let effort = response.reasoning.and_then(|how| how["effort"].as_str().map(str::to_owned));
                let mut rest = response.output.into_iter().flatten().enumerate();
                let kept = rest.try_for_each(|(index, item)| match self.items.contains_key(&index) {
                    true => Ok(()),
                    false => self.keep(index, item, show),
                });
                if let Some(thoughts) = &mut self.thoughts {
                    thoughts.returned = Some(self.items.values().filter(|item| sealed(item).is_some()).count() as u32);
                }
                return match kept.and_then(|()| self.finish()) {
                    Ok(sample) => Ok(Some(Sample { usage, model: response.model, effort, ..sample })),
                    Err(failure) => Err(Failure { fate: Fate::Ended, usage: usage.map(Box::new), ..failure }),
                };
            }
            "response.incomplete" => {
                let event: Value = parse(data)?;
                self.hear_event(&event);
                let details = event.pointer("/response/incomplete_details").unwrap_or_default();
                let known = |name: &str| INCOMPLETE.into_iter().find(|known| *known == name);
                let code = details["reason"].as_str().and_then(known).unwrap_or("unknown");
                let is_broken = !details.is_null() && !details.is_object();
                let naming = naming(details.get("reason"), |name| known(name).is_some());
                let naming = if is_broken { Naming::Malformed } else { naming };
                let (name, kind, parameter, cause) = (Some("response.incomplete"), None, None, None);
                let told = Told { event: name, code: naming, kind, parameter, cause };
                let failure = Failure::new(Reason::Incomplete, code);
                // Hours of work can be complete although the response is not.
                let goes_on = self.is_native && ["reasoning_deadline_exceeded", "max_output_tokens"].contains(&code);
                if goes_on {
                    self.catch_up(&event["response"]["output"], show);
                }
                let (rest, refused) = if goes_on { self.rest() } else { (None, false) };
                // Whoever has declined does not get the same question again.
                let failure = if refused { Failure::new(Reason::Refused, "refusal") } else { failure };
                let rest = rest.map(Box::new);
                return Err(ended(&event, Failure { told: Some(Box::new(told)), rest, ..failure }));
            }
            "response.failed" | "error" => {
                let name = if kind == "error" { "error" } else { "response.failed" };
                let event: Value = parse(data)?;
                self.hear_event(&event);
                let code = error_field(&event, "code").unwrap_or_default();
                let reason = if is_pause(code) { Reason::Paused } else { Reason::Failed };
                let failure = Failure::new(reason, meant(code).unwrap_or("unknown"));
                return Err(ended(&event, Failure { told: Some(Box::new(told(&event, Some(name)))), ..failure }));
            }
            _ => {}
        }
        Ok(None)
    }

    fn hear_event(&mut self, event: &Value) {
        let response = &event["response"];
        self.has_odd_usage = is_odd(response.get("usage"));
        self.hear(|| removals(response.get("input_transformations")), response.get("reasoning"));
    }

    /// Takes down what became of earlier thoughts, if anybody wants to know.
    fn hear(&mut self, removals: impl FnOnce() -> Removals, how: Option<&Value>) {
        if let Some(thoughts) = &mut self.thoughts {
            thoughts.removals = removals();
            thoughts.context = match how.and_then(|how| how["context"].as_str()) {
                Some("all_turns") => Some("all_turns"),
                Some("current_turn") => Some("current_turn"),
                other => other.map(|_| "other"),
            };
        }
    }

    fn show(&mut self, index: usize, piece: &str, show: &mut dyn FnMut(Show<'_>)) {
        let mut text = String::with_capacity(piece.len());
        self.marks.entry(index).or_default().push(piece, &mut text);
        if text.is_empty() {
            return;
        }
        if self.shown.last() != Some(&index) {
            if !self.shown.is_empty() {
                show(Show::Text("\n\n"));
            }
            self.shown.push(index);
        }
        show(Show::Text(&text));
    }

    /// Tells of a search or a page once when it begins and once when it has ended.
    fn look(&mut self, index: usize, item: &RawValue, has_begun: bool, show: &mut dyn FnMut(Show<'_>)) {
        let is_known = |ended: &bool| *ended || has_begun;
        if !item.get().contains("\"web_search_call\"") || self.looked.get(&index).is_some_and(is_known) {
            return;
        }
        let act = serde_json::from_str(item.get()).ok().and_then(|item| web::act(&item, &mut Vec::new()));
        if let Some(act) = act {
            self.looked.insert(index, !has_begun);
            show(Show::Web(&if has_begun { Act { stage: Stage::Begun, ..act } } else { act }));
        }
    }

    /// What the provider has looked at. Of whatever has not ended, nobody knows more than that it had begun.
    fn web(&self) -> Option<Box<Counts>> {
        let ended = self.items.values().filter(|item| item.get().contains("\"web_search_call\""));
        let mut counts = Counts::default();
        for act in ended.filter_map(|item| web::act(&serde_json::from_str(item.get()).ok()?, &mut Vec::new())) {
            counts.count(&act);
        }
        counts.others += self.looked.iter().filter(|(index, _)| !self.items.contains_key(index)).count() as u32;
        Some(counts).filter(Counts::is_any).map(Box::new)
    }

    fn keep(&mut self, index: usize, item: Box<RawValue>, show: &mut dyn FnMut(Show<'_>)) -> Result<(), Failure> {
        if let Output::Message { content, .. } = parse(item.get().as_bytes())?
            && !self.shown.contains(&index)
        {
            self.marks.remove(&index);
            self.show(index, &words(&content), show);
        }
        self.look(index, &item, false, show);
        self.items.insert(index, item);
        Ok(())
    }

    /// Takes over what only the end of a response has. An item that does not say how far it has come may have broken off.
    fn catch_up(&mut self, output: &Value, show: &mut dyn FnMut(Show<'_>)) {
        for (index, item) in output.as_array().into_iter().flatten().enumerate() {
            if item["status"].is_string()
                && !self.items.contains_key(&index)
                && let Ok(item) = serde_json::value::to_raw_value(item)
            {
                let _ = self.keep(index, item, show);
            }
        }
    }

    /// What is there of a response that is not complete, without anything that broke off, and whether it is a refusal.
    fn rest(&mut self) -> (Option<Rest>, bool) {
        #[derive(Deserialize)]
        struct Part<'a> {
            #[serde(borrow, default)]
            status: Option<&'a RawValue>,
        }
        let has_declined = self.read().is_ok_and(|sample| sample.refused);
        self.items.retain(|_, item| {
            let part: Option<Part<'_>> = serde_json::from_str(item.get()).ok();
            part.is_some_and(|part| part.status.is_none_or(|status| status.get() == "\"completed\""))
        });
        let replay: Vec<_> = self.items.values().map(|item| item.get().to_owned()).collect();
        let Sample { calls, cutoff, refused, .. } = self.read().unwrap_or_default();
        // Of a refusal that broke off, nothing goes back either.
        let is_whole = refused || !has_declined;
        (Some(Rest { replay, calls, cutoff }).filter(|rest| is_whole && !rest.replay.is_empty()), has_declined)
    }

    fn finish(&mut self) -> Result<Sample, Failure> {
        let sample = self.read()?;
        if sample.text.is_empty() && sample.calls.is_empty() && !sample.refused {
            return Err(Failure::new(Reason::Incomplete, "empty_response"));
        }
        let web = self.web().map(|counts| *counts).unwrap_or_default();
        Ok(Sample { replay: std::mem::take(&mut self.items).into_values().collect(), web, ..sample })
    }

    /// What the finished items say.
    fn read(&self) -> Result<Sample, Failure> {
        let (mut answer, mut unmarked, mut remarks) = (String::new(), String::new(), String::new());
        let (mut calls, mut refused, mut cutoff) = (Vec::new(), false, None);
        // How much unmarked text there is before the last search, and the most of it between two of them.
        let (mut before, mut most) = (0, 0);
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
                    let words = words(&content);
                    if !target.is_empty() && !words.is_empty() {
                        target.push_str("\n\n");
                    }
                    target.push_str(&words);
                }
                Output::FunctionCall { call_id, name, arguments } => calls.push(Call { id: call_id, name, arguments }),
                Output::ReasoningDeadline { deadline } => {
                    cutoff = deadline.as_str().and_then(native::moment).or(cutoff)
                }
                Output::WebSearchCall => {
                    most = most.max(unmarked[before..].trim().len());
                    before = unmarked.len();
                }
                Output::Other => {}
            }
        }
        // What somebody says before they look something up is not what they report on afterwards, unless it is more than a
        // remark. Many remarks are not more than that either.
        if before > 0 && most <= REMARK && !calls.is_empty() && unmarked[before..].trim().is_empty() {
            remarks.push_str(&std::mem::take(&mut unmarked));
        }
        // Whoever asks for a check is not done, so unmarked text next to that is a remark. Neither a report nor a note
        // asks for anything.
        let asks = |call: &Call| ![REPORT.name, NOTE.name].contains(&&*call.name);
        let said = answer.len() + unmarked.len() + remarks.len();
        let text = if !answer.is_empty() || calls.iter().any(asks) {
            answer
        } else if !unmarked.is_empty() || !calls.is_empty() {
            unmarked
        } else {
            remarks
        };
        let remarks = said - text.len();
        Ok(Sample { text, refused, remarks, calls, cutoff, ..Sample::default() })
    }
}

/// A response that did not become an answer, with what it has cost all the same.
fn ended(event: &Value, failure: Failure) -> Failure {
    let served = served(event.pointer("/response/service_tier").and_then(Value::as_str));
    let usage = event.pointer("/response/usage").and_then(usage).map(|usage| Box::new(Usage { served, ..usage }));
    Failure { fate: Fate::Ended, usage, ..failure }
}

/// Every tier has prices of its own, and a project can have chosen one for everything.
fn served(tier: Option<&str>) -> Served {
    if matches!(tier, None | Some("default")) { Served::Usual } else { Served::Otherwise }
}

/// Whether there is something in the usage, or in its place, that makes no sense.
fn is_odd(value: Option<&Value>) -> bool {
    let Some(value) = value.filter(|value| !value.is_null()) else { return false };
    let is_given = |path: &str| value.pointer(path).is_some_and(|count| !count.is_null());
    let details = [
        "/input_tokens_details/cached_tokens",
        "/input_tokens_details/cache_write_tokens",
        "/output_tokens_details/reasoning_tokens",
    ];
    let is_something_else =
        |path: &str| value.pointer(path).is_some_and(|details| !details.is_null() && !details.is_object());
    match usage(value) {
        Some(Usage { cached, written, reasoning, .. }) => {
            details.into_iter().zip([cached, written, reasoning]).any(|(path, count)| is_given(path) && count.is_none())
                || ["/input_tokens_details", "/output_tokens_details"].into_iter().any(is_something_else)
        }
        None => !value.is_object() || ["/input_tokens", "/output_tokens"].into_iter().chain(details).any(is_given),
    }
}

/// Reads what a response has used. If anything about it is odd, it counts as unknown and never as nothing.
fn usage(value: &Value) -> Option<Usage> {
    let count = |path: &str| value.pointer(path).and_then(tokens);
    let (input, output) = (count("/input_tokens")?, count("/output_tokens")?);
    let cached = count("/input_tokens_details/cached_tokens").filter(|cached| *cached <= input);
    let written = count("/input_tokens_details/cache_write_tokens").filter(|written| *written <= input);
    let reasoning = count("/output_tokens_details/reasoning_tokens").filter(|reasoning| *reasoning <= output);
    Some(Usage { input, cached, written, output, reasoning, served: Served::Usual })
}

/// What a person sees of it.
fn words(content: &[Part]) -> String {
    let (mut marks, mut text) = (Marks::default(), String::new());
    let parts = content.iter().filter_map(|part| part.text.as_deref().or(part.refusal.as_deref()));
    parts.for_each(|part| marks.push(part, &mut text));
    text
}

fn parse<T: DeserializeOwned>(data: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(data).map_err(unreadable)
}

fn unreadable(_: serde_json::Error) -> Failure {
    Failure::new(Reason::Interrupted, "unreadable_response")
}

/// A field of an error, wherever this kind of message keeps it. Nobody knows what a server puts there: it can quote what
/// the user wrote or part of their key. So this is only for comparisons, and nothing of it is ever shown.
pub(crate) fn error_field<'a>(error: &'a Value, name: &str) -> Option<&'a str> {
    error_value(error, name)?.as_str()
}

/// The same, whatever it is.
fn error_value<'a>(error: &'a Value, name: &str) -> Option<&'a Value> {
    ["/response/error/", "/error/", "/"].iter().find_map(|place| error.pointer(&format!("{place}{name}")))
}

/// What an error says about itself, without anything that is only the server's.
fn told(error: &Value, event: Option<&'static str>) -> Told {
    let is_odd = |place: &str| error.pointer(place).is_some_and(|error| !error.is_null() && !error.is_object());
    let code = match error_value(error, "code") {
        None if !error.is_object() || is_odd("/response/error") || is_odd("/error") => Naming::Malformed,
        code => naming(code, |code| known(code).is_some()),
    };
    let kind = error_field(error, "type").and_then(|kind| TYPES.into_iter().find(|known| *known == kind));
    let parameter = error_field(error, "param").filter(|name| is_field(name)).map(str::to_owned);
    let cause = cause(error, code, kind, parameter.as_deref());
    Told { event, code, kind, parameter, cause }
}

/// What an error is about if its code does not say so. OpenAI documents that `invalid_prompt` can be a policy or a mistake,
/// and that only the message tells which. It does not document the words. These are the ones that users have reported.
fn cause(error: &Value, code: Naming, kind: Option<&str>, parameter: Option<&str>) -> Option<Cause> {
    let is_prompt = error_field(error, "code") == Some("invalid_prompt");
    let is_general = matches!(error_field(error, "code"), Some("invalid_type" | "invalid_value" | "unsupported_value"));
    let speaks_for_itself =
        !is_prompt && (code == Naming::Known || error_field(error, "code").and_then(meant).is_some());
    if speaks_for_itself && !is_general {
        return None;
    }
    let message = error_field(error, "message").unwrap_or_default().to_ascii_lowercase();
    let says = |words: &str| message.contains(words);
    let is_policy = says("polic");
    if says("usage polic") || says("flagged") || is_policy && says("violat") {
        return Some(Cause::Policy);
    }
    if speaks_for_itself {
        return None;
    }
    // The whole input, or a whole item of it, can be named for what it says.
    let is_field = |name: &str| !name.starts_with("input") || name.contains('.');
    let is_mistake = parameter.is_some_and(is_field) && !is_policy && !says("violat");
    // Without a type that Lemma knows it could be this kind of error, as soon as it says anything about the request.
    let is_new = error_field(error, "type").is_some_and(|kind| !["error", "response.failed"].contains(&kind));
    let says_something = is_new || is_policy || says("violat") || error_field(error, "param").is_some();
    let could_be_invalid = is_prompt || kind.map_or(says_something, |kind| kind == "invalid_request_error");
    could_be_invalid.then_some(if is_mistake { Cause::Input } else { Cause::Unknown })
}

/// The event that makes a response complete.
const COMPLETED: &str = "response.completed";

/// Why a response can end without being complete.
const INCOMPLETE: [&str; 5] =
    ["max_output_tokens", "max_messages", "content_filter", "steered", "reasoning_deadline_exceeded"];

/// The kinds of errors that OpenAI documents.
const TYPES: [&str; 4] = ["invalid_request_error", "rate_limit_error", "server_error", "service_unavailable_error"];

/// The codes that OpenAI documents or uses in its own clients, or that Lemma can explain. Failures with any other code are
/// named after their status, and `forbidden` is a 403 with a code that means nothing to Lemma. That a code is in here only
/// gives it a name. What Lemma does about it is decided elsewhere.
const CODES: [&str; 44] = [
    "api_key_spend_limit_exceeded",
    "array_above_max_length",
    "bio_policy",
    "chatpass_v2_invalid_authorization_context",
    "chatpass_v2_scope_not_authorized",
    "content_policy_violation",
    "context_length_exceeded",
    "credit_balance_exhausted",
    "cyber_policy",
    "data_residency_mismatch",
    "inference_hook_denied",
    "insufficient_permissions",
    "insufficient_quota",
    "invalid_api_key",
    "invalid_encrypted_content",
    "invalid_json_schema",
    "invalid_prompt",
    "invalid_type",
    "invalid_value",
    "misalignment_policy_violation",
    "missing_required_parameter",
    "missing_scope",
    "model_not_found",
    "organization_spend_limit_exceeded",
    "organization_usage_limit_exceeded",
    "policy_capacity_unavailable",
    "project_spend_limit_exceeded",
    "rate_limit_exceeded",
    "request_timeout",
    "server_error",
    "server_is_overloaded",
    "slow_down",
    "string_above_max_length",
    "subscription_sharing_invalid_user",
    "subscription_sharing_route_not_supported",
    "subscription_sharing_unsupported_capability",
    "subscription_sharing_usage_limit_exceeded",
    "subscription_sharing_usage_unavailable",
    "subscription_sharing_user_not_eligible",
    "subscription_sharing_user_unavailable",
    "unknown_parameter",
    "unsupported_country_region_territory",
    "unsupported_parameter",
    "unsupported_value",
];

/// Lemma's own copy of a code, if it knows it.
fn known(code: &str) -> Option<&'static str> {
    CODES.into_iter().find(|known| *known == code)
}

/// What a code stands for. A policy can be new, but whoever names one does not want to work on this.
fn meant(code: &str) -> Option<&'static str> {
    known(code).or_else(|| code.contains("policy").then_some("content_policy_violation"))
}

/// Whether this is the name of a field in Lemma's requests, such as `input[1].tools`. That includes what is in the items of
/// a model, because those go back with every request.
fn is_field(name: &str) -> bool {
    const FIELDS: [&str; 43] = [
        "action",
        "annotations",
        "arguments",
        "call_id",
        "content",
        "deadline",
        "description",
        "effort",
        "encrypted_content",
        "end_index",
        "experimental",
        "external_web_access",
        "id",
        "include",
        "input",
        "logprobs",
        "max_output_tokens",
        "max_tool_calls",
        "model",
        "name",
        "output",
        "parameters",
        "pattern",
        "persistent",
        "phase",
        "queries",
        "query",
        "reasoning",
        "role",
        "service_tier",
        "sources",
        "start_index",
        "status",
        "store",
        "stream",
        "strict",
        "summary",
        "text",
        "title",
        "tool_choice",
        "tools",
        "type",
        "url",
    ];
    let is_part = |part: &str| {
        let (field, index) = part.split_once('[').unwrap_or((part, "0]"));
        let index = index.strip_suffix(']').unwrap_or_default();
        FIELDS.contains(&field) && (1..=4).contains(&index.len()) && index.bytes().all(|byte| byte.is_ascii_digit())
    };
    name.len() <= 100 && name.split('.').all(is_part)
}

/// Whether the user can go on once their plan, account or key allows it again. A code that Lemma has never heard of can
/// still belong to a family that says so.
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
    use crate::picture::Picture;
    use serde_json::{Value, json};

    fn raw(json: &str) -> Box<RawValue> {
        RawValue::from_string(json.to_owned()).unwrap()
    }

    fn request(items: &[Item]) -> Request<'_> {
        Request { items, deadline: None, output: None, only_words: false, is_native: false, web: Web::Off }
    }

    /// The words are the ones that users have reported. Nothing but the verdict is left of them.
    #[test]
    fn a_policy_is_told_from_a_mistake_only_if_something_says_so() {
        const FLAGGED: &str =
            "Invalid prompt: your prompt was flagged as potentially violating our usage policy. Please try again.";
        const WRONG: &str = "Invalid value: 'SECRET'. Supported values are: 'a' and 'b'.";
        let (prompt, new) = (json!("invalid_prompt"), json!("a_new_one"));
        let (policy, input, unknown) = (Some(Cause::Policy), Some(Cause::Input), Some(Cause::Unknown));
        for (code, message, parameter, expected) in [
            (&prompt, json!(FLAGGED), json!(null), policy),
            (&prompt, json!(FLAGGED.to_uppercase()), json!("input"), policy),
            (&prompt, json!("This content may violate our Usage Policies."), json!("input[2].content"), policy),
            (&prompt, json!(WRONG), json!("input[2].content"), input),
            (&prompt, json!(WRONG), json!("reasoning.effort"), input),
            // It names something, but what it has against that can still be what it says.
            (&prompt, json!(WRONG), json!("input"), unknown),
            (&prompt, json!(WRONG), json!("input[2]"), unknown),
            (&prompt, json!("This violates something."), json!("input[2].content"), unknown),
            (&prompt, json!("This prompt was rejected."), json!(null), unknown),
            // A field with another name says nothing, and neither does what is not even text.
            (&prompt, json!(WRONG), json!("input[2].SECRET"), unknown),
            (&prompt, json!(null), json!(null), unknown),
            (&prompt, json!(["flagged", "policy"]), json!(["input[2].content"]), unknown),
            (&prompt, json!(""), json!(""), unknown),
            // Without a code that Lemma knows, the same is worth knowing.
            (&new, json!(FLAGGED), json!(null), policy),
            (&json!(null), json!(FLAGGED), json!(null), policy),
            (&json!(7), json!(FLAGGED), json!(null), policy),
            (&new, json!(WRONG), json!("input[2].content"), input),
            (&new, json!(WRONG), json!(null), unknown),
            // This is how a client of OpenAI itself words a policy that came without a code.
            (
                &json!(null),
                json!("This request has been flagged for possible cybersecurity risk."),
                json!(null),
                policy,
            ),
            // A code that only says what kind of mistake it is can stand for a policy as well.
            (&json!("invalid_value"), json!(FLAGGED), json!("input[2].content"), policy),
            (&json!("invalid_value"), json!(WRONG), json!("input[2].content"), None),
            // Every other code speaks for itself.
            (&json!("invalid_encrypted_content"), json!(FLAGGED), json!(null), None),
            (&json!("cyber_policy"), json!(FLAGGED), json!(null), None),
            (&json!("a_new_policy"), json!(FLAGGED), json!(null), None),
            (&json!("server_error"), json!(FLAGGED), json!(null), None),
        ] {
            let error = json!({"type": "invalid_request_error", "code": code, "message": message, "param": parameter});
            for whole in [
                json!({"error": error}),
                json!({"type": "error", "error": error}),
                json!({"type": "response.failed", "response": {"error": error}}),
            ] {
                let told = told(&whole, None);
                assert_eq!(told.cause, expected, "{whole}");
                assert!(!format!("{told:?}").contains("SECRET"), "{told:?}");
            }
        }
        // The form without an object of its own has no type, and neither does a server that has failed.
        let flat =
            |code: &str, message: &str| told(&json!({"type": "error", "code": code, "message": message}), None).cause;
        assert_eq!((flat("invalid_prompt", FLAGGED), flat("invalid_prompt", "")), (policy, unknown));
        assert_eq!((flat("a_new_one", FLAGGED), flat("a_new_one", "")), (policy, None));
        for nothing in
            [json!(null), json!("flagged by a policy"), json!({}), json!({"error": null}), json!({"error": "x"})]
        {
            assert_eq!(told(&nothing, None).cause, None, "{nothing}");
        }
    }

    #[test]
    fn only_what_lemma_knows_is_named() {
        assert_eq!(known("insufficient_quota"), Some("insufficient_quota"));
        for code in ["", "Insufficient_quota", "insufficient_quota ", "subscription_sharing_new", "secret"] {
            assert_eq!(known(code), None, "{code}");
        }
        let own =
            ["model", "tool_choice", "reasoning.effort", "input[1].tools[20].name", "input[1234]", "service_tier"];
        // The items of the model go back as they are, so an error can also be about what is in those.
        let of_the_model =
            ["input[8].encrypted_content", "input[9].phase", "input[9].content[0].annotations", "input[9].id"];
        let native = ["reasoning.experimental.persistent.deadline", "include[0]", "max_tool_calls", "tools[0].type"];
        for name in own.into_iter().chain(of_the_model).chain(native) {
            assert!(is_field(name), "{name}");
        }
        let others = [
            "",
            "secret",
            "model.",
            "model.secret",
            "input[]",
            "input[12345]",
            "input[1]x",
            "input[a]",
            "[1]",
            "input]",
        ];
        let long = ["input[1234]"; 10].join(".");
        for name in others.into_iter().chain([&*long]) {
            assert!(!is_field(name), "{name}");
        }
    }

    #[test]
    fn a_picture_stands_next_to_the_words_of_its_result() {
        let picture = |side| {
            let told = crate::picture::tests::told("image/png", &crate::picture::tests::png(side, 20));
            Picture::read(&told, side.into(), 20).unwrap()
        };
        let result = |call: u32, picture: Picture| Item::Result {
            call: format!("c{call}"),
            output: format!("page {call}"),
            failed: false,
            picture: Some(Arc::new(picture)),
        };
        let items: Vec<Item> = (1..=9).map(|call| result(call, picture(call))).collect();
        let parts = |model: &str, items: &[Item]| {
            let body = serde_json::from_slice::<Value>(&body(model, None, "", &request(items))).unwrap();
            body["input"].as_array().unwrap()[1..].iter().map(|item| item["output"].clone()).collect::<Vec<_>>()
        };
        let seen = |call: u32| json!({"type": "input_image", "image_url": picture(call).url()});
        let gone = json!({"type": "input_text", "text": LEFT_OUT});
        for (place, output) in parts("gpt-6-sol", &items).iter().enumerate() {
            let call = place as u32 + 1;
            let more = if call <= 4 { gone.clone() } else { seen(call) };
            assert_eq!(*output, json!([{"type": "input_text", "text": format!("page {call}")}, more]));
        }
        // Nobody knows whether this one could take it.
        assert!(parts("gpt-x", &items).iter().all(|output| output[1] == gone));
        // What the store has not brought along is not there.
        let old = Picture { data: String::new(), ..picture(1) };
        assert_eq!(parts("gpt-6-sol", &[result(1, old)])[0][1], gone);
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
            Item::Result { call: "c1".into(), output: "accepted".into(), failed: false, picture: None },
            Item::Guidance("note".into()),
        ];
        let body = body("gpt-x", Some("high"), "be brief", &request(&items));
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
    fn a_request_for_words_only_leaves_everything_else_as_it_was() {
        let tool = Tool { name: "note", about: "Notes.", schema: r#"{"type":"object","properties":{}}"# };
        let items = [Item::User("prove it".into()), Item::Offer(tool), Item::Guidance("go on".into())];
        let send = |items: &[Item], only_words| {
            let request = Request { only_words, ..request(items) };
            String::from_utf8(body("gpt-x", Some("high"), "", &request)).unwrap()
        };
        let (free, bound) = (send(&items, false), send(&items, true));
        assert!(!free.contains("tool_choice"));
        // It comes last, and the tools stay. What was read before can be found again.
        assert_eq!(bound, format!(r#"{},"tool_choice":"none"}}"#, free.strip_suffix('}').unwrap()));
        // Without any tools there is nothing to choose from.
        assert_eq!(send(&items[..1], true), send(&items[..1], false));
    }

    #[test]
    fn a_search_is_offered_only_if_somebody_allows_it_and_changes_nothing_else() {
        let tool = Tool { name: "note", about: "Notes.", schema: r#"{"type":"object","properties":{}}"# };
        let items = [Item::User("prove it".into()), Item::Offer(tool)];
        let send = |web| {
            let request = Request { web, ..request(&items) };
            String::from_utf8(body("gpt-x", Some("high"), "be brief", &request)).unwrap()
        };
        let off = send(Web::Off);
        for word in ["web", "\"tools\":[{\"type\":\"web", "include", "external"] {
            assert!(!off.contains(word), "{word}");
        }
        for (web, is_live) in [(Web::Live, true), (Web::Cached, false)] {
            // It comes last, so everything before it is what it would have been.
            let more = format!(
                r#""tools":[{{"type":"web_search","external_web_access":{is_live}}}],"include":["reasoning.encrypted_content","web_search_call.action.sources"]"#
            );
            assert_eq!(send(web), format!("{},{more}}}", off.strip_suffix('}').unwrap()));
        }
        // A native question has the clock and nothing else.
        let native = Request { web: Web::Live, is_native: true, ..request(&items) };
        let native = String::from_utf8(body("gpt-x", None, "", &native)).unwrap();
        assert!(!native.contains("web_search") && native.contains("clock"));
    }

    fn looking(id: &str, status: &str, action: Value) -> Value {
        json!({"type": "web_search_call", "id": id, "status": status, "action": action})
    }

    fn added(index: u32, item: &Value) -> Value {
        json!({"type": "response.output_item.added", "output_index": index, "item": item})
    }

    #[test]
    fn a_search_shows_when_it_begins_and_when_it_ends_and_goes_back_as_it_came() {
        let search = looking(
            "ws_1",
            "completed",
            json!({"type": "search", "query": "one", "queries": ["one", "two"],
            "sources": [{"type": "url", "url": "https://example.org/a"}], "new": {"field": 1}}),
        );
        let open = looking("ws_2", "completed", json!({"type": "open_page", "url": "https://example.org/a"}));
        let find = looking(
            "ws_3",
            "completed",
            json!({"type": "find_in_page", "url": "https://example.org/a", "pattern": "x"}),
        );
        let answer = json!({"type": "message", "id": "msg", "role": "assistant", "status": "completed",
            "phase": "final_answer", "content": [{"type": "output_text", "text": "It holds.", "annotations": [
                {"type": "url_citation", "url": "https://example.org/a", "title": "A", "start_index": 0, "end_index": 9}]}]});
        let state = |name: &str| json!({"type": format!("response.web_search_call.{name}"), "output_index": 0, "item_id": "ws_1"});
        let begun = json!({"type": "web_search_call", "id": "ws_1", "status": "in_progress"});
        let output = [search.clone(), open.clone(), find.clone(), answer.clone()];
        let events = [
            added(0, &begun),
            state("in_progress"),
            state("searching"),
            // Somebody can say the same twice.
            added(0, &begun),
            state("completed"),
            done(0, &search),
            done(0, &search),
            done(1, &open),
            delta(3, "It holds."),
            json!({"type": "response.output_text.annotation.added", "output_index": 3, "annotation": {}}),
            done(3, &answer),
            // One of them only comes with the end.
            completed(&output),
        ];
        let (end, shown) = play(&events);
        let sample = end.unwrap().unwrap();
        assert_eq!(shown, "[Other Begun][Search Done][Open Done]It holds.[Find Done]");
        assert_eq!(sample.text, "It holds.");
        assert_eq!(sample.web, Counts { searches: 1, queries: 2, pages: 1, finds: 1, ..Counts::default() });
        assert!(sample.calls.is_empty() && !sample.continues, "nobody here has to answer a search");
        let replay: Vec<Value> = sample.replay.iter().map(|item| serde_json::from_str(item.get()).unwrap()).collect();
        assert_eq!(replay, output);
        let body = body("gpt-x", None, "", &request(&[Item::User("hi".into()), Item::Model(sample.replay)]));
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["input"].as_array().unwrap()[2..], output);
    }

    #[test]
    fn a_search_that_fails_or_makes_no_sense_takes_no_answer_away() {
        for (item, looked) in [
            (
                looking("ws", "failed", json!({"type": "search", "query": "one"})),
                Counts { searches: 1, queries: 1, failed: 1, ..Counts::default() },
            ),
            (looking("ws", "completed", Value::Null), Counts { others: 1, ..Counts::default() }),
            (looking("ws", "completed", json!("search")), Counts { others: 1, ..Counts::default() }),
            (looking("ws", "completed", json!({"type": "dream", "url": 7})), Counts { others: 1, ..Counts::default() }),
            (
                looking("ws", "completed", json!({"type": "search", "queries": [1, "", null]})),
                Counts { searches: 1, ..Counts::default() },
            ),
        ] {
            let output = [item.clone(), message(json!("final_answer"), "It holds.")];
            let sample = play(&[added(0, &item), done(0, &item), completed(&output)]).0.unwrap().unwrap();
            assert_eq!((sample.text.as_str(), sample.web), ("It holds.", looked), "{item}");
        }
        // Nothing but searches is no answer.
        let only = [looking("ws", "completed", json!({"type": "search"}))];
        let failure = play(&[completed(&only)]).0.unwrap().unwrap_err();
        assert_eq!((failure.fate, &*failure.code), (Fate::Ended, "empty_response"));
    }

    #[test]
    fn what_was_searched_for_a_response_that_broke_off_is_still_counted() {
        let mut reply = Reply::default();
        let search = looking("ws_1", "completed", json!({"type": "search", "query": "one"}));
        for event in [done(0, &search), added(1, &json!({"type": "web_search_call", "id": "ws_2"})), delta(2, "It")] {
            assert!(reply.event(event.to_string().as_bytes(), &mut |_| {}).unwrap().is_none());
        }
        // Of the second one, nobody knows more than that it had begun.
        assert_eq!(reply.web().as_deref(), Some(&Counts { searches: 1, queries: 1, others: 1, ..Counts::default() }));
        assert_eq!(Reply::default().web(), None);
    }

    #[test]
    fn a_native_request_says_so_and_leaves_the_effort_to_the_model() {
        let tool = Tool { name: "check", about: "Checks.", schema: r#"{"type":"object","properties":{}}"# };
        let items = [Item::Offer(tool), Item::User("prove it".into())];
        let send = |effort, is_native| {
            let request = Request { is_native, output: Some(30_000), ..request(&items) };
            serde_json::from_slice::<Value>(&body("gpt-6.3-astra", effort, "be brief", &request)).unwrap()
        };
        let (usual, native) = (send(None, false), send(Some("high"), true));
        let mut expected = usual.clone();
        expected["reasoning"] = json!({"experimental": {"persistent": {"deadline": "24h"}}});
        expected["tools"] = json!([{"type": "clock"}]);
        expected["include"] = json!(["reasoning.encrypted_content"]);
        expected["max_tool_calls"] = json!(2);
        assert_eq!(native, expected);
        // Nothing else asks for any of this, whatever the effort is.
        for effort in [None, Some("high")] {
            let usual = send(effort, false).to_string();
            for word in ["experimental", "persistent", "24h", "clock", "include", "max_tool_calls", "background"] {
                assert!(!usual.contains(word), "{word}");
            }
        }
    }

    #[test]
    fn items_about_time_stay_in_their_places_and_the_last_deadline_counts() {
        let deadline = |id: &str, deadline: Value| json!({"type": "reasoning_deadline", "id": id, "deadline": deadline, "reason": "updated"});
        let look = json!({"type": "clock_call", "id": "cc_1", "call_id": "call_1"});
        let time =
            json!({"type": "clock_call_output", "id": "cco_1", "call_id": "call_1", "output": "2026-12-07T14:20:00Z"});
        let thought = json!({"type": "reasoning", "id": "rs", "summary": [], "encrypted_content": "sealed=="});
        let answer = message(json!("final_answer"), "It holds.");
        let output = [
            deadline("rd_1", json!("2026-12-08T14:00:00Z")),
            json!({"type": "current_time_reminder", "id": "ctr_1", "current_time": "2026-12-07T14:00:00Z"}),
            thought,
            look,
            time,
            deadline("rd_2", json!("2026-12-08T15:00:00Z")),
            answer,
        ];
        let sample = play(&[completed(&output)]).0.unwrap().unwrap();
        let replay: Vec<Value> = sample.replay.iter().map(|item| serde_json::from_str(item.get()).unwrap()).collect();
        assert_eq!(replay, output);
        // The clock is OpenAI's, so nobody here has to answer it.
        assert_eq!((sample.calls.len(), sample.text.as_str()), (0, "It holds."));
        assert_eq!(sample.cutoff, native::moment("2026-12-08T15:00:00Z"));
        // Whatever cannot be read says nothing, and is no reason to give up an answer.
        for odd in [json!(null), json!(7), json!("24h"), json!({"at": "2026-12-08T14:00:00Z"})] {
            let output = [deadline("rd_1", odd), message(json!(null), "Yes.")];
            assert_eq!(play(&[completed(&output)]).0.unwrap().unwrap().cutoff, None);
        }
        assert_eq!(play(&[completed(&[message(json!(null), "Yes.")])]).0.unwrap().unwrap().cutoff, None);
    }

    #[test]
    fn effort_is_left_to_the_model_unless_chosen() {
        let body = body("gpt-x", None, "", &request(&[]));
        assert!(serde_json::from_slice::<Value>(&body).unwrap().get("reasoning").is_none());
    }

    /// Feeds events until one ends the response. Returns that end and the text shown on the way.
    fn play(events: &[Value]) -> (Option<Result<Sample, Failure>>, String) {
        let (mut reply, mut shown) = (Reply::default(), String::new());
        for event in events {
            let result = reply.event(event.to_string().as_bytes(), &mut |show| match show {
                Show::Text(text) => shown.push_str(text),
                Show::Web(act) => shown.push_str(&format!("[{:?} {:?}]", act.what, act.stage)),
            });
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
            assert_eq!(sample.remarks, "Let me check.".len());
            assert_eq!(sample.calls, [Call { id: "c1".into(), name: "check".into(), arguments: "{}".into() }]);
        }
        let events = [delta(0, "Let me check."), done(0, &remark), delta(1, "Yes."), done(1, &answer), completed(&[])];
        let (end, shown) = play(&events);
        let sample = end.unwrap().unwrap();
        assert_eq!((sample.text.as_str(), shown.as_str()), ("Yes.", "Let me check.\n\nYes."));
        assert_eq!(sample.remarks, "Let me check.".len());
        // Commentary is all there is, so it is the answer.
        let (end, _) = play(&[done(0, &remark), completed(&[])]);
        let sample = end.unwrap().unwrap();
        assert_eq!((sample.text.as_str(), sample.remarks), ("Let me check.", 0));
        // A final answer may come together with a call, such as a report.
        let (end, _) = play(&[done(0, &call("{}")), done(1, &answer), completed(&[])]);
        assert_eq!(end.unwrap().unwrap().text, "Yes.");
    }

    /// A mark that OpenAI has not turned into a link says nothing to anybody else.
    #[test]
    fn nobody_sees_a_mark_that_only_the_provider_can_read() {
        let text = "It holds. \u{e200}cite\u{e202}turn8view0\u{e202}turn6view0\u{e201}\nSo \u{e200} does this, \u{e200}cite 3.";
        let seen = "It holds. \nSo  does this, cite 3.";
        let answer = message(json!("final_answer"), text);
        let pieces: Vec<Value> = text.chars().map(|character| delta(0, &character.to_string())).collect();
        for pieces in [vec![delta(0, text)], pieces, vec![]] {
            let (end, shown) = play(&[&pieces[..], &[done(0, &answer), completed(&[])]].concat());
            let sample = end.unwrap().unwrap();
            assert_eq!((sample.text.as_str(), shown.as_str()), (seen, seen));
            // The model gets back exactly what it has said.
            assert_eq!(serde_json::from_str::<Value>(sample.replay[0].get()).unwrap(), answer);
        }
        // Two texts can arrive at the same time, and one with nothing else in it leaves nothing behind.
        let mark = message(json!("final_answer"), "\u{e200}cite\u{e202}turn1view0\u{e201}");
        let events = [
            delta(0, "It is 3.\u{e200}cite\u{e202}"),
            delta(1, "\u{e200}cite\u{e202}"),
            delta(0, "turn8view0\u{e201}"),
        ];
        let whole = message(json!("final_answer"), "It is 3.\u{e200}cite\u{e202}turn8view0\u{e201}");
        let (end, shown) = play(&[&events[..], &[done(0, &whole), done(1, &mark), completed(&[])]].concat());
        assert_eq!((end.unwrap().unwrap().text.as_str(), shown.as_str()), ("It is 3.", "It is 3."));
        // If the text comes as a whole after all, it begins anew.
        let (_, shown) =
            play(&[delta(0, "\u{e200}cite\u{e202}tu"), done(0, &message(json!("final_answer"), "It is 3."))]);
        assert_eq!(shown, "It is 3.");
        // One that has not come to its end is not carried over into the next text.
        let half = message(json!("commentary"), "Wait. \u{e200}cite\u{e202}turn");
        let last = message(json!("final_answer"), "It is 3.");
        let events = [delta(0, "Wait. \u{e200}cite\u{e202}turn"), done(0, &half), delta(1, "It is 3."), done(1, &last)];
        let (end, shown) = play(&[&events[..], &[completed(&[])]].concat());
        assert_eq!((end.unwrap().unwrap().text.as_str(), shown.as_str()), ("It is 3.", "Wait. \n\nIt is 3."));
        // Whatever is too long for a mark is text, and it does not swallow what follows.
        let long = "x".repeat(1_100);
        let (_, shown) = play(&[delta(0, &format!("\u{e200}{long} So it is."))]);
        assert_eq!(shown, format!("{long} So it is."));
        let (_, shown) = play(&[delta(0, &format!("\u{e200}{long}"))]);
        assert_eq!(shown, long);
        // Nothing but a mark is no text.
        let (_, shown) = play(&[delta(0, "\u{e200}cite\u{e202}turn1view0\u{e201}"), delta(1, "Yes.")]);
        assert_eq!(shown, "Yes.");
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

    /// "Let me look that up" is no answer, whoever reports after it. Without a mark only its place tells.
    #[test]
    fn what_was_said_before_a_search_is_not_the_answer_to_a_report() {
        let report = json!({"type": "function_call", "call_id": "r1", "name": "report",
            "arguments": "{\"status\":\"complete\"}"});
        let looked = json!({"type": "web_search_call", "id": "ws", "status": "completed",
            "action": {"type": "search", "query": "x"}});
        let (null, last) = (|text| message(json!(null), text), message(json!("final_answer"), "It is 3."));
        let whole = "It holds for every n. ".repeat(20);
        let remark = "Now the next one. ".repeat(23)[..400].to_owned();
        let short = || null(&remark);
        for (output, text, remarks) in [
            (vec![null("I will look."), looked.clone(), report.clone()], "", 12),
            (
                vec![null("I will look."), looked.clone(), null("It is 3."), report.clone()],
                "I will look.\n\nIt is 3.",
                0,
            ),
            (vec![short(), looked.clone(), short(), looked.clone(), short(), looked.clone(), report.clone()], "", 1204),
            // A whole answer stays one, even if somebody has looked something up once more.
            (vec![null(&whole), looked.clone(), report.clone()], &whole, 0),
            // Whoever marks it knows what it is.
            (vec![last, looked.clone(), report], "It is 3.", 0),
            // Without a report nobody claims that this is an answer, and it stays what it was.
            (vec![null("It is 3."), looked], "It is 3.", 0),
        ] {
            let sample = play(&[completed(&output)]).0.unwrap().unwrap();
            assert_eq!((sample.text.as_str(), sample.remarks), (text, remarks));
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
    fn a_response_says_at_which_prices_it_was_served() {
        let usage = json!({"input_tokens": 10, "output_tokens": 2});
        for (tier, how) in [
            (json!(null), Served::Usual),
            (json!("default"), Served::Usual),
            (json!("priority"), Served::Otherwise),
            (json!("flex"), Served::Otherwise),
        ] {
            let said = done(0, &message(json!(null), "Hi."));
            let whole = json!({"output": [], "usage": usage, "service_tier": tier});
            let (end, _) = play(&[said, json!({"type": "response.completed", "response": whole})]);
            assert_eq!(end.unwrap().unwrap().usage.unwrap().served, how, "{tier}");
            let broken =
                json!({"status": "failed", "error": {"code": "server_error"}, "usage": usage, "service_tier": tier});
            let (end, _) = play(&[json!({"type": "response.failed", "response": broken})]);
            assert_eq!(end.unwrap().unwrap_err().usage.unwrap().served, how, "{tier}");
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
        // Without its end, only what OpenAI itself keeps the model at is worth something to it.
        let item = json!({"type": "response.output_item.done", "output_index": 0, "item": {"type": "reasoning"}});
        let response = json!({"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}});
        let end = json!({"type": "response.incomplete", "response": response});
        assert_eq!(play(&[item, end]).0.unwrap().unwrap_err().rest, None);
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
        // If it comes with the end, the provider has finished all the same, and has said what that has cost.
        let mut last = completed(&[call]);
        last["response"]["usage"] = json!({"input_tokens": 7, "output_tokens": 2});
        let failure = play(&[last]).0.unwrap().unwrap_err();
        assert_eq!((&*failure.code, failure.fate), ("unreadable_response", Fate::Ended));
        assert_eq!(failure.usage.map(|usage| (usage.input, usage.output)), Some((7, 2)));
    }
}
