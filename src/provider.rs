//! What the adapters of all providers have in common, and what Lemma has to know about each provider besides its protocol.
//!
//! Another provider needs an adapter with its [`Facts`], a [`Vendor`], and its place in [`crate::connect`].

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::cancel::Cancel;
use crate::context::Room;
use crate::engine::{Cause, Failure, Fate, Naming, Sample, Show, Told};
use crate::http::{self, Client, Course, Response, Trouble, has_key, is_harmless};
use crate::price::Tariff;
use crate::turn::{Bound, Reason};
use crate::web::Web;
use crate::{anthropic, openai};

/// Everything that one response may send.
pub const RESPONSE_BYTES: usize = 64 * 1024 * 1024;
/// The most that one response should write, thoughts included, even if a model could write more. This is what the
/// documentation starts with for models that think hard.
const OUTPUT: u64 = 64_000;
const ERROR_BYTES: usize = 64 * 1024;
/// Everything that a list of models may send.
pub const LIST_BYTES: usize = 4 * 1024 * 1024;
pub const LIST_TIME: Duration = Duration::from_secs(30);

/// Whose models answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    OpenAi,
    Anthropic,
}

/// What does not depend on anybody's account.
pub struct Facts {
    /// What arguments, saved conversations and the protected storage call this provider. It never changes.
    pub word: &'static str,
    /// For people.
    pub name: &'static str,
    pub api: &'static str,
    /// Where the owner of a key finds it.
    pub keys: &'static str,
    /// What stays on the screen for as long as a key pays.
    pub billing: &'static [&'static str],
    /// Known models and their names, beginning with the one for everyday work.
    pub models: &'static [(&'static str, &'static str)],
    /// What is known about a model without asking. A name that only looks like a known one says nothing.
    pub traits: fn(&str) -> Traits,
    /// What a key pays for a model, if that is known.
    pub tariff: fn(&str) -> Option<Tariff>,
    /// The effort for whoever has not chosen any. Without one the model decides.
    pub effort: Option<&'static str>,
}

impl Vendor {
    pub const ALL: [Self; 2] = [Self::OpenAi, Self::Anthropic];

    pub fn facts(self) -> &'static Facts {
        match self {
            Self::OpenAi => &openai::FACTS,
            Self::Anthropic => &anthropic::FACTS,
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|vendor| vendor.facts().word == word)
    }

    /// Whether a model with these traits can look around in public like that, as far as its provider says. Its account may
    /// still not allow it, and only the answer to a question says so. Anthropic cannot be told to stay with what it has
    /// kept from before.
    pub fn searches(self, web: Web, traits: &Traits) -> bool {
        match self {
            Self::OpenAi => web.is_on(),
            Self::Anthropic => web == Web::Live && traits.web != Some(false),
        }
    }
}

/// How much a model may think, for requests and for people.
pub const EFFORTS: [(&str, &str); 5] =
    [("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra High"), ("max", "Max")];

/// What a model can do. Whatever nobody has said is missing or false.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Traits {
    /// The [`EFFORTS`] that it accepts.
    pub efforts: Vec<String>,
    /// It decides by itself when to think, if a request allows that.
    pub adaptive: bool,
    /// The most tokens that it can read and write together.
    pub context: Option<u64>,
    /// The most tokens that it can write in one response.
    pub output: Option<u64>,
    /// It can call tools. Persist needs that.
    pub tools: bool,
    /// It can search the web at its provider. Missing if nobody has said anything about that.
    pub web: Option<bool>,
    /// It takes pictures. The same holds here.
    pub images: Option<bool>,
}

impl Traits {
    pub fn accepts(&self, effort: &str) -> bool {
        self.efforts.iter().any(|accepted| accepted == effort)
    }

    /// What a request to such a model may contain. The provider adds something of its own to the instructions.
    pub fn room(&self, instructions: &str) -> Room {
        const ADDED: u64 = 1_000;
        let usual = Room::default();
        let output = self.output.map_or(usual.output, |most| most.min(OUTPUT));
        let base = instructions.len() as u64 + ADDED;
        Room { context: self.context.unwrap_or(usual.context), output, base, tools: self.tools }
    }
}

/// What has become of a model's own thoughts, which have to go back to it with every request. Nobody here can read them,
/// so there are only numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Thoughts {
    /// How many the request has contained.
    pub sent: u32,
    /// How many of these were sealed, and how long everything is that was sealed, exactly as it stands in the request.
    pub sealed: u32,
    pub sealed_bytes: u64,
    /// How many have come back. Missing if the response is not complete.
    pub returned: Option<u32>,
    pub removals: Removals,
    /// How far back the model was to read them, if the provider has said so.
    pub context: Option<&'static str>,
}

/// Which thoughts a provider has left out of a request, in its own words. Whether a model has used the others, nobody
/// says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Removals {
    /// It has not said anything. Some can be missing all the same.
    #[default]
    Unavailable,
    /// There is something else where this belongs.
    Malformed,
    /// How many for each of the [`REMOVED`] reasons.
    Known([u32; REMOVED.len()]),
}

/// Why a provider leaves out a thought. The last one stands for everything that has another name.
pub const REMOVED: [&str; 6] =
    ["prefix_mismatch", "model_mismatch", "organization_mismatch", "end_user_mismatch", "turn_boundary", "other"];

/// A model that can be chosen.
#[derive(Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub name: Option<String>,
    /// Missing if the provider does not describe its models.
    pub traits: Option<Traits>,
}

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

/// Sends a question. If nothing comes back, this still says how long that took.
pub fn ask(
    client: &Client,
    question: http::Request<'_>,
    deadline: Option<Instant>,
    cancel: &Cancel,
) -> Result<Response, Failure> {
    let sent = question.body.as_ref().map_or(0, |(_, body)| body.len() as u64);
    let begun = Instant::now();
    client.send(question, deadline, cancel).map_err(|trouble| {
        let total = begun.elapsed();
        let course = Course { begun: Some(begun), sent, silence: total, total, ..Course::default() };
        cut_off(trouble.into(), None, course)
    })
}

/// Takes the data of one event and returns the complete response with the last one. Whatever a person can read goes to
/// the function that comes along.
type Take<'a> = dyn FnMut(&[u8], &mut dyn FnMut(Show<'_>)) -> Result<Option<Sample>, Failure> + 'a;

/// Reads a stream until `event` returns the complete response. Whatever comes after that is of no interest. `complete` is
/// the event with which this provider ends a response, unless it says something else.
pub fn receive(
    mut response: Response,
    complete: &'static str,
    show: &mut dyn FnMut(Show<'_>),
    event: &mut Take<'_>,
) -> Result<Sample, Failure> {
    let trace = trace(&response);
    let (mut events, mut first_event, mut last, mut first) = (0, None, None, None);
    let mut read = || {
        let (mut decoder, mut total) = (crate::sse::Decoder::default(), 0);
        while let Some(chunk) = response.chunk()? {
            total += chunk.len();
            // Whoever takes the words can be slow. That says nothing about the connection.
            let (at, mut end) = (response.course.data, None);
            let taken = decoder.push(&chunk, &mut |data| {
                if end.is_none() {
                    let result = event(data, &mut |part| {
                        if matches!(part, Show::Text(_)) {
                            first = first.or(at);
                        }
                        show(part);
                    });
                    if result.as_ref().map_or_else(|failure| failure.fate == Fate::Ended, |_| true) {
                        (events, first_event, last) = (events + 1, first_event.or(at), at);
                    }
                    end = result.transpose();
                }
            });
            if let Some(end) = end {
                return end;
            }
            if taken.is_err() || total > RESPONSE_BYTES {
                return Err(Trouble::TooLarge.into());
            }
        }
        Err(response.end().into())
    };
    let reply = read();
    let end = match &reply {
        Err(failure) if failure.fate != Fate::Ended => None,
        Err(Failure { told: Some(told), .. }) => told.event,
        _ => Some(complete),
    };
    let total = response.begun.elapsed();
    let course = Course { events, first_event, event: last, text: first, end, total, ..response.course };
    match reply {
        Ok(sample) => {
            response.recycle();
            let harmless = |name: Option<String>| name.filter(|name| is_harmless(name) && !has_key(name));
            let (model, effort) = (harmless(sample.model), harmless(sample.effort));
            Ok(Sample { trace: Some(trace), course: Some(course), model, effort, ..sample })
        }
        Err(failure) => Err(cut_off(failure, Some(trace), course)),
    }
}

/// Adds what is known about a response that brought no answer. If it broke off, the times say more than anything else.
/// Otherwise it is what the provider has said.
fn cut_off(failure: Failure, trace: Option<String>, course: Course) -> Failure {
    let said = failure.told.as_deref().and_then(Told::words);
    let detail = if failure.reason == Reason::Interrupted {
        let mut detail = trace.unwrap_or_else(|| "no HTTP response".into());
        detail += &format!(", ended after {}", seconds(course.total));
        for (what, at) in [("data", course.data), ("event", course.event)] {
            if let Some(at) = at {
                detail += &format!(", last {what} after {}", seconds(at));
            }
        }
        Some(detail)
    } else {
        trace.map(|trace| [Some(trace), said].into_iter().flatten().collect::<Vec<_>>().join(", "))
    };
    Failure { detail, course: Some(Box::new(course)), ..failure }
}

pub fn seconds(time: Duration) -> String {
    format!("{:.1} s", time.as_secs_f64())
}

/// Names a response for whoever has to look into it.
fn trace(response: &Response) -> String {
    let mut trace = format!("HTTP {}", response.status);
    if let Some(id) = &response.id {
        trace += &format!(", request {id}");
    }
    trace
}

/// How somebody has named the cause of a failure, if there is anything where the name belongs.
pub fn naming(name: Option<&Value>, is_known: impl Fn(&str) -> bool) -> Naming {
    match name {
        None => Naming::Missing,
        Some(Value::Null) => Naming::Null,
        Some(Value::String(name)) if is_known(name) => Naming::Known,
        Some(Value::String(name)) if is_harmless(name) && !has_key(name) => Naming::Unfamiliar,
        Some(Value::String(name)) if !name.is_empty() => Naming::Withheld,
        Some(_) => Naming::Malformed,
    }
}

impl Told {
    /// For example `response.failed without a code, type server_error`. The code itself has its own place if it is known.
    fn words(&self) -> Option<String> {
        let mut words = self.event?.to_owned();
        words += match self.code {
            Naming::Known => "",
            Naming::Unfamiliar => " with an unfamiliar code",
            Naming::Withheld => " with a code that is not shown",
            Naming::Null => " with null for a code",
            Naming::Missing => " without a code",
            Naming::Malformed => " with a malformed error",
        };
        if let Some(kind) = self.kind.filter(|_| self.code != Naming::Known) {
            words += &format!(", type {kind}");
        }
        for more in [self.parameter.as_ref().map(|parameter| format!("parameter {parameter}")), self.why()] {
            words.extend(more.map(|more| format!(", {more}")));
        }
        Some(words)
    }

    /// The most that a comparison can say about this. An error with a new code is unclear anyway.
    fn why(&self) -> Option<String> {
        let why = match self.cause? {
            Cause::Policy => "probably because of a policy",
            _ if self.code != Naming::Known => return None,
            Cause::Input => "a mistake in the request",
            Cause::Unknown => "a policy or a mistake in the request",
        };
        Some(why.into())
    }
}

/// What an adapter makes of an error.
pub struct Meaning {
    pub code: std::borrow::Cow<'static, str>,
    /// The user can go on once their account or key allows it again.
    pub pauses: bool,
    /// This error comes before any model has seen the request, whatever the status says.
    pub is_refusal: bool,
    pub told: Told,
}

/// Explains a response that is not a stream. Its body may have any shape.
pub fn rejection(mut response: Response, explain: fn(u16, &Value) -> Meaning) -> Failure {
    let (status, wait) = (response.status, response.retry_after);
    let mut detail = trace(&response);
    // Nobody has said how it failed if nothing came, or not all of it.
    let body = response.rest(ERROR_BYTES).ok().filter(|body| !body.is_empty());
    let error: Value = body.as_deref().and_then(|body| serde_json::from_slice(body).ok()).unwrap_or_default();
    let course = Course { total: response.begun.elapsed(), ..response.course };
    let Meaning { code, pauses, is_refusal, told } = explain(status, &error);
    for more in [told.parameter.as_ref().map(|parameter| format!("parameter {parameter}")), told.why()] {
        detail.extend(more.map(|more| format!(", {more}")));
    }
    if let Some(seconds) = wait {
        detail += &format!(", retry after {seconds} s");
    }
    Failure {
        reason: if pauses { Reason::Paused } else { Reason::Failed },
        code,
        detail: Some(detail),
        told: body.is_some().then(|| Box::new(told)),
        // Only this says no. A server that failed may have done some of the work before, and with anything else nobody
        // knows how far the request has come.
        fate: if is_refusal || (400..500).contains(&status) && status != 408 { Fate::Rejected } else { Fate::Unknown },
        usage: None,
        course: Some(Box::new(course)),
        thoughts: None,
        rest: None,
        web: None,
    }
}

/// What trouble means for anything but a question. That costs nobody anything and can simply be asked again.
pub fn unanswered(trouble: Trouble) -> Failure {
    match trouble {
        Trouble::Late | Trouble::TooLate | Trouble::Silent => Failure::new(Reason::Failed, "no_answer"),
        Trouble::Ended | Trouble::Broken | Trouble::TooLarge => Failure::new(Reason::Failed, "broken_answer"),
        trouble => trouble.into(),
    }
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        let failure = match trouble {
            Trouble::Stopped => Self::new(Reason::Stopped, "stopped"),
            Trouble::Late | Trouble::TooLate => Self::new(Reason::Limit(Bound::Time), "time"),
            Trouble::Unreachable => Self::new(Reason::Failed, "unreachable"),
            Trouble::Untrusted => Self::new(Reason::Failed, "untrusted"),
            Trouble::Silent => Self::new(Reason::Interrupted, "connection_silent"),
            Trouble::Ended => Self::new(Reason::Interrupted, "stream_ended"),
            Trouble::Broken => Self::new(Reason::Interrupted, "connection_lost"),
            Trouble::TooLarge => Self::new(Reason::Interrupted, "response_too_large"),
        };
        let is_unsent = matches!(trouble, Trouble::TooLate | Trouble::Unreachable | Trouble::Untrusted);
        Self { fate: if is_unsent { Fate::Unsent } else { Fate::Unknown }, ..failure }
    }
}

/// Says of a reply whether something about its usage made no sense.
pub fn with_usage(mut result: Result<Sample, Failure>, is_odd: bool) -> Result<Sample, Failure> {
    let course = match &mut result {
        Ok(sample) => sample.course.as_mut(),
        Err(failure) => failure.course.as_deref_mut(),
    };
    if let Some(course) = course {
        course.has_odd_usage = is_odd;
    }
    result
}

/// A number of tokens. Larger numbers are none, and not every program could read them.
pub fn tokens(value: &Value) -> Option<u64> {
    value.as_u64().filter(|count| *count < 1 << 53)
}
