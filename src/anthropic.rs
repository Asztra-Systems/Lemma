//! Anthropic's Messages API, for an API key.
//!
//! A response counts once `message_stop` has arrived and its stop reason is one that Lemma can act on. Until then its
//! text is on display and nothing more.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::cancel::Cancel;
use crate::context::NOTE;
use crate::context::Room;
use crate::engine::{
    Call, Failure, Fate, Item, Naming, Provider, REMARK, REPORT, Request, Sample, Served, Show, Told, Usage,
};
use crate::http::{self, Client, Trouble, is_harmless};
use crate::picture::{self, LEFT_OUT};
use crate::price::{self, Rates, Tariff};
use crate::provider::{
    Credential, EFFORTS, Facts, LIST_BYTES, LIST_TIME, Listed, Meaning, Traits, ask, naming, receive, rejection,
    tokens, unanswered, with_usage,
};
use crate::turn::Reason;
use crate::web::{self, Act, Counts, Web};

pub const FACTS: Facts = Facts {
    word: "anthropic",
    name: "Anthropic",
    api: "https://api.anthropic.com/v1",
    keys: "https://platform.claude.com/settings/keys",
    billing: &["Anthropic API key"],
    models: &MODELS,
    // The documentation says the same about each of these. Everything else has to come from the list.
    traits: |model| {
        if !MODELS.iter().any(|(known, _)| *known == model) {
            return Traits::default();
        }
        let efforts = EFFORTS.map(|(effort, _)| effort.to_owned()).into();
        let (context, output) = (Some(1_000_000), Some(128_000));
        Traits { efforts, adaptive: true, context, output, tools: true, web: None, images: Some(true) }
    },
    tariff,
    effort: None,
};

const MODELS: [(&str, &str); 4] = [
    ("claude-opus-5-6", "Claude Opus 5.6"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6"),
    ("claude-haiku-5-5", "Claude Haiku 5.5"),
    ("claude-fable-5-2", "Claude Fable 5.2"),
];

/// From https://platform.claude.com/docs/en/about-claude/pricing for the standard tier and models that are served
/// anywhere. `written` is the price for keeping something in the cache for five minutes. Nothing asks for that yet.
fn tariff(model: &str) -> Option<Tariff> {
    let usual = match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => [8_000, 200, 10_000, 40_000],
        "claude-fable-5-1" | "claude-mythos-5-1" => [10_000, 250, 12_500, 50_000],
        "claude-fable-5" => [10_000, 1_000, 12_500, 50_000],
        "claude-opus-5-6" | "claude-opus-5-5" => [4_000, 200, 5_000, 20_000],
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6" => [5_000, 500, 6_250, 25_000],
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => [2_000, 100, 2_500, 10_000],
        "claude-sonnet-5" => [2_000, 200, 2_500, 10_000],
        "claude-sonnet-4-6" => [3_000, 300, 3_750, 15_000],
        "claude-haiku-5-5" => [100, 10, 125, 500],
        "claude-haiku-4-5" => [1_000, 100, 1_250, 5_000],
        _ => return None,
    };
    let rates = |[input, cached, written, output]: [i64; 4]| Rates::new(input, cached, written, output);
    let long = (model == "claude-haiku-5-5").then(|| (100_000, rates([500, 50, 625, 2_500])));
    // A workspace can keep everything in the United States, and a request that says nothing about that never learns so
    // before it is over. The oldest model cannot be kept anywhere.
    let regional = if model == "claude-haiku-4-5" { 100 } else { 110 };
    Some(Tariff { usual: rates(usual), long, regional, search: price::SEARCH })
}

/// The revision of the protocol that this adapter was written and tested for.
const VERSION: &str = "2026-10-21";
/// The arguments of one call, and of all calls in a response.
const CALL_BYTES: usize = 1024 * 1024;
const CALLS_BYTES: usize = 4 * 1024 * 1024;
const BLOCKS: usize = 10_000;
const PAGES: usize = 20;
/// The tools for looking around in public, which run at Anthropic. Later versions of both let the model write programs that
/// run there as well, unless a request says otherwise. These never do. A page brings no more than a tenth of what the model
/// can take. Documents such as a PDF are not cut.
fn hosted(context: u64) -> [String; 2] {
    let most = (context / 10).min(100_000);
    [
        r#"{"type":"web_search_20250305","name":"web_search","max_uses":10}"#.into(),
        format!(
            r#"{{"type":"web_fetch_20250910","name":"web_fetch","max_uses":10,"citations":{{"enabled":true}},"max_content_tokens":{most}}}"#
        ),
    ]
}

pub struct Anthropic {
    pub client: Arc<Client>,
    /// Such as `https://api.anthropic.com/v1`.
    pub api: String,
    pub model: String,
    pub traits: Traits,
    pub effort: Option<&'static str>,
    pub instructions: &'static str,
    /// Where a key works that is not limited to one workspace.
    pub workspace: Option<String>,
    pub tariff: Option<Tariff>,
    pub credential: Box<dyn Credential>,
}

impl Provider for Anthropic {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        show: &mut dyn FnMut(Show<'_>),
    ) -> Result<Sample, Failure> {
        let unsent = |failure| Failure { fate: Fate::Unsent, ..failure };
        let has_web = request.web.is_on();
        let hosted = has_web.then(|| hosted(self.room().context));
        let hosted = hosted.as_ref().map_or(&[][..], |tools| tools);
        let prefix = prefix(self.instructions, request.items, hosted);
        let body = self.body(request, &prefix, hosted).map_err(unsent)?;
        let url = format!("{}/messages", self.api);
        let bearer = self.credential.bearer(request.deadline, cancel).map_err(unsent)?;
        let (headers, body) = (headers(self.workspace.as_deref()), Some(("application/json", body)));
        let post = http::Request { url: &url, bearer: Some(&bearer), headers: &headers, body };
        let response = ask(&self.client, post, request.deadline, cancel)?;
        if response.status == 401 {
            let failure = self.credential.rejected(&bearer, rejection(response, explain), request.deadline, cancel);
            return Err(Failure { fate: Fate::Rejected, ..failure });
        }
        if response.status != 200 {
            return Err(rejection(response, explain));
        }
        let mut reply = Reply { prefix, has_web, ..Reply::default() };
        let result = receive(response, "message_stop", show, &mut |event, show| reply.event(event, show));
        let result = result.map_err(|failure| Failure { web: reply.lost(), ..failure });
        let (used, output) = (&reply.used, reply.used.output);
        with_usage(
            result,
            used.is_odd || used.reasoning.zip(output).is_some_and(|(reasoning, output)| reasoning > output),
        )
    }

    fn room(&self) -> Room {
        self.traits.room(self.instructions)
    }

    fn tariff(&self) -> Option<Tariff> {
        self.tariff
    }

    fn searches(&self, web: Web) -> bool {
        crate::provider::Vendor::Anthropic.searches(web, &self.traits)
    }
}

fn headers(workspace: Option<&str>) -> Vec<(&'static str, &str)> {
    let workspace = workspace.map(|workspace| ("anthropic-workspace-id", workspace));
    [("anthropic-version", VERSION)].into_iter().chain(workspace).collect()
}

/// Whether this can name a workspace.
pub fn is_workspace(id: &str) -> bool {
    let name = id.strip_prefix("wrkspc_").unwrap_or_default();
    (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Asks which models a key can use, in the server's order. This runs no model.
pub fn list_models(
    client: &Client,
    api: &str,
    workspace: Option<&str>,
    credential: &mut dyn Credential,
    cancel: &Cancel,
) -> Result<Vec<Listed>, Failure> {
    #[derive(Deserialize)]
    struct Page {
        data: Vec<Model>,
        #[serde(default)]
        has_more: bool,
        last_id: Option<String>,
    }
    #[derive(Deserialize)]
    struct Model {
        id: String,
        display_name: Option<String>,
        lifecycle: Option<String>,
        max_input_tokens: Option<u64>,
        max_tokens: Option<u64>,
        capabilities: Option<Value>,
    }
    let broken = || unanswered(Trouble::Broken);
    let (deadline, mut left) = (Instant::now() + LIST_TIME, LIST_BYTES);
    let (mut listed, mut cursors) = (Vec::new(), Vec::<String>::new());
    for _ in 0..PAGES {
        let after = cursors.last().map(|cursor| format!("&after_id={cursor}")).unwrap_or_default();
        let url = format!("{api}/models?limit=100{after}");
        let bearer = credential.bearer(None, cancel)?;
        let get = http::Request { url: &url, bearer: Some(&bearer), headers: &headers(workspace), body: None };
        let response = client.send(get, Some(deadline), cancel).map_err(unanswered)?;
        match response.status {
            200 => {}
            status => {
                let failure = rejection(response, explain);
                // Unless it says so, nothing else about the first request could be wrong.
                let is_vague = status == 400 && matches!(&*failure.code, "invalid_request_error" | "http_400");
                if is_vague && workspace.is_none() && cursors.is_empty() {
                    return Err(Failure { code: "workspace_required".into(), ..failure });
                }
                return Err(failure);
            }
        }
        let content = response.bytes(left).map_err(unanswered)?;
        left -= content.len();
        let page: Page = serde_json::from_slice(&content).map_err(|_| broken())?;
        let is_there = |model: &Model| is_harmless(&model.id) && model.lifecycle.as_deref() != Some("retired");
        listed.extend(page.data.into_iter().filter(is_there).map(|model| Listed {
            traits: Some(traits(&model.id, model.capabilities.as_ref(), (model.max_input_tokens, model.max_tokens))),
            id: model.id,
            name: model.display_name,
        }));
        if !page.has_more {
            return Ok(listed);
        }
        let is_plain = |id: &String| id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
        let next = page.last_id.filter(|id| is_harmless(id) && is_plain(id) && !cursors.contains(id));
        cursors.push(next.ok_or_else(broken)?);
    }
    Err(broken())
}

/// What a model can do according to the list, and otherwise what is known about it anyway.
fn traits(id: &str, capabilities: Option<&Value>, (context, output): (Option<u64>, Option<u64>)) -> Traits {
    let known = (FACTS.traits)(id);
    let context = context.filter(|context| *context > 0).or(known.context);
    let output = output.filter(|output| *output > 0).or(known.output);
    let Some(capabilities) = capabilities.filter(|capabilities| capabilities.is_object()) else {
        return Traits { context, output, ..known };
    };
    let has = |name: &str| capabilities.pointer(&format!("/{name}/supported")) == Some(&Value::Bool(true));
    let efforts = EFFORTS.iter().map(|(effort, _)| *effort);
    let efforts = efforts.filter(|effort| has("effort") && has(&format!("effort/{effort}")));
    Traits {
        context,
        efforts: efforts.map(str::to_owned).collect(),
        adaptive: has("thinking/types/adaptive"),
        output,
        // Every model that the list describes takes tools, so there is nothing about them.
        tools: true,
        web: capabilities.pointer("/server_tools/web_search/supported").and_then(Value::as_bool),
        images: capabilities.pointer("/image_input/supported").and_then(Value::as_bool).or(known.images),
    }
}

/// Stands before the thoughts in a saved response and says what they belong to. It is never sent.
const MARK: &str = "{\"lemma_prefix\":\"";

/// A name for the instructions and tools of a request. Anthropic takes thoughts back only together with those they were
/// thought under, and either can change: tools as a conversation goes on, instructions with another version of Lemma.
fn prefix(instructions: &str, items: &[Item], hosted: &[String]) -> String {
    let tools = items.iter().flat_map(|item| match item {
        Item::Offer(tool) => [tool.name, tool.about, tool.schema],
        _ => [""; 3],
    });
    let hosted = hosted.iter().map(String::as_str);
    // FNV-1a, which stays the same from version to version.
    let hash = std::iter::once(instructions).chain(tools.filter(|part| !part.is_empty())).chain(hosted).fold(
        0xcbf2_9ce4_8422_2325,
        |hash: u64, part| {
            part.bytes().chain([0]).fold(hash, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3))
        },
    );
    format!("{MARK}{hash:016x}\"}}")
}

fn is_mark(block: &RawValue) -> bool {
    block.get().starts_with(MARK)
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'static str,
    content: Vec<Content<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Content<'a> {
    Own(Own<'a>),
    /// Something that the model has said, exactly as it came.
    Said(&'a RawValue),
    /// The same for a thought.
    Thought(&'a RawValue),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Own<'a> {
    Text {
        text: &'a str,
    },
    ToolResult {
        tool_use_id: Cow<'a, str>,
        content: Words<'a>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        is_error: bool,
    },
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
    Text { text: &'a str },
    Image { source: Source<'a> },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Source<'a> {
    Base64 { media_type: &'static str, data: &'a str },
}

/// The messages of a conversation while they are put together.
#[derive(Default)]
struct Messages<'a> {
    list: Vec<Message<'a>>,
    /// The calls of the last response in order, each with its result once that is there.
    calls: Vec<(Cow<'a, str>, Option<Own<'a>>)>,
    /// What comes after these results.
    texts: Vec<Content<'a>>,
    /// Calls of tools at Anthropic that nothing has come of yet, each with the message and the block where it is.
    open: Vec<(usize, usize, Cow<'a, str>)>,
}

impl<'a> Messages<'a> {
    /// Ends the user's turn. All results come first and in the order of the calls, whenever they arrived.
    fn end_turn(&mut self) -> Result<(), Failure> {
        let results = std::mem::take(&mut self.calls).into_iter().map(|(_, result)| result.map(Content::Own));
        let mut content = results.collect::<Option<Vec<_>>>().ok_or_else(unmatched)?;
        if !self.texts.is_empty() {
            self.close();
        }
        content.append(&mut self.texts);
        if !content.is_empty() {
            self.list.push(Message { role: "user", content });
        }
        Ok(())
    }

    /// Anthropic only makes these calls if the model's turn goes on. Now it does not, or the tools are gone, and a call that
    /// nothing has come of is an error, so it goes. Thoughts are only taken back together with everything before them, so
    /// those that came after it go as well.
    fn close(&mut self) {
        for (message, block, _) in std::mem::take(&mut self.open).into_iter().rev() {
            self.list[message].content.remove(block);
            for (index, later) in self.list.iter_mut().enumerate().skip(message) {
                let (first, mut at) = (if index == message { block } else { 0 }, 0);
                later.content.retain(|content| {
                    at += 1;
                    at <= first || !matches!(content, Content::Thought(_))
                });
            }
        }
        self.list.retain(|message| !message.content.is_empty());
    }

    fn said(&mut self, blocks: impl Iterator<Item = &'a RawValue>, keeps_thoughts: bool) -> Result<(), Failure> {
        #[derive(Deserialize)]
        struct Head<'a> {
            #[serde(borrow, rename = "type")]
            kind: Cow<'a, str>,
            #[serde(borrow)]
            id: Option<Cow<'a, str>>,
            #[serde(borrow)]
            tool_use_id: Option<Cow<'a, str>>,
        }
        self.end_turn()?;
        let mut content = Vec::new();
        for block in blocks.filter(|block| !is_mark(block)) {
            let Head { kind, id, tool_use_id } = parse(block.get().as_bytes())?;
            match (&*kind, id.or(tool_use_id)) {
                ("thinking" | "redacted_thinking", _) => {
                    content.extend(keeps_thoughts.then_some(Content::Thought(block)));
                    continue;
                }
                ("tool_use", Some(id)) => self.calls.push((id, None)),
                ("server_tool_use", Some(id)) => self.open.push((self.list.len(), content.len(), id)),
                (_, Some(id)) => self.open.retain(|(_, _, open)| *open != id),
                _ => {}
            }
            content.push(Content::Said(block));
        }
        if !content.is_empty() {
            self.list.push(Message { role: "assistant", content });
        }
        Ok(())
    }

    fn result(&mut self, call: &'a str, content: Words<'a>, is_error: bool) -> Result<(), Failure> {
        let place = self.calls.iter_mut().find(|(id, result)| id == call && result.is_none());
        let (id, result) = place.ok_or_else(unmatched)?;
        *result = Some(Own::ToolResult { tool_use_id: id.clone(), content, is_error });
        Ok(())
    }
}

/// A call without a result, or the other way around. Anthropic would accept neither.
fn unmatched() -> Failure {
    Failure::new(Reason::Failed, "unmatched_result")
}

impl Anthropic {
    fn body(&self, request: &Request<'_>, prefix: &str, hosted: &[String]) -> Result<Vec<u8>, Failure> {
        #[derive(Serialize)]
        struct Body<'a> {
            model: &'a str,
            max_tokens: u64,
            stream: bool,
            system: &'a str,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            tools: Vec<Offered<'a>>,
            messages: Vec<Message<'a>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            thinking: Option<Thinking>,
            #[serde(skip_serializing_if = "Option::is_none")]
            output_config: Option<Output<'a>>,
            /// Without it a request can use capacity that is paid for in another way.
            #[serde(skip_serializing_if = "Option::is_none")]
            service_tier: Option<&'a str>,
            /// The tools stay where they are. Thoughts are only taken back together with them.
            #[serde(skip_serializing_if = "Option::is_none")]
            tool_choice: Option<Choice>,
        }
        #[derive(Serialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Choice {
            None,
        }
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Offered<'a> {
            Own(Function<'a>),
            Web(&'a RawValue),
        }
        #[derive(Serialize)]
        struct Function<'a> {
            name: &'a str,
            description: &'a str,
            input_schema: &'a RawValue,
        }
        #[derive(Serialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Thinking {
            Adaptive,
        }
        #[derive(Serialize)]
        struct Output<'a> {
            effort: &'a str,
        }
        let items = request.items;
        let is_foreign = |item: &Item| match item {
            Item::Model(blocks) => blocks.first().is_some_and(|mark| is_mark(mark) && mark.get() != prefix),
            _ => false,
        };
        // The oldest thoughts may stay away, but none between others.
        let foreign = items.iter().rposition(is_foreign);
        let (mut messages, mut tools) = (Messages::default(), Vec::new());
        let first_shown = if self.traits.images == Some(true) { picture::first_shown(items) } else { items.len() };
        for (index, item) in items.iter().enumerate() {
            match item {
                Item::User(text) | Item::Guidance(text) => messages.texts.push(Content::Own(Own::Text { text })),
                Item::Offer(tool) => {
                    let input_schema = parse(tool.schema.as_bytes())?;
                    let (name, description) = (tool.name, tool.about);
                    tools.push(Offered::Own(Function { name, description, input_schema }));
                }
                Item::Model(blocks) => {
                    let keeps_thoughts = foreign.is_none_or(|foreign| index > foreign);
                    messages.said(blocks.iter().map(|block| &**block), keeps_thoughts)?;
                }
                Item::Result { call, output, failed, picture } => {
                    let more = picture.as_ref().map(|picture| match &*picture.data {
                        data if index >= first_shown && !data.is_empty() => {
                            Part::Image { source: Source::Base64 { media_type: picture.media.word(), data } }
                        }
                        _ => Part::Text { text: LEFT_OUT },
                    });
                    let words =
                        more.map_or(Words::All(output), |more| Words::Parts([Part::Text { text: output }, more]));
                    messages.result(call, words, *failed)?;
                }
            }
        }
        messages.end_turn()?;
        if hosted.is_empty() {
            messages.close();
        }
        for tool in hosted {
            tools.push(Offered::Web(parse(tool.as_bytes())?));
        }
        let tool_choice = (request.only_words && !tools.is_empty()).then_some(Choice::None);
        let body = Body {
            model: &self.model,
            // One that nobody has described gets less, because more than a model can write is an error.
            max_tokens: request.output.unwrap_or(self.room().output),
            stream: true,
            system: self.instructions,
            tools,
            messages: messages.list,
            thinking: self.traits.adaptive.then_some(Thinking::Adaptive),
            output_config: self.effort.map(|effort| Output { effort }),
            service_tier: request.output.map(|_| "standard_only"),
            tool_choice,
        };
        Ok(serde_json::to_vec(&body).expect("plain data"))
    }
}

/// One response while it arrives.
#[derive(Default)]
struct Reply {
    /// See [`prefix`].
    prefix: String,
    /// The request has offered the [`hosted`] tools, so a response may end in the middle of their work.
    has_web: bool,
    has_started: bool,
    blocks: Vec<Block>,
    /// The block whose text was shown last.
    shown: Option<usize>,
    /// Calls of these tools that nothing has come of yet, and how often something has.
    asked: Vec<Value>,
    looked: Counts,
    argument_bytes: usize,
    stop: Option<String>,
    model: Option<String>,
    used: Used,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Thinking,
    Redacted,
    Call,
    /// A tool at Anthropic, or what came of it.
    Remote,
}

struct Block {
    kind: Kind,
    /// Its fields as they came first.
    fields: BTreeMap<String, Box<RawValue>>,
    /// The field that arrives in pieces: a text, a thought or arguments.
    text: String,
    signature: String,
    /// Where a text says that it comes from.
    citations: Vec<Box<RawValue>>,
    is_open: bool,
}

impl Block {
    fn field<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T, Failure> {
        self.fields.get(name).map_or_else(|| Ok(T::default()), |field| parse(field.get().as_bytes()))
    }

    /// The arguments of a call. A call without any may do without pieces.
    fn arguments(&self) -> Result<String, Failure> {
        let first = self.fields.get("input").map(|input| input.get()).filter(|_| self.text.is_empty());
        let arguments = first.unwrap_or(&self.text);
        parse::<BTreeMap<Cow<'_, str>, IgnoredAny>>(arguments.as_bytes())?;
        Ok(arguments.to_owned())
    }

    /// The call of a tool at Anthropic, if this is one.
    fn remote(&self) -> Result<Option<Value>, Failure> {
        if self.kind != Kind::Remote || !self.fields.contains_key("name") {
            return Ok(None);
        }
        let (id, name): (String, String) = (self.field("id")?, self.field("name")?);
        let input: Value = parse(self.arguments()?.as_bytes())?;
        Ok(Some(json!({"id": id, "name": name, "input": input})))
    }

    fn length(&self) -> u64 {
        self.fields.values().map(|field| field.get().len() as u64).sum()
    }

    /// The block as Anthropic needs it back.
    fn whole(mut self) -> Result<Box<RawValue>, Failure> {
        let quoted = |text: &str| serde_json::value::to_raw_value(text).map_err(unreadable);
        match self.kind {
            Kind::Text => {
                self.fields.insert("text".into(), quoted(&self.text)?);
                if !self.citations.is_empty() {
                    let citations = serde_json::value::to_raw_value(&self.citations).map_err(unreadable)?;
                    self.fields.insert("citations".into(), citations);
                }
            }
            Kind::Thinking => {
                self.fields.insert("thinking".into(), quoted(&self.text)?);
                self.fields.insert("signature".into(), quoted(&self.signature)?);
            }
            Kind::Call | Kind::Remote if self.fields.contains_key("input") || !self.text.is_empty() => {
                let input = RawValue::from_string(self.arguments()?).map_err(unreadable)?;
                self.fields.insert("input".into(), input);
            }
            Kind::Redacted | Kind::Call | Kind::Remote => {}
        }
        serde_json::value::to_raw_value(&self.fields).map_err(unreadable)
    }
}

impl Reply {
    /// Takes one event and returns the complete response with the last one.
    fn event(&mut self, data: &[u8], show: &mut dyn FnMut(Show<'_>)) -> Result<Option<Sample>, Failure> {
        #[derive(Deserialize)]
        struct Kind<'a> {
            #[serde(borrow, default, rename = "type")]
            kind: Cow<'a, str>,
        }
        #[derive(Deserialize)]
        struct Started {
            message: Whole,
        }
        #[derive(Deserialize)]
        struct Whole {
            model: Option<String>,
            usage: Option<Value>,
        }
        #[derive(Deserialize)]
        struct Begun {
            index: usize,
            content_block: BTreeMap<String, Box<RawValue>>,
        }
        #[derive(Deserialize)]
        struct Added {
            index: usize,
            delta: Delta,
        }
        #[derive(Deserialize)]
        struct Citing {
            delta: Cited,
        }
        #[derive(Deserialize)]
        struct Cited {
            citation: Option<Box<RawValue>>,
        }
        #[derive(Deserialize)]
        struct Ended {
            index: usize,
        }
        #[derive(Deserialize)]
        struct Changed {
            delta: Ending,
            usage: Option<Value>,
        }
        #[derive(Deserialize)]
        struct Ending {
            stop_reason: Option<String>,
        }
        let Kind { kind } = serde_json::from_slice(data).map_err(unreadable)?;
        let is_content = kind.starts_with("content_block_");
        if matches!(&*kind, "message_delta" | "message_stop") && !self.has_started
            || is_content && (!self.has_started || self.stop.is_some())
        {
            return Err(disordered());
        }
        match &*kind {
            "message_start" => {
                let Started { message } = parse(data)?;
                if std::mem::replace(&mut self.has_started, true) {
                    return Err(disordered());
                }
                self.model = message.model;
                self.used.add(message.usage.as_ref());
                // This is from before anything was written, so it says nothing about the end.
                (self.used.output, self.used.searches) = (None, None);
            }
            "content_block_start" => {
                let Begun { index, content_block } = parse(data)?;
                self.begin(index, content_block, show)?;
            }
            "content_block_delta" => {
                let Added { index, delta } = parse(data)?;
                if let Delta::Other = delta {
                    // Whatever has to go back as it came cannot be read together with its type.
                    let Citing { delta: Cited { citation } } = parse(data)?;
                    self.open(index)?.citations.extend(citation);
                }
                self.add(index, delta, show)?;
            }
            "content_block_stop" => {
                let Ended { index } = parse(data)?;
                let block = self.open(index)?;
                block.is_open = false;
                let call = block.remote()?;
                self.asked.extend(call);
            }
            "message_delta" => {
                let Changed { delta, usage } = parse(data)?;
                self.used.add(usage.as_ref());
                self.stop = delta.stop_reason.or(self.stop.take());
            }
            "message_stop" => {
                let usage = self.used.total();
                let failed = |failure| Failure { fate: Fate::Ended, usage: usage.map(Box::new), ..failure };
                let mut web = self.looked;
                web.paid =
                    self.used.searches.filter(|_| self.has_web).map(|paid| u32::try_from(paid).unwrap_or(u32::MAX));
                let sample = self.finish().map_err(failed)?;
                return Ok(Some(Sample { usage, model: self.model.take(), web, ..sample }));
            }
            "error" => {
                let error: Value = parse(data)?;
                let Meaning { code, pauses, told, .. } = explain(200, &error);
                let told = Some(Box::new(Told { event: Some("error"), ..told }));
                let reason = if pauses { Reason::Paused } else { Reason::Failed };
                let code = if code == "http_200" { "unknown".into() } else { code };
                // What it has cost by then stays unknown, because only the end of a response says that.
                return Err(Failure { fate: Fate::Ended, told, ..Failure::new(reason, code) });
            }
            // A ping, or something new that is not part of the message.
            _ => {}
        }
        Ok(None)
    }

    fn begin(
        &mut self,
        index: usize,
        fields: BTreeMap<String, Box<RawValue>>,
        show: &mut dyn FnMut(Show<'_>),
    ) -> Result<(), Failure> {
        if index != self.blocks.len() {
            return Err(disordered());
        }
        if index >= BLOCKS {
            return Err(Trouble::TooLarge.into());
        }
        let mut block = Block {
            kind: Kind::Text,
            fields,
            text: String::new(),
            signature: String::new(),
            citations: Vec::new(),
            is_open: true,
        };
        let kind: String = block.field("type")?;
        (block.kind, block.text) = match &*kind {
            "text" => (Kind::Text, block.field("text")?),
            "thinking" => (Kind::Thinking, block.field("thinking")?),
            "redacted_thinking" => (Kind::Redacted, String::new()),
            "tool_use" => (Kind::Call, String::new()),
            "server_tool_use"
                if self.has_web
                    && let Some(what) = web::what(&block.field::<String>("name")?) =>
            {
                show(Show::Web(&Act { what, ..Act::default() }));
                (Kind::Remote, String::new())
            }
            "web_search_tool_result" | "web_fetch_tool_result" if self.has_web => {
                let result = serde_json::to_value(&block.fields).map_err(unreadable)?;
                if let Some(act) = web::act(&result, &mut self.asked) {
                    self.looked.count(&act);
                    show(Show::Web(&act));
                }
                (Kind::Remote, String::new())
            }
            // It could ask for something, and leaving it out would change what the model has said.
            _ => return Err(Failure::new(Reason::Failed, "unsupported_content")),
        };
        block.signature = block.field("signature")?;
        if block.kind == Kind::Text {
            block.citations = block.field::<Option<_>>("citations")?.unwrap_or_default();
        }
        let (is_text, first) = (block.kind == Kind::Text, block.text.clone());
        self.blocks.push(block);
        if is_text {
            self.show(index, &first, show);
        }
        Ok(())
    }

    fn open(&mut self, index: usize) -> Result<&mut Block, Failure> {
        self.blocks.get_mut(index).filter(|block| block.is_open).ok_or_else(disordered)
    }

    fn add(&mut self, index: usize, delta: Delta, show: &mut dyn FnMut(Show<'_>)) -> Result<(), Failure> {
        let argument_bytes = self.argument_bytes;
        let block = self.open(index)?;
        match (block.kind, delta) {
            (Kind::Text, Delta::Text { text: piece }) => {
                block.text.push_str(&piece);
                self.show(index, &piece, show);
            }
            (Kind::Thinking, Delta::Thinking { thinking }) => block.text.push_str(&thinking),
            (Kind::Thinking, Delta::Signature { signature }) => block.signature.push_str(&signature),
            (Kind::Call | Kind::Remote, Delta::InputJson { partial_json }) => {
                let is_too_large = block.text.len() + partial_json.len() > CALL_BYTES
                    || argument_bytes + partial_json.len() > CALLS_BYTES;
                if is_too_large {
                    return Err(Trouble::TooLarge.into());
                }
                block.text.push_str(&partial_json);
                self.argument_bytes += partial_json.len();
            }
            // Something new about a text or a thought, such as how long it is.
            (Kind::Text | Kind::Thinking | Kind::Redacted, Delta::Other) => {}
            _ => return Err(disordered()),
        }
        Ok(())
    }

    /// Shows a piece of text. Whatever comes between two texts parts them.
    fn show(&mut self, index: usize, piece: &str, show: &mut dyn FnMut(Show<'_>)) {
        if piece.is_empty() {
            return;
        }
        if self.shown.replace(index).is_some_and(|last| last + 1 < index) {
            show(Show::Text("\n\n"));
        }
        show(Show::Text(piece));
    }

    /// What these tools have done for a response that has not been completed. Of a call that nothing has come of, nobody knows
    /// more than that it had begun.
    fn lost(&self) -> Option<Box<Counts>> {
        let has_begun =
            |block: &&Block| block.kind == Kind::Remote && block.is_open && block.fields.contains_key("name");
        let others = self.asked.len() + self.blocks.iter().filter(has_begun).count();
        // If it has come to an end of some kind, this says what has a price.
        let paid = self.stop.as_ref().and(self.used.searches).and_then(|searches| u32::try_from(searches).ok());
        let counts = Counts { others: self.looked.others + others as u32, paid, ..self.looked };
        Some(counts).filter(Counts::is_any).map(Box::new)
    }

    fn finish(&mut self) -> Result<Sample, Failure> {
        let blocks = std::mem::take(&mut self.blocks);
        let cut_short = |code: &'static str| Err(Failure::new(Reason::Incomplete, code));
        let has_calls = blocks.iter().any(|block| block.kind == Kind::Call);
        let continues = match self.stop.as_deref().ok_or_else(disordered)? {
            "end_turn" if !has_calls => false,
            // What it has asked for at Anthropic next to that happens once these calls have their results.
            "tool_use" if has_calls => !self.asked.is_empty(),
            "pause_turn" if self.has_web && !has_calls => true,
            "refusal" => {
                // What it had said by then is no answer, and nothing of it may go back.
                return Ok(Sample { text: words(&blocks), refused: true, ..Sample::default() });
            }
            "max_tokens" => return cut_short("max_output_tokens"),
            "model_context_window_exceeded" => return cut_short("context_length_exceeded"),
            "pause_turn" => return cut_short("unexpected_pause"),
            "schema_enforcement_failed" => {
                return Err(Failure::new(Reason::Failed, "schema_enforcement_failed"));
            }
            // Nothing in a request asks for this, so nobody can tell what it means.
            _ => return Err(Failure::new(Reason::Failed, "unexpected_stop")),
        };
        if blocks.iter().any(|block| block.is_open) {
            return Err(disordered());
        }
        let mut calls: Vec<Call> = Vec::new();
        for block in blocks.iter().filter(|block| block.kind == Kind::Call) {
            let (id, name): (String, String) = (block.field("id")?, block.field("name")?);
            if id.is_empty() || name.is_empty() || calls.iter().any(|call| call.id == id) {
                return Err(disordered());
            }
            calls.push(Call { id, name, arguments: block.arguments()? });
        }
        // Whoever asks for a check is not done, so text next to that is a remark. Neither a report nor a note asks for
        // anything.
        let asks = calls.iter().any(|call| ![REPORT.name, NOTE.name].contains(&&*call.name));
        let is_blank = |text: &str| text.trim().is_empty();
        // What somebody says before they look something up is not what they report on afterwards, unless it is more than a
        // remark. Many remarks are not more than that either.
        let last = blocks.iter().rposition(|block| block.kind == Kind::Remote).map_or(0, |last| last + 1);
        let said = words(&blocks);
        let is_earlier = last > 0 && !calls.is_empty() && is_blank(&words(&blocks[last..]));
        let mut parts = blocks[..last].split(|block| block.kind == Kind::Remote);
        let is_remark = asks || is_earlier && parts.all(|part| words(part).trim().len() <= REMARK);
        let remarks = if is_remark || continues { said.trim().len() } else { 0 };
        // Nobody has counted what came last if nothing was written after it.
        let is_result = |block: &&Block| block.fields.contains_key("tool_use_id");
        let unread = blocks.iter().rev().take_while(is_result).map(Block::length).sum();
        let text = if is_remark || continues || is_blank(&said) { String::new() } else { said };
        if text.is_empty() && calls.is_empty() && !continues {
            return cut_short("empty_response");
        }
        let mut replay = Vec::with_capacity(blocks.len() + 1);
        if blocks.iter().any(|block| matches!(block.kind, Kind::Thinking | Kind::Redacted)) {
            replay.push(RawValue::from_string(self.prefix.clone()).map_err(unreadable)?);
        }
        // Anthropic does not take a text back that has nothing to read in it, and no thought either if anything before it is
        // missing.
        let mut is_whole = true;
        for block in blocks {
            let is_thought = matches!(block.kind, Kind::Thinking | Kind::Redacted);
            if block.kind == Kind::Text && is_blank(&block.text) {
                is_whole = false;
            } else if is_whole || !is_thought {
                replay.push(block.whole()?);
            }
        }
        Ok(Sample { text, remarks, calls, replay, continues, unread, ..Sample::default() })
    }
}

/// Everything that a response says, just like [`Reply::show`] has shown it.
fn words(blocks: &[Block]) -> String {
    let (mut words, mut last) = (String::new(), None);
    for (index, block) in blocks.iter().enumerate() {
        if block.kind == Kind::Text && !block.text.is_empty() {
            if last.replace(index).is_some_and(|last| last + 1 < index) {
                words.push_str("\n\n");
            }
            words.push_str(&block.text);
        }
    }
    words
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Delta {
    #[serde(rename = "text_delta")]
    Text { text: String },
    #[serde(rename = "thinking_delta")]
    Thinking { thinking: String },
    #[serde(rename = "signature_delta")]
    Signature { signature: String },
    #[serde(rename = "input_json_delta")]
    InputJson { partial_json: String },
    #[serde(other)]
    Other,
}

/// What a response has used so far. Every number counts from its beginning, and later ones replace earlier ones.
#[derive(Default)]
struct Used {
    input: Option<u64>,
    read: Option<u64>,
    written: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    /// How many searches have a price.
    searches: Option<u64>,
    is_odd: bool,
    tier: Option<String>,
    region: Option<String>,
}

impl Used {
    fn add(&mut self, usage: Option<&Value>) {
        let Some(usage) = usage.filter(|usage| !usage.is_null()) else { return };
        self.is_odd |= !usage.is_object();
        for (path, name) in [("/service_tier", &mut self.tier), ("/inference_geo", &mut self.region)] {
            if let Some(known) = usage.pointer(path).and_then(Value::as_str) {
                *name = Some(known.to_owned());
            }
        }
        for (path, count) in [
            ("/input_tokens", &mut self.input),
            ("/cache_read_input_tokens", &mut self.read),
            ("/cache_creation_input_tokens", &mut self.written),
            ("/output_tokens", &mut self.output),
            ("/output_tokens_details/thinking_tokens", &mut self.reasoning),
            ("/server_tool_use/web_search_requests", &mut self.searches),
        ] {
            match usage.pointer(path) {
                None | Some(Value::Null) => {}
                Some(value) => match tokens(value) {
                    None => self.is_odd = true,
                    known => *count = known,
                },
            }
        }
    }

    /// The three kinds of input do not contain each other. If anything is odd, nothing counts as known.
    fn total(&self) -> Option<Usage> {
        let (input, output) = (self.input.filter(|_| !self.is_odd)?, self.output?);
        let input = input.checked_add(self.read.unwrap_or(0))?.checked_add(self.written.unwrap_or(0))?;
        let reasoning = self.reasoning.filter(|reasoning| *reasoning <= output);
        let served = match (self.tier.as_deref(), self.region.as_deref()) {
            (Some(tier), _) if tier != "standard" => Served::Otherwise,
            (_, None | Some("global" | "not_available")) => Served::Usual,
            (_, Some("us")) => Served::Regional,
            _ => Served::Otherwise,
        };
        Some(Usage { input, cached: self.read, written: self.written, output, reasoning, served })
    }
}

fn parse<'a, T: Deserialize<'a>>(data: &'a [u8]) -> Result<T, Failure> {
    serde_json::from_slice(data).map_err(unreadable)
}

fn unreadable(_: serde_json::Error) -> Failure {
    disordered()
}

/// Something in a response is not where it has to be.
fn disordered() -> Failure {
    Failure::new(Reason::Interrupted, "unreadable_response")
}

/// The errors that Anthropic documents, and whether the user can go on once their key allows it again.
const CODES: [(&str, bool); 11] = [
    ("api_error", false),
    ("authentication_error", true),
    ("billing_error", true),
    ("enforced_spend_limit_reached", true),
    ("invalid_request_error", false),
    ("not_found_error", false),
    ("overloaded_error", true),
    ("permission_error", true),
    ("rate_limit_error", true),
    ("request_too_large", false),
    ("timeout_error", false),
];

/// What an error means. Its message can quote what the user wrote, so it is only compared and never shown.
fn explain(status: u16, error: &Value) -> Meaning {
    let field = |path: &str| error.pointer(path).and_then(Value::as_str).unwrap_or_default();
    let says = |words: &str| field("/error/message").contains(words);
    let kind = field("/error/type");
    // It can only be about these if a request contains them.
    let message = field("/error/message").to_ascii_lowercase();
    let is_web = ["web search", "web_search", "web fetch", "web_fetch"].iter().any(|name| message.contains(name));
    let special = match kind {
        "invalid_request_error" if is_web && message.contains("not enabled") => Some(("web_unsupported", false)),
        "invalid_request_error" if says("anthropic-workspace-id") => Some(("workspace_required", true)),
        "invalid_request_error" if says("credit balance is too low") => Some(("billing_error", true)),
        "invalid_request_error" if says("API usage limits") => Some(("enforced_spend_limit_reached", true)),
        "invalid_request_error" if says("prompt is too long") => Some(("context_length_exceeded", false)),
        "invalid_request_error" if says("content filtering policy") => Some(("content_policy_violation", false)),
        _ => None,
    };
    let known = |name: &str| CODES.into_iter().find(|(code, _)| *code == name);
    // Its errors have a type and rarely anything else that could be a code.
    let place = error.get("error").filter(|error| !error.is_null());
    let code = match place {
        Some(place) if !place.is_object() => Naming::Malformed,
        None if !error.is_object() => Naming::Malformed,
        place => naming(place.and_then(|error| error.get("type")), |kind| known(kind).is_some()),
    };
    let told = |code| Told { event: None, code, kind: None, parameter: None, cause: None };
    match special.or_else(|| known(field("/error/details/error_code"))).or_else(|| known(kind)) {
        Some((code, pauses)) => Meaning { code: code.into(), pauses, is_refusal: false, told: told(Naming::Known) },
        // Something in front of the provider can say so, and that is about the history as well.
        None if status == 413 => {
            Meaning { code: "request_too_large".into(), pauses: false, is_refusal: false, told: told(code) }
        }
        None => {
            let pauses = matches!(status, 401..=403 | 429 | 529);
            Meaning { code: format!("http_{status}").into(), pauses, is_refusal: false, told: told(code) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_of_a_remote_tool_goes_back_as_it_came() {
        let blocks = [
            json!({"type": "text", "text": "Let me look."}),
            json!({"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {"query": "x"}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": []}),
        ];
        let play = |has_web| {
            let mut events = vec![json!({"type": "message_start", "message": {}})];
            for (index, block) in blocks.iter().enumerate() {
                events.push(json!({"type": "content_block_start", "index": index, "content_block": block}));
                events.push(json!({"type": "content_block_stop", "index": index}));
            }
            events.push(json!({"type": "message_delta", "delta": {"stop_reason": "pause_turn"}}));
            events.push(json!({"type": "message_stop"}));
            let mut reply = Reply { has_web, ..Reply::default() };
            events.iter().find_map(|event| reply.event(event.to_string().as_bytes(), &mut |_| {}).transpose()).unwrap()
        };
        assert_eq!(play(false).unwrap_err().code, "unsupported_content");
        let sample = play(true).unwrap();
        assert!(sample.continues && sample.text.is_empty() && sample.calls.is_empty());
        let items = [Item::User("Hello".into()), Item::Model(sample.replay)];
        let body: Value = serde_json::from_str(&ask(&items, false, Web::Live)).unwrap();
        assert_eq!(body["messages"][1], json!({"role": "assistant", "content": blocks}));
        assert_eq!(body["messages"].as_array().unwrap().len(), 2, "nothing comes after what goes on");
    }

    #[test]
    fn a_request_for_words_only_leaves_everything_else_as_it_was() {
        let tool = crate::engine::Tool { name: "note", about: "Notes.", schema: r#"{"type":"object"}"# };
        let items = [Item::User("prove it".into()), Item::Offer(tool), Item::Guidance("go on".into())];
        let (free, bound) = (body(&items, false), body(&items, true));
        assert!(!free.contains("tool_choice"));
        // It comes last, and the tools stay. Without them, thoughts would not be taken back any more.
        assert_eq!(bound, format!(r#"{},"tool_choice":{{"type":"none"}}}}"#, free.strip_suffix('}').unwrap()));
        // Without any tools there is nothing to choose from.
        assert_eq!(body(&items[..1], true), body(&items[..1], false));
    }

    fn body(items: &[Item], only_words: bool) -> String {
        ask(items, only_words, Web::Off)
    }

    fn ask(items: &[Item], only_words: bool, web: Web) -> String {
        let provider = Anthropic {
            client: Arc::new(Client::new(false)),
            api: String::new(),
            model: "claude-test".into(),
            traits: (FACTS.traits)("claude-test"),
            effort: None,
            instructions: "",
            workspace: None,
            tariff: None,
            credential: Box::new(Nobody),
        };
        let request = Request { items, deadline: None, output: None, only_words, is_native: false, web };
        String::from_utf8(
            provider.body(&request, "", &hosted(1_000_000)[..if request.web.is_on() { 2 } else { 0 }]).unwrap(),
        )
        .unwrap()
    }

    struct Nobody;

    impl Credential for Nobody {
        fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<zeroize::Zeroizing<String>, Failure> {
            unreachable!("nothing is sent")
        }
    }
}
