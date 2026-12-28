//! OpenAI's own persistent reasoning, as its guide describes it: the model decides by itself how much it thinks and keeps
//! at one question for up to a day. OpenAI calls this experimental, and only one model can do it.
//! https://developers.openai.com/api/docs/guides/persistent-reasoning

use std::time::Duration;

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::engine::{Item, Native};

const MODEL: &str = "gpt-6.3-astra";
/// The only time that OpenAI takes. A shorter limit of Lemma's own is never presented as this one.
pub const SETTINGS: &str = r#"{"experimental":{"persistent":{"deadline":"24h"}}}"#;
/// How many calls of OpenAI's own tools one response may contain. After each of them it can read everything again. OpenAI
/// does not say whether a look at the clock counts, so this is no promise about what a response costs.
pub const LOOKS: u64 = 2;

pub const NATIVE: Native = Native {
    term: Duration::from_secs(24 * 60 * 60),
    reads: LOOKS + 1,
    renewal: r#"{"type":"configuration_update","reasoning":{"experimental":{"persistent":{"deadline":"24h"}}}}"#,
};

/// Whether OpenAI has said that this model can do it.
pub fn is_known_to(model: &str) -> bool {
    model == MODEL
}

/// Whether the model has worked like this here before. What another request makes of these items is not documented.
pub fn is_timed(items: &[Item]) -> bool {
    #[derive(Deserialize)]
    struct Entry<'a> {
        #[serde(borrow, default, rename = "type")]
        kind: Option<&'a RawValue>,
    }
    const KINDS: [&str; 4] =
        ["\"reasoning_deadline\"", "\"current_time_reminder\"", "\"clock_call\"", "\"clock_call_output\""];
    let blocks = items.iter().filter_map(|item| if let Item::Model(blocks) = item { Some(blocks) } else { None });
    blocks.flatten().any(|block| {
        let kind = serde_json::from_str(block.get()).ok().and_then(|Entry { kind }| kind);
        kind.is_some_and(|kind| KINDS.contains(&kind.get()))
    })
}

/// The time that a `reasoning_deadline` names, in milliseconds since 1970. It is always in
/// UTC, such as `2026-12-08T14:00:00Z`.
pub fn moment(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z').or_else(|| text.strip_suffix("+00:00"))?.split_once('T')?;
    let (time, part) = time.split_once('.').unwrap_or((time, "0"));
    let number = |text: &str| -> Option<i64> {
        let is_number = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
        text.parse().ok().filter(|_| is_number)
    };
    let three = |text: &str, mark, lengths: [usize; 3]| -> Option<[i64; 3]> {
        let parts: Vec<&str> = text.split(mark).collect();
        let is_whole = parts.iter().map(|part| part.len()).eq(lengths);
        is_whole.then(|| Some([number(parts[0])?, number(parts[1])?, number(parts[2])?]))?
    };
    let ([year, month, day], [hour, minute, second]) = (three(date, '-', [4, 2, 2])?, three(time, ':', [2, 2, 2])?);
    let is_leap = year % 4 == 0 && year % 100 != 0 || year % 400 == 0;
    let months = [31, 28 + i64::from(is_leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let before = usize::try_from(month).ok()?.checked_sub(1)?;
    let is_real = (1..=*months.get(before)?).contains(&day) && hour < 24 && minute < 60 && second < 60;
    let earlier = year.checked_sub(1).filter(|_| year >= 1970 && is_real)?;
    let leaps = |year: i64| year / 4 - year / 100 + year / 400;
    let days = (year - 1970) * 365 + leaps(earlier) - leaps(1969) + months[..before].iter().sum::<i64>() + day - 1;
    let thousandths = number(part).and_then(|_| number(&format!("{part:0<3}")[..3]))?;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1_000 + thousandths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_read_to_the_millisecond_or_not_at_all() {
        for (text, expected) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2026-12-08T14:00:00Z", 1_796_738_400_000),
            ("2028-02-29T23:59:59.250Z", 1_835_481_599_250),
            ("2100-03-01T00:00:00.123456Z", 4_107_542_400_123),
            // The other way to write that it is in UTC.
            ("2026-12-08T14:00:00+00:00", 1_796_738_400_000),
        ] {
            assert_eq!(moment(text), Some(expected), "{text}");
        }
        for text in [
            "",
            "24h",
            "2026-12-08",
            "2026-12-08T14:00:00",
            "2026-12-08T14:00:00+01:00",
            "2026-13-08T14:00:00Z",
            "2026-02-29T14:00:00Z",
            "2026-12-08T24:00:00Z",
            "2026-12-08T14:60:00Z",
            "2026-12-08T14:00:00.Z",
            "2026-12-08 14:00:00Z",
            "+026-12-08T14:00:00Z",
            "2026-12-0８T14:00:00Z",
        ] {
            assert_eq!(moment(text), None, "{text}");
        }
    }

    #[test]
    fn only_items_about_time_are_its_traces() {
        let model = |json: &str| Item::Model(vec![RawValue::from_string(json.into()).unwrap()]);
        for kind in ["reasoning_deadline", "current_time_reminder", "clock_call", "clock_call_output"] {
            assert!(
                is_timed(&[Item::User("When?".into()), model(&format!(r#"{{"id":"x","type":"{kind}"}}"#))]),
                "{kind}"
            );
        }
        let quoted = r#"{"type":"message","content":[{"text":"{\"type\":\"clock_call\"}"}]}"#;
        for other in [quoted, r#"{"type":"reasoning","clock_call":1}"#, r#"{"type":7}"#, "[]"] {
            assert!(!is_timed(&[model(other)]), "{other}");
        }
        assert!(!is_timed(&[Item::User(r#"{"type":"clock_call"}"#.into())]));
    }
}
