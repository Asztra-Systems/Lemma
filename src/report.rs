//! What one run has come to in numbers, for whoever asks the same question more than once or has to find out why a
//! provider has failed. Nobody gets this without asking for it. It stays on this computer and repeats nothing that
//! anybody has written.

use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::connect::Auth;
use crate::engine::{Asked, Cause, Event, Fate, Limits, Mode, Naming, Outcome, Settled, Told, Usage};
use crate::http::Course;
use crate::provider::{self, REMOVED, Removals, Thoughts};
use crate::screen::{count, grouped};
use crate::store::{self, Count, wall};
use crate::turn::Reason;
use crate::web::{Counts, Web};
use crate::{price, screen};

/// What a run was to be. Whatever is missing was left to the model, or there is no model.
pub struct Plan {
    pub auth: Option<Auth>,
    pub model: Option<String>,
    pub effort: Option<&'static str>,
    pub mode: Mode,
    pub limits: Limits,
    pub web: Web,
}

/// Makes a file that has not been there. Nothing that somebody has is ever written over.
fn create(path: &Path) -> io::Result<File> {
    let file = File::create_new(path)?;
    // A device such as NUL takes everything and keeps nothing.
    if file.metadata()?.is_file() { Ok(file) } else { Err(ErrorKind::InvalidInput.into()) }
}

/// The file of a conversation. Each question adds a line, and so does each time that one goes on.
pub struct Log(File);

/// Where a run belongs that somebody can come back to.
#[derive(Clone, Copy, Default)]
pub struct Place<'a> {
    pub conversation: Option<&'a str>,
    /// How many requests there were before, if this goes on with a question that had begun.
    pub earlier: Option<u32>,
}

impl Log {
    /// Makes the file, which must be a new one.
    pub fn new(path: &Path) -> io::Result<Self> {
        create(path).map(Self)
    }

    pub fn add(&mut self, report: &Report, outcome: &Outcome, place: Place<'_>) -> io::Result<()> {
        let mut line = serde_json::to_vec(&report.json(outcome, report.clock.elapsed(), None, place))?;
        line.push(b'\n');
        self.0.write_all(&line)
    }
}

pub struct Report {
    plan: Plan,
    /// Where all of it goes, if anywhere.
    file: Option<File>,
    /// Whether a person wants to read the most important part.
    is_shown: bool,
    began: i64,
    clock: Instant,
    first_text: Option<Duration>,
    /// The answer that is given in the end has words.
    has_text: bool,
    accepted: u32,
    rejected: u32,
    condensed: u32,
    settled: Vec<(Settled, Asked)>,
    /// The requests of whoever has helped. They count, but what they have brought is not about the answer.
    helped: Vec<Settled>,
}

impl Report {
    /// Makes the file, which must be a new one. So a run that could not say what it has used never begins.
    pub fn new(plan: Plan, path: Option<&Path>, is_shown: bool) -> io::Result<Self> {
        let file = path.map(create).transpose()?;
        Ok(Self { file, is_shown, ..Self::of(plan) })
    }

    /// For a [`Log`], which has the file.
    pub fn of(plan: Plan) -> Self {
        let (file, is_shown, accepted, rejected, condensed) = (None, false, 0, 0, 0);
        let (began, clock, first_text, has_text) = (wall()(), Instant::now(), None, false);
        let (settled, helped) = (Vec::new(), Vec::new());
        Self {
            plan,
            file,
            is_shown,
            began,
            clock,
            first_text,
            has_text,
            accepted,
            rejected,
            condensed,
            settled,
            helped,
        }
    }

    pub fn take(&mut self, event: &Event<'_>) {
        match event {
            Event::Text(_) => {
                self.has_text = true;
                self.first_text.get_or_insert_with(|| self.clock.elapsed());
            }
            // What was said before this was not the answer.
            Event::Attempt(_) => self.has_text = false,
            Event::Check { result, .. } if result.accepted => self.accepted += 1,
            Event::Check { .. } => self.rejected += 1,
            Event::Rolled(_) => self.condensed += 1,
            Event::Settled(settled, asked) => self.settled.push(((*settled).clone(), *asked)),
            Event::Amended(_) | Event::Left(_) | Event::Addressed { .. } | Event::Hosted(_) => {}
            Event::Withheld | Event::Drafted(_) | Event::Web(_) => {}
        }
    }

    /// Takes down what others have used who have helped with this.
    pub fn help(&mut self, settled: Vec<Settled>) {
        self.helped.extend(settled);
    }

    /// Every request that somebody pays for.
    fn all(&self) -> impl Iterator<Item = &Settled> {
        self.settled.iter().map(|(settled, _)| settled).chain(&self.helped)
    }

    /// Hands over everything once the run has ended. `is_delivered` says whether standard output has taken the answer.
    pub fn close(mut self, outcome: &Outcome, is_delivered: bool) -> io::Result<()> {
        let total = self.clock.elapsed();
        if self.is_shown {
            crate::once::note(&self.words(outcome, total, is_delivered));
        }
        let Some(mut file) = self.file.take() else { return Ok(()) };
        let mut text = serde_json::to_vec_pretty(&self.json(outcome, total, Some(is_delivered), Place::default()))?;
        text.push(b'\n');
        file.write_all(&text)
    }

    /// Every name that the provider has used for what has answered.
    fn served(&self, name: fn(&Settled) -> &Option<String>) -> Vec<&str> {
        let mut names = Vec::new();
        for name in self.settled.iter().filter_map(|(settled, _)| name(settled).as_deref()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// A plan has no price for a request, not even none.
    fn has_prices(&self) -> bool {
        matches!(self.plan.auth, Some(Auth::ApiKey(_)))
    }

    /// What the run has cost. Without any prices it is still clear what nothing costs.
    fn cost(&self, outcome: &Outcome) -> Option<i64> {
        let each = || self.all().map(|settled| settled.cost).sum();
        outcome.cost.or_else(|| self.has_prices().then(each).flatten())
    }

    /// `is_delivered` is missing if there is a person who sees for themselves.
    fn json(&self, outcome: &Outcome, total: Duration, is_delivered: Option<bool>, place: Place<'_>) -> Value {
        let Plan { auth, model, mode, limits, .. } = &self.plan;
        let mut calls = Asked::default();
        self.settled.iter().for_each(|(_, asked)| calls.add(asked));
        let used = self.used();
        let is_whole = self.settled.last().is_some_and(|(settled, _)| settled.fate.is_none())
            && !outcome.answer.is_empty()
            && outcome.reason != Reason::Refused;
        let answer = match self.has_text {
            false => "none",
            true if is_whole => "whole",
            true => "part",
        };
        let idle = outcome.idle;
        let mut report = json!({
            "version": 1,
            "lemma": env!("CARGO_PKG_VERSION"),
            "began": self.began,
            "conversation": place.conversation,
            "goes_on": place.earlier.is_some(),
            // Whether somebody can still go on with it.
            "waits": place.conversation.map(|_| outcome.is_open),
            "auth": auth.map(Auth::word),
            "provider": auth.map(|auth| auth.vendor().facts().word),
            "asked": {"model": model, "effort": self.effort()},
            "served": {
                "models": self.served(|settled| &settled.model),
                "efforts": self.served(|settled| &settled.effort),
            },
            "persist": *mode == Mode::Persist,
            "limits": {
                "requests": Count::from(limits.requests),
                "seconds": limits.time.map(|time| time.as_secs()),
                "dollars": limits.cost.map(price::bare),
            },
            "reason": store::word(outcome.reason),
            "code": outcome.code,
            "detail": outcome.detail,
            "answer": answer,
            "is_delivered": is_delivered,
            "is_supported": outcome.reason == Reason::Supported,
            "ms": {"first_text": self.first_text.map(milliseconds), "total": milliseconds(total)},
            "requests": outcome.requests,
            "earlier_requests": place.earlier.unwrap_or(0),
            "attempts": outcome.attempts,
            // Which attempt somebody can use although there is no answer.
            "provisional": outcome.draft.map(store::provisional),
            "calls": calls,
            "idle": {
                "notes": idle.notes,
                "in_a_row": idle.in_a_row,
                "most_in_a_row": idle.most_in_a_row,
                "withheld": idle.withheld,
            },
            "checks": {"accepted": self.accepted, "rejected": self.rejected},
            "condensed": self.condensed,
            "tokens": used.each(|sum| json!(sum.total())),
            "unknown": used.each(|sum| json!(sum.unknown)),
            "longest_input": self.longest(),
            // Nobody here has seen what is from before, so without a sum over all of it there is none.
            "dollars": self.cost(outcome).filter(|_| outcome.cost.is_some() || place.earlier.is_none()).map(price::bare),
            "reasoning_replay": self.left_out().map(|left_out| left_out.json()),
            "each": self.settled.iter().map(|one| self.one(one)).collect::<Vec<_>>(),
        });
        if *mode == Mode::Native {
            report["native"] = true.into();
        }
        if outcome.helped > 0 {
            // They are among the requests above, and in every sum. `each` is only about whoever answers.
            report["helpers"] = json!({"requests": outcome.helped});
        }
        let looked = self.looked();
        if self.plan.web.is_on() || looked.is_any() {
            // Only numbers. What was searched for is nobody's business here.
            report["web"] = json!({"asked": self.plan.web.word(), "looked": looked});
        }
        report
    }

    fn looked(&self) -> Counts {
        let mut looked = Counts::default();
        self.all().for_each(|settled| looked.add(&settled.looked));
        looked
    }

    /// The effort that somebody has chosen for this. The provider itself manages that of a native question.
    fn effort(&self) -> Option<&'static str> {
        self.plan.effort.filter(|_| self.plan.mode != Mode::Native)
    }

    /// The same for a person, without what each request has used.
    fn words(&self, outcome: &Outcome, total: Duration, is_delivered: bool) -> String {
        let code = outcome.code.as_deref();
        let is_checked = outcome.claims.is_some();
        let worth = match outcome.reason {
            Reason::Supported => {
                "The answer cites evidence that a check has accepted. Nothing here has checked the rest."
            }
            Reason::Unverified if code != Some("candidate") => "A check has rejected this.",
            _ if !self.has_text => "There is no answer.",
            Reason::Unverified | Reason::Partial if is_checked => {
                "It cites evidence that a check has accepted. Nothing here has checked the rest."
            }
            Reason::Answered | Reason::Unverified => "Nothing here has checked it.",
            Reason::Partial => "The model says that a part is settled. Nothing here has checked it.",
            _ => "What there is of an answer may be incomplete, and nothing here has checked it.",
        };
        let code = code.map(|code| format!(" ({code})")).unwrap_or_default();
        let mut lines = vec![format!("Outcome: {}{code}. {worth}", store::word(outcome.reason))];
        if !is_delivered {
            lines.push("Standard output has not taken all of it.".into());
        }
        if let Some(model) = &self.plan.model {
            let others = |name, asked: Option<&str>| {
                let mut names = self.served(name);
                names.retain(|name| Some(*name) != asked);
                names.join(" and ")
            };
            let mut line = format!("Model: {model}");
            let models = others(|settled| &settled.model, Some(model));
            if !models.is_empty() {
                line += &format!(", which has answered as {models}");
            }
            line += &format!(". Effort: {}", self.effort().unwrap_or("left to the model"));
            let efforts = others(|settled| &settled.effort, self.effort());
            if !efforts.is_empty() {
                line += &format!(", and the provider says {efforts}");
            }
            lines.push(line + ".");
        }
        let mut work = format!("Work: {}.", screen::work(outcome));
        if outcome.idle.notes > 0 {
            work += &format!(" {} brought no more than notes.", count(outcome.idle.notes.into(), "response"));
        }
        lines.push(work);
        lines.extend(self.looked().words().map(|looked| format!("Web: {looked}.")));
        let used = self.used();
        let open = self.all().filter(|settled| settled.cost.is_none()).count() as i64;
        match self.cost(outcome) {
            _ if !self.has_prices() => {}
            None => lines.push("Cost: unknown.".into()),
            Some(_) if open > 0 => {
                let open = count(open, "response");
                lines.push(format!(
                    "Cost: that amount has what Lemma set aside in it. Nobody has said how much {open} used."
                ));
            }
            Some(_) if used.cached.unknown + used.written.unknown > 0 => {
                let why = "The provider has not said everything that the price depends on.";
                lines.push(format!("Cost: that amount is not exact. {why}"));
            }
            Some(_) => {}
        }
        let mut input = used.input.whole("Input", &used.cached, "came from a cache");
        if let Some(longest) = self.longest() {
            input += &format!(" The longest request had {}.", grouped(longest as i64));
        }
        lines.push(input);
        lines.push(used.output.whole("Output", &used.reasoning, "were for thinking"));
        if let Some(left_out) = self.left_out().and_then(|left_out| left_out.words()) {
            lines.push(left_out);
        }
        let first = match self.first_text {
            Some(first) => format!("the first words after {}", provider::seconds(first)),
            None => "no words".into(),
        };
        lines.push(format!("Time: {}, {first}.", provider::seconds(total)));
        lines.join("\n")
    }

    /// The most that one request has read. This, and not the sum of all of them, is what has to fit into a model.
    fn longest(&self) -> Option<u64> {
        self.all().filter_map(|settled| settled.usage).map(|usage| usage.input).max()
    }

    /// Missing if no request says anything about thoughts.
    fn left_out(&self) -> Option<LeftOut> {
        let mut each = self.settled.iter().filter_map(|(settled, _)| settled.thoughts.as_deref()).peekable();
        each.peek()?;
        let mut left_out = LeftOut::default();
        each.for_each(|thoughts| left_out.add(thoughts));
        Some(left_out)
    }

    fn used(&self) -> Used {
        let mut used = Used::default();
        self.all().for_each(|settled| used.add(settled));
        used
    }

    fn one(&self, (settled, asked): &(Settled, Asked)) -> Value {
        let mut used = Used::default();
        used.add(settled);
        let course = settled.course;
        let has_left = settled.fate != Some(Fate::Unsent);
        let begun = course.and_then(|course| course.begun).filter(|_| has_left);
        let sent = begun.map(|begun| begun.saturating_duration_since(self.clock));
        let at = |time: fn(&Course) -> Option<Duration>| course.as_ref().and_then(time).map(milliseconds);
        // Nobody sees the calls of a response that broke off.
        let is_known = settled.fate.is_none() || is_nothing(settled);
        json!({
            "number": settled.number,
            "attempt": settled.attempt,
            // Somebody who has failed has not answered, even if that was the end.
            "fate": if settled.fate == Some(Fate::Ended) { "ended" } else { store::fate(settled.fate) },
            "code": settled.code,
            "error": settled.told.as_deref().map(told),
            "trace": settled.trace,
            "http_status": course.and_then(|course| course.status),
            "request_id": course.and_then(|course| course.id),
            "tools": settled.tools,
            "web": settled.web.is_on().then(|| json!({"allowed": settled.web.word(), "looked": settled.looked})),
            "model": settled.model,
            "effort": settled.effort,
            "calls": is_known.then_some(asked),
            "usage": counted(settled),
            "tokens": used.each(|sum| json!(sum.known)),
            "dollars": settled.cost.filter(|_| self.has_prices()).map(price::bare),
            "bytes": course.map(|course| course.sent),
            "new_window": settled.has_rolled,
            "reasoning_replay": settled.thoughts.as_deref().map(replay),
            "events": course.map(|course| course.events),
            "has_ended": course.map(|course| course.end.is_some()),
            "ended_by": course.and_then(|course| course.end),
            // Counted from the moment at which the request was handed over, and that one from the beginning of the run.
            "ms": {
                "sent": sent.map(milliseconds),
                "head": at(|course| course.head),
                "first_data": at(|course| course.first_data),
                "first_event": at(|course| course.first_event),
                "text": at(|course| course.text),
                "event": at(|course| course.event),
                "data": at(|course| course.data),
                "terminal": at(|course| course.event.filter(|_| course.end.is_some())),
                "silence": at(|course| Some(course.silence)),
                "total": at(|course| Some(course.total)),
            },
        })
    }
}

fn replay(thoughts: &Thoughts) -> Value {
    let (state, removed) = match thoughts.removals {
        Removals::Unavailable => ("unavailable", None),
        Removals::Malformed => ("malformed", None),
        Removals::Known(removed) => ("available", Some(removed)),
    };
    json!({
        "items_sent": thoughts.sent,
        "encrypted_items_sent": thoughts.sealed,
        "encrypted_bytes_sent": thoughts.sealed_bytes,
        "items_returned": thoughts.returned,
        "removal_report": state,
        "items_removed": removed.map(sum),
        "removal_reasons": removed.map(by_reason),
        "context": thoughts.context,
    })
}

type Removed = [u32; REMOVED.len()];

fn sum(removed: Removed) -> u32 {
    removed.iter().sum()
}

fn by_reason(removed: Removed) -> Value {
    REMOVED.iter().zip(removed).map(|(reason, count)| ((*reason).to_owned(), Value::from(count))).collect()
}

/// What providers have left out of all requests, as far as they say so.
#[derive(Default)]
struct LeftOut {
    available: u32,
    unavailable: u32,
    malformed: u32,
    removed: Removed,
    /// How many requests have lost anything, and how many because something before it had changed.
    requests: u32,
    changed: u32,
}

impl LeftOut {
    fn add(&mut self, thoughts: &Thoughts) {
        match thoughts.removals {
            Removals::Unavailable => self.unavailable += 1,
            Removals::Malformed => self.malformed += 1,
            Removals::Known(removed) => {
                self.available += 1;
                self.requests += u32::from(sum(removed) > 0);
                self.changed += u32::from(removed[0] > 0);
                self.removed.iter_mut().zip(removed).for_each(|(all, removed)| *all += removed);
            }
        }
    }

    fn json(&self) -> Value {
        let removed = (self.available > 0).then_some(self.removed);
        json!({
            "reports": {"available": self.available, "unavailable": self.unavailable, "malformed": self.malformed},
            "requests_with_removals": self.requests,
            "requests_with_prefix_mismatch": self.changed,
            "items_removed": removed.map(sum),
            "removal_reasons": removed.map(by_reason),
        })
    }

    /// Nothing to say is no news, and it is no good news either.
    fn words(&self) -> Option<String> {
        let all = Some(sum(self.removed)).filter(|all| *all > 0)?;
        let mut words = format!("The provider has left out {} of the model.", count(all.into(), "earlier thought"));
        if self.removed[0] > 0 {
            words += &format!(" It names a changed history as the reason for {} of them.", self.removed[0]);
        }
        Some(words)
    }
}

fn told(told: &Told) -> Value {
    let code = match told.code {
        Naming::Known => "known",
        Naming::Unfamiliar => "unfamiliar",
        Naming::Withheld => "withheld",
        Naming::Null => "null",
        Naming::Missing => "missing",
        Naming::Malformed => "malformed",
    };
    let cause = told.cause.map(|cause| match cause {
        Cause::Policy => "policy_suspected",
        Cause::Input => "input",
        Cause::Unknown => "unknown",
    });
    json!({"code": code, "type": told.kind, "parameter": told.parameter, "cause": cause})
}

/// How much of what a response has used is known. Nothing if there was none.
fn counted(settled: &Settled) -> Option<&'static str> {
    Some(match settled.usage {
        _ if is_nothing(settled) => return None,
        _ if settled.course.is_some_and(|course| course.has_odd_usage) => "malformed",
        Some(Usage { cached: Some(_), written: Some(_), reasoning: Some(_), .. }) => "complete",
        Some(_) => "partial",
        None => "missing",
    })
}

/// What was turned away or never left has used nothing, and everybody knows that.
fn is_nothing(settled: &Settled) -> bool {
    matches!(settled.fate, Some(Fate::Unsent | Fate::Rejected))
}

/// What nobody has said is unknown here. It never counts as zero.
#[derive(Default)]
struct Sum {
    known: Option<u64>,
    /// How many requests are missing in it.
    unknown: u32,
}

impl Sum {
    fn add(&mut self, value: Option<u64>) {
        match value {
            Some(value) => self.known = Some(self.known.unwrap_or(0) + value),
            None => self.unknown += 1,
        }
    }

    /// Without a single request there is nothing to know.
    fn total(&self) -> Option<u64> {
        self.known.or((self.unknown == 0).then_some(0))
    }

    fn whole(&self, what: &str, part: &Self, of: &str) -> String {
        let least = |sum: &Self| if sum.unknown > 0 { "at least " } else { "" };
        let Some(total) = self.total() else { return format!("{what}: unknown.") };
        let part = match part.total() {
            Some(number) => format!("{}{} {of}", least(part), grouped(number as i64)),
            None => format!("nobody knows how many {of}"),
        };
        format!("{what}: {}{}, of which {part}.", least(self), count(total as i64, "token"))
    }
}

#[derive(Default)]
struct Used {
    input: Sum,
    cached: Sum,
    written: Sum,
    /// What did not come from a cache.
    new: Sum,
    output: Sum,
    reasoning: Sum,
}

impl Used {
    fn add(&mut self, settled: &Settled) {
        let nothing = Usage { cached: Some(0), written: Some(0), reasoning: Some(0), ..Usage::default() };
        let usage = settled.usage.as_ref().or(is_nothing(settled).then_some(&nothing));
        let of = |count: fn(&Usage) -> Option<u64>| usage.and_then(count);
        self.input.add(of(|usage| Some(usage.input)));
        self.cached.add(of(|usage| usage.cached));
        self.written.add(of(|usage| usage.written));
        self.new.add(of(|usage| usage.cached.map(|cached| usage.input.saturating_sub(cached))));
        self.output.add(of(|usage| Some(usage.output)));
        self.reasoning.add(of(|usage| usage.reasoning));
    }

    fn each(&self, value: fn(&Sum) -> Value) -> Value {
        json!({
            "input": value(&self.input),
            "cached": value(&self.cached),
            "cache_written": value(&self.written),
            "new": value(&self.new),
            "output": value(&self.output),
            "reasoning": value(&self.reasoning),
        })
    }
}

fn milliseconds(time: Duration) -> u64 {
    time.as_millis() as u64
}
