//! What OpenAI's guide to persistent reasoning says about a request, read once more and independently of Lemma: when the
//! model has to be done, and what is wrong with a request that does not say it right.

use serde_json::{Value, json};

use super::server::Reply;

pub const DAY: i64 = 24 * 60 * 60 * 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The request itself is wrong.
    Wrong(String),
    /// The time is over, and nothing in the request renews it.
    Late,
    /// The model may work until then. There is a reason if this is news.
    Until(i64, Option<&'static str>),
}

/// Days since 1970 of a date, and the other way round.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

pub fn stamp(time: i64) -> String {
    let (day, rest) = (time.div_euclid(DAY), time.rem_euclid(DAY) / 1_000);
    let year = (1970..).find(|year| days(year + 1, 1, 1) > day).unwrap();
    let month = (1..=12).rev().find(|month| days(year, *month, 1) <= day).unwrap();
    let day = day - days(year, month, 1) + 1;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3_600, rest / 60 % 60, rest % 60)
}

pub fn time(stamp: &str) -> i64 {
    let number = |range: std::ops::Range<usize>| stamp[range].parse::<i64>().unwrap();
    let seconds = (number(11..13) * 60 + number(14..16)) * 60 + number(17..19);
    days(number(0..4), number(5..7), number(8..10)) * DAY + seconds * 1_000
}

pub fn is_native(body: &Value) -> bool {
    !body["reasoning"]["experimental"].is_null()
}

/// The items that only such a request can contain.
fn is_timed(item: &Value) -> bool {
    let kinds =
        ["reasoning_deadline", "current_time_reminder", "clock_call", "clock_call_output", "configuration_update"];
    item["type"].as_str().is_some_and(|kind| kinds.contains(&kind))
}

pub fn judge(body: &Value, now: i64) -> Verdict {
    let wrong = |words: &str| Verdict::Wrong(words.into());
    let input: Vec<&Value> = body["input"].as_array().unwrap().iter().collect();
    let clock = json!([{"type": "clock"}]);
    if !is_native(body) {
        // The guide does not say what becomes of them, so nobody may count on anything.
        return if input.iter().any(|item| is_timed(item)) {
            wrong("items about time")
        } else if ["tools", "include", "max_tool_calls", "background"].iter().any(|field| body.get(field).is_some()) {
            wrong("a native field")
        } else {
            Verdict::Until(i64::MAX, None)
        };
    }
    let renewal = json!({"experimental": {"persistent": {"deadline": "24h"}}});
    for (is_right, what) in [
        (body["model"] == "gpt-6.3-astra", "the model"),
        (body["reasoning"] == renewal, "the reasoning"),
        (body["tools"] == clock, "the clock"),
        (body["include"] == json!(["reasoning.encrypted_content"]), "the thoughts"),
        (body["store"] == false && body["stream"] == true, "the way it goes"),
        (body["max_output_tokens"].is_u64() && body["service_tier"] == "default", "the price"),
    ] {
        if !is_right {
            return wrong(what);
        }
    }
    for field in ["background", "conversation", "truncation", "multi_agent", "previous_response_id", "prompt_cache_key"]
    {
        if body.get(field).is_some() {
            return wrong(field);
        }
    }
    // Every call of a tool that is not OpenAI's own needs a result.
    let of = |kind: &str| -> Vec<&Value> {
        input.iter().filter(|item| item["type"] == kind).map(|item| &item["call_id"]).collect()
    };
    if of("function_call").iter().any(|call| !of("function_call_output").contains(call)) {
        return wrong("a call without a result");
    }
    let (mut until, mut renewed, mut has_answered) = (None, None, false);
    for item in input {
        match item["type"].as_str() {
            Some("reasoning_deadline") => (until, renewed) = (Some(time(item["deadline"].as_str().unwrap())), None),
            Some("configuration_update") if item["reasoning"] == renewal => renewed = Some("updated"),
            Some("configuration_update") => return wrong("an update"),
            Some("function_call") => has_answered = false,
            Some("message") if item["role"] == "assistant" => has_answered = item["phase"] != "commentary",
            _ if item["role"] == "user" && std::mem::take(&mut has_answered) && until.is_some() => {
                renewed = Some("turn_start");
            }
            _ => {}
        }
    }
    match until {
        None => Verdict::Until(now + DAY, Some("activated")),
        Some(_) if renewed.is_some() => Verdict::Until(now + DAY, renewed),
        Some(until) if until <= now => Verdict::Late,
        Some(until) => Verdict::Until(until, None),
    }
}

/// The items that come before the model's own: what is news about its time, and what time it is.
pub fn opening(verdict: &Verdict, now: i64) -> Vec<Value> {
    let Verdict::Until(until, reason) = verdict else { panic!("{verdict:?}") };
    let deadline = reason.map(|reason| {
        json!({"type": "reasoning_deadline", "id": format!("rd_{until}"), "deadline": stamp(*until), "reason": reason})
    });
    let reminder = json!({"type": "current_time_reminder", "id": format!("ctr_{now}"), "current_time": stamp(now)});
    deadline.into_iter().chain([reminder]).collect()
}

/// The model looks at the clock. Nobody here has to answer that.
pub fn look(id: &str, now: i64) -> [Value; 2] {
    let call = format!("clock_{id}");
    [
        json!({"type": "clock_call", "id": format!("cc_{id}"), "call_id": call}),
        json!({"type": "clock_call_output", "id": format!("cco_{id}"), "call_id": call, "output": stamp(now)}),
    ]
}

pub fn thought(id: &str) -> Value {
    json!({"type": "reasoning", "id": format!("rs_{id}"), "summary": [], "encrypted_content": format!("sealed-{id}==")})
}

pub fn words(phase: &str, text: &str) -> Value {
    json!({"type": "message", "id": format!("msg_{}", text.len()), "role": "assistant", "status": "completed",
        "phase": phase, "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

pub fn call(id: &str, name: &str, arguments: Value) -> Value {
    json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id, "name": name,
        "arguments": arguments.to_string(), "status": "completed"})
}

/// A whole response with these items.
pub fn complete(reply: &mut Reply, output: &[Value], (input, written): (u64, u64)) {
    let usage = json!({"input_tokens": input, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": written,
        "output_tokens_details": {"reasoning_tokens": written / 2}, "total_tokens": input + written});
    reply.stream();
    for (index, item) in output.iter().enumerate() {
        reply.event(&json!({"type": "response.output_item.done", "output_index": index, "item": item}));
    }
    let response = json!({"id": "resp_1", "status": "completed", "model": "gpt-6.3-astra", "output": output,
        "usage": usage, "service_tier": "default"});
    reply.event(&json!({"type": "response.completed", "response": response}));
    reply.end();
}

/// The time was over before the next step of the model could begin.
pub fn expire(reply: &mut Reply, output: &[Value], (input, written): (u64, u64)) {
    reply.stream();
    for (index, item) in output.iter().enumerate() {
        reply.event(&json!({"type": "response.output_item.done", "output_index": index, "item": item}));
    }
    let response = json!({"id": "resp_1", "status": "incomplete", "service_tier": "default",
        "incomplete_details": {"reason": "reasoning_deadline_exceeded"},
        "usage": {"input_tokens": input, "output_tokens": written}});
    reply.event(&json!({"type": "response.incomplete", "response": response}));
    reply.end();
}

/// How a request that is wrong or late is turned away. The guide gives the status and nothing else.
pub fn turn_away(reply: &mut Reply, words: &str) {
    let error = json!({"type": "invalid_request_error", "code": null, "param": null, "message": words});
    reply.json(400, &json!({"error": error}));
}
