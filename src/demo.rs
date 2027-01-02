//! A scripted provider and a small exact checker, for trying Lemma without an account.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::cancel::Cancel;
use crate::engine::{Call, Checked, Checker, Failure, Item, Provider, REPORT, Request, Sample, Show, Tool};
use crate::turn::{Bound, Reason};
#[cfg(test)]
use crate::web::Web;

pub const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";

/// An answer with everything in it that answers about mathematics have: for looking at how that is shown.
const WRITTEN: &str = include_str!("demo.md");

/// Plays fixed replies. The position in the script is the number of replies since the user's last message,
/// so it cannot depend on Persist.
pub struct Script;

impl Provider for Script {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        text: &mut dyn FnMut(Show<'_>),
    ) -> Result<Sample, Failure> {
        let start = request.items.iter().rposition(|item| matches!(item, Item::User(_))).unwrap_or(0);
        let turn = &request.items[start..];
        let received = turn.iter().filter(|item| matches!(item, Item::Model(_))).count();
        let prompt = match turn.first() {
            Some(Item::User(prompt)) => prompt.as_str(),
            _ => "",
        };
        // A script that claims success still has to say so with the tool, and only if it was given one.
        let settled = |sample: Sample| {
            let offered =
                request.items.iter().any(|item| matches!(item, Item::Offer(tool) if tool.name == REPORT.name));
            let arguments = json!({"status": "complete"}).to_string();
            let report = Call { id: format!("report_{}", request.items.len()), name: REPORT.name.into(), arguments };
            Ok(Sample { calls: offered.then_some(report).into_iter().collect(), ..sample })
        };
        match (prompt.trim().trim_end_matches(['.', '!', '?']).to_lowercase().as_str(), received) {
            ("hello" | "hi", _) => settled(say("Hello!", text)),
            ("wait", _) => {
                text(Show::Text("Waiting until you stop me."));
                Err(halted(cancel.wait_until(request.deadline)))
            }
            ("count", _) => {
                for number in 1..=100_000 {
                    if cancel.tripped() {
                        return Err(halted(true));
                    }
                    text(Show::Text(&format!("{number}\n")));
                }
                settled(say("That is all of them.", text))
            }
            ("write", _) => settled(say(WRITTEN, text)),
            (question, _) if !question.contains("square is zero") => settled(say(
                &format!("This demo is scripted and cannot answer “{prompt}”. Try “hello”, or: {QUESTION}"),
                text,
            )),
            (_, 0) => Ok(try_candidate("call_1", 1, 0)),
            (_, 1) => Ok(say("I tried 1, but its square is 1. That attempt failed, so I have no witness yet.", text)),
            (_, 2) => Ok(try_candidate("call_2", 0, 1)),
            _ => match evidence(turn) {
                Some(id) => settled(say(
                    &format!("x works. It is nonzero, and its square is 0 in ℚ[x]/(x²). Evidence: {id}"),
                    text,
                )),
                None => Ok(say("I have no accepted witness.", text)),
            },
        }
    }
}

/// Streams a complete reply word by word.
fn say(reply: &str, text: &mut dyn FnMut(Show<'_>)) -> Sample {
    reply.split_inclusive(' ').for_each(|word| text(Show::Text(word)));
    Sample { text: reply.into(), ..Sample::default() }
}

fn try_candidate(id: &str, a: i64, b: i64) -> Sample {
    let call = Call { id: id.into(), name: SquareZero::NAME.into(), arguments: json!({"a": a, "b": b}).to_string() };
    Sample { calls: vec![call], ..Sample::default() }
}

fn halted(stopped: bool) -> Failure {
    let reason = if stopped { Reason::Stopped } else { Reason::Limit(Bound::Time) };
    Failure::new(reason, if stopped { "stopped" } else { "time" })
}

/// The evidence ID in the latest check result, if that check accepted something.
fn evidence(turn: &[Item]) -> Option<String> {
    let output = turn.iter().rev().find_map(|item| match item {
        Item::Result { output, .. } => Some(output),
        _ => None,
    })?;
    let result: Value = serde_json::from_str(output).ok()?;
    Some(result.get("evidence")?.as_str()?.to_owned())
}

/// Checks whether `a + bx` is a nonzero element of ℚ[x]/(x²) whose square is zero.
pub struct SquareZero;

impl SquareZero {
    const NAME: &str = "check_square_zero";
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    a: i64,
    b: i64,
}

impl Checker for SquareZero {
    fn tool(&self) -> Tool {
        Tool {
            name: Self::NAME,
            about: "Check whether a + bx is a nonzero element of Q[x]/(x^2) whose square is zero.",
            schema: r#"{"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"}},"required":["a","b"],"additionalProperties":false}"#,
        }
    }

    fn check(&self, arguments: &str) -> Checked {
        let Ok(Candidate { a, b }) = serde_json::from_str(arguments) else {
            let unread = rejected("the candidate could not be read".into(), Value::Null);
            return Checked { failed: true, ..unread };
        };
        // (a + bx)² = a² + 2abx, because x² = 0.
        let square = a.checked_mul(a).zip(a.checked_mul(b).and_then(|ab| ab.checked_mul(2)));
        match square {
            None => rejected("these coefficients are too large to square exactly".into(), Value::Null),
            Some(_) if (a, b) == (0, 0) => rejected("0 is not a nonzero element".into(), json!([0, 0])),
            Some((0, 0)) => {
                let evidence = format!("qx2-square-zero({a},{b})");
                Checked {
                    accepted: true,
                    summary: format!("{} is nonzero and its square is 0", element(a, b)),
                    output: json!({"accepted": true, "square": [0, 0], "evidence": evidence}).to_string(),
                    evidence: Some(evidence),
                    failed: false,
                    is_known: false,
                }
            }
            Some((c, d)) => {
                rejected(format!("the square of {} is {}, not 0", element(a, b), element(c, d)), json!([c, d]))
            }
        }
    }
}

fn rejected(summary: String, square: Value) -> Checked {
    let output = json!({"accepted": false, "square": square, "reason": summary}).to_string();
    Checked { accepted: false, evidence: None, summary, output, failed: false, is_known: false }
}

fn element(a: i64, b: i64) -> String {
    let x = match b {
        1 => "x".to_owned(),
        -1 => "-x".to_owned(),
        b => format!("{b}x"),
    };
    match (a, b) {
        (a, 0) => a.to_string(),
        (0, _) => x,
        (a, b) if b < 0 => format!("{a} - {}", x.trim_start_matches('-')),
        (a, _) => format!("{a} + {x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{self, Control, Conversation, Event, Job, Limits, Outcome};
    use crate::turn::Reason;
    use std::sync::Arc;

    fn ask(prompt: &str, persist: bool) -> (Outcome, String, Vec<bool>) {
        let control = Control::new(persist, Limits::standard(persist));
        let (mut text, mut checks) = (String::new(), Vec::new());
        let job = Job { provider: &mut Script, checker: Some(&SquareZero), control: &control, journal: None };
        let outcome = engine::run(&mut Conversation::default(), prompt.into(), job, &mut |event| match event {
            Event::Text(more) => text.push_str(more),
            Event::Check { result, .. } => checks.push(result.accepted),
            Event::Attempt(_) | Event::Amended(_) => text.push('|'),
            Event::Left(_) | Event::Addressed { .. } | Event::Rolled(_) => {}
            Event::Hosted(_) | Event::Withheld | Event::Web(_) | Event::Drafted(_) | Event::Settled(..) => {}
        });
        (outcome, text, checks)
    }

    #[test]
    fn the_checker_squares_exactly() {
        for (arguments, accepted) in [
            (r#"{"a":1,"b":0}"#, false),
            (r#"{"a":0,"b":1}"#, true),
            (r#"{"a":0,"b":-3}"#, true),
            (r#"{"a":0,"b":0}"#, false),
            (r#"{"a":2,"b":3}"#, false),
            (r#"{"a":9223372036854775807,"b":1}"#, false),
            (r#"{"a":1,"b":9223372036854775807}"#, false),
            (r#"{"a":0}"#, false),
            (r#"{"a":0.5,"b":1}"#, false),
            (r#"{"a":0,"b":1,"c":0}"#, false),
            (r#"{"a":0,"b":"#, false),
            ("", false),
        ] {
            let checked = SquareZero.check(arguments);
            assert_eq!(checked.accepted, accepted, "{arguments}: {}", checked.summary);
            assert_eq!(checked.evidence.is_some(), accepted, "{arguments}");
        }
        assert!(SquareZero.check(r#"{"a":2,"b":3}"#).output.contains("[4,12]"));
    }

    #[test]
    fn evidence_is_stable_and_names_one_candidate() {
        let id = |b: i64| SquareZero.check(&format!(r#"{{"a":0,"b":{b}}}"#)).evidence.unwrap();
        assert_eq!(id(1), id(1));
        assert_ne!(id(1), id(2));
        assert!(!id(11).contains(&id(1)) && !id(-1).contains(&id(1)));
    }

    #[test]
    fn the_same_question_stops_or_goes_on_depending_only_on_persist() {
        let (off, text, checks) = ask(QUESTION, false);
        assert_eq!((off.reason, off.requests, off.checks, off.attempts), (Reason::Unverified, 2, 1, 1));
        assert_eq!(checks, [false]);
        let failed = text;

        let (on, text, checks) = ask(QUESTION, true);
        assert_eq!((on.reason, on.requests, on.checks, on.attempts), (Reason::Supported, 4, 2, 2));
        assert_eq!(checks, [false, true]);
        let (first, answer) = text.split_once('|').unwrap();
        assert_eq!(first, failed);
        assert!(answer.contains(&on.evidence.unwrap()), "{answer}");
    }

    #[test]
    fn a_greeting_takes_one_request_with_or_without_persist() {
        for persist in [false, true] {
            let (outcome, text, _) = ask("hello", persist);
            assert_eq!((outcome.reason, outcome.requests, outcome.checks), (Reason::Answered, 1, 0));
            assert_eq!(text, "Hello!");
        }
    }

    #[test]
    fn the_scripted_model_calls_no_tool_it_was_not_offered() {
        let hello = |offered: bool| {
            let mut items = vec![Item::User("hello".into())];
            if offered {
                items.insert(0, Item::Offer(REPORT));
            }
            let request = Request {
                items: &items,
                deadline: None,
                output: None,
                only_words: false,
                is_native: false,
                web: Web::Off,
            };
            Script.sample(&request, &Cancel::default(), &mut |_| {}).unwrap()
        };
        assert!(hello(false).calls.is_empty());
        let calls = hello(true).calls;
        assert_eq!((calls.len(), calls[0].name.as_str()), (1, REPORT.name));
    }

    #[test]
    fn an_unknown_question_gets_no_invented_answer() {
        let (outcome, text, _) = ask("Is the Riemann hypothesis true?", false);
        assert_eq!(outcome.requests, 1);
        assert!(text.contains("scripted") && text.contains(QUESTION), "{text}");
    }

    #[test]
    fn the_final_answer_needs_the_evidence_from_its_own_request() {
        let items = [
            Item::User(QUESTION.into()),
            Item::Model(Vec::new()),
            Item::Model(Vec::new()),
            Item::Model(Vec::new()),
            Item::Result { call: "call_2".into(), output: "{}".into(), failed: false, picture: None },
        ];
        let request =
            Request { items: &items, deadline: None, output: None, only_words: false, is_native: false, web: Web::Off };
        let sample = Script.sample(&request, &Cancel::default(), &mut |_| {}).unwrap();
        assert!(sample.text.contains("no accepted witness"), "{}", sample.text);
    }

    #[test]
    fn long_replies_end_on_stop() {
        for prompt in ["wait", "count"] {
            let control = Arc::new(Control::new(false, Limits::standard(false)));
            let stopper = control.clone();
            let job = Job { provider: &mut Script, checker: None, control: &control, journal: None };
            let outcome = engine::run(&mut Conversation::default(), prompt.into(), job, &mut |_| stopper.stop());
            assert_eq!(outcome.reason, Reason::Stopped, "{prompt}");
        }
    }
}
