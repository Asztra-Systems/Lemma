//! Looking at saved conversations and deleting them. Nothing here ever asks a model or anybody else.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

use serde::Deserialize;

use crate::compute;
use crate::connect::{Payer, Services};
use crate::once::note;
use crate::provider::Vendor;
#[cfg(windows)]
use crate::records;
use crate::screen::{self, Place};
use crate::store::{self, Refusal, Saved, Shown, Store};
use crate::turn::{Reason, cites};
use crate::web::{Act, Stage, What};

/// How many conversations a list shows unless somebody wants all of them.
const LISTED: u32 = 20;
const PAGE: u32 = 500;
const PAGE_BYTES: usize = 256 * 1024;

/// Where the command line keeps its own conversations, and where those of the demo are.
pub fn scope(demo: bool) -> &'static str {
    if demo { "demo" } else { "cli" }
}

/// A part of a conversation as people see it.
#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    Asked(String),
    /// Belongs directly after any text before it.
    Text(String),
    Note(String),
}

/// Everything that an event can say. Each kind has some of it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Seen {
    event: String,
    prompt: String,
    delta: String,
    accepted: bool,
    summary: String,
    attempt: u32,
    text: String,
    how: String,
    evidence: Option<String>,
    reason: String,
    code: Option<String>,
    detail: Option<String>,
    unaddressed: u32,
    act: String,
    failed: bool,
    queries: Vec<String>,
    url: Option<String>,
    pattern: Option<String>,
    found: Option<u32>,
}

/// Turns events, oldest first, into what a person can read.
pub fn parts(events: &[Shown], vendor: Option<Vendor>) -> Vec<Part> {
    // Why the question that was asked last has come to a stop. If nobody goes on with it, it ends for the same reason.
    let mut paused = None;
    // What was accepted for this question, and the answer so far. Only together do they say what "supported" means.
    let (mut accepted, mut answer) = (Vec::<(String, String)>::new(), String::new());
    let read = |shown: &Shown| {
        let seen: Seen = serde_json::from_str(&shown.body).unwrap_or_default();
        let end = (seen.reason.clone(), seen.code.clone());
        let was_paused = match &*seen.event {
            "accepted" | "resumed" => paused.take(),
            "paused" if !seen.reason.is_empty() => paused.replace(end.clone()),
            _ => paused.clone(),
        };
        let is_known = seen.event == "finished" && was_paused == Some(end);
        match &*seen.event {
            "accepted" => (accepted, answer) = (Vec::new(), String::new()),
            "attempt" => answer.clear(),
            "text" => answer += &seen.delta,
            "check" if seen.accepted => accepted.extend(seen.evidence.clone().map(|id| (id, seen.summary.clone()))),
            _ => {}
        }
        Some(match &*seen.event {
            "accepted" => Part::Asked(seen.prompt),
            "text" => Part::Text(seen.delta),
            "check" => Part::Note(checked(seen.accepted, &seen.summary)),
            "attempt" => Part::Note(format!("attempt {}", seen.attempt)),
            "amended" => Part::Note(format!("Added: {}", seen.text)),
            "addressed" => Part::Note(addressed(&seen.how)),
            "condensed" => Part::Note(screen::ROLLED.into()),
            "withheld" => Part::Note(screen::WITHHELD.into()),
            "research" => {
                let (what, stage) = (What::named(&seen.act), if seen.failed { Stage::Failed } else { Stage::Done });
                let (queries, url, pattern, found) = (seen.queries, seen.url, seen.pattern, seen.found);
                Part::Note(Act { what, stage, queries, url, pattern, found }.words()?)
            }
            "tool" => Part::Note(compute::line(&shown.body)?),
            "finished" | "paused" => {
                let reason = store::reason(&seen.reason, seen.code.as_deref())?;
                let (code, detail) = (seen.code.as_deref(), seen.detail.as_deref());
                let ended = screen::ended(reason, code, detail, vendor, Place::Menu).filter(|_| !is_known);
                let is_cited = |(id, _): &&(String, String)| reason == Reason::Supported && cites(&answer, id);
                let claims: BTreeMap<_, _> = accepted.iter().filter(is_cited).cloned().collect();
                let claims = claims.into_values().collect::<Vec<_>>().join(" ");
                let ended = ended.map(|ended| match &*claims {
                    "" => ended,
                    claims => format!("{ended} {}", screen::nothing_else(claims)),
                });
                Part::Note(screen::with_open(ended, seen.unaddressed)?)
            }
            _ => return None,
        })
    };
    events.iter().filter_map(read).collect()
}

pub fn checked(accepted: bool, summary: &str) -> String {
    format!("{}: {}", if accepted { "accepted" } else { "rejected" }, screen::flat(summary))
}

/// What the model says about an addition. That is all there is, so nobody should take it for more.
pub fn addressed(how: &str) -> String {
    format!("Your addition, as the model sees it: {how}")
}

/// `lemma history`
pub fn list(services: &Services, demo: bool, all: bool) -> i32 {
    let print = || -> Result<String, Refusal> {
        if !Store::exists(&services.home, scope(demo)) {
            return Ok("There are no saved conversations.\n".into());
        }
        let store = open(&services.home, demo)?;
        let payers = if demo { Vec::new() } else { Payer::all(services) };
        let is_ours = |saved: &Saved| demo || payers.iter().any(|payer| payer.identity() == Some(&saved.party.payer));
        let limit = if all { u32::MAX } else { LISTED };
        let list = store.list(None, None, limit.saturating_add(1))?;
        let now = (store.wall())();
        let mut text = String::new();
        for saved in list.iter().take(limit as usize) {
            let (time, label, title) = if is_ours(saved) {
                (ago(now - saved.updated), &*saved.party.label, &*saved.title)
            } else {
                // Whoever looks at this may not be the one who asked.
                (String::new(), "", "(belongs to an account or key that is not connected)")
            };
            let line = format!("{}  {time:>8}  {label:<14}  {title}", saved.id);
            text += &(screen::escape(line.trim_end()) + "\n");
        }
        if list.is_empty() {
            text += "There are no saved conversations.\n";
        } else if list.len() > limit as usize {
            text += "There are more. `lemma history --all` lists them.\n";
        }
        let left = store.remnants()?;
        if left > 0 {
            text += &format!("Deleted conversations had {} without a known end.\n", screen::count(left, "request"));
        }
        Ok(text)
    };
    finish(print())
}

/// `lemma history ID`
pub fn show(services: &Services, demo: bool, id: &str) -> i32 {
    let print = || -> Result<String, Refusal> {
        let store = open(&services.home, demo)?;
        let saved = ours(services, &store, demo, id)?;
        let mut events: Vec<Shown> = Vec::new();
        loop {
            let before = events.last().map(|last| (last.run.clone(), last.seq));
            let before = before.as_ref().map(|(run, seq)| (run.as_str(), *seq));
            let page = store.page(&saved, before, PAGE, PAGE_BYTES)?;
            if page.is_empty() {
                break;
            }
            events.extend(page);
        }
        events.reverse();
        let mut text = String::new();
        let mut is_open = false;
        for part in parts(&events, Vendor::named(&saved.party.provider)) {
            if is_open && !matches!(part, Part::Text(_)) {
                text.push('\n');
            }
            is_open = matches!(part, Part::Text(_));
            match part {
                Part::Asked(prompt) => {
                    let gap = if text.is_empty() { "" } else { "\n" };
                    text += &format!("{gap}> {}\n\n", screen::escape(&prompt).replace('\n', "\n> "));
                }
                Part::Text(delta) => text += &screen::escape(&delta),
                Part::Note(note) => text += &format!("  {}\n", screen::escape(&note)),
            }
        }
        if is_open {
            text.push('\n');
        }
        Ok(text)
    };
    finish(print())
}

/// `lemma delete ID`. The account or key does not have to be there any more, and it stays where it is.
pub fn delete(services: &Services, demo: bool, id: &str, insist: bool) -> i32 {
    let home = &services.home;
    let delete = || -> Result<String, Refusal> {
        let mut store = match open(home, demo) {
            // A Lemma that knew nothing of kept files can have deleted it, and then these are all that is left.
            Err("unknown_conversation") if insist && forget(home, id)? => return Ok(leftover(id)),
            store => store?,
        };
        // Whether somebody else has left something undone there is nobody's business.
        let saved = match if insist { store.find(id) } else { ours(services, &store, demo, id) } {
            Err("unknown_conversation") if insist && forget(home, id)? => return Ok(leftover(id)),
            saved => saved?,
        };
        let held = store.hold(&saved.id)?;
        // Those who have helped here have conversations of their own, which go with this one.
        let all: Vec<String> = std::iter::once(saved.id.clone()).chain(store.hidden(&saved)?).collect();
        for one in all.iter().filter(|_| !insist) {
            if holds(home, one)? {
                return Err("has_artifacts");
            }
        }
        store.recover(&saved, &held)?;
        store.is_deletable(&saved, insist)?;
        // These go first. Without the conversation nobody could say what they belong to.
        let kept = all.iter().map(|one| forget(home, one)).collect::<Result<Vec<_>, _>>();
        if let (Err(code), false) = (&kept, insist) {
            return Err(code);
        }
        let mut text = format!("Deleted {id}. No account or key was touched.\n");
        let left = store.delete(&saved, insist)?;
        // What it has changed in folders stays there. Only what it was before goes.
        let _ = crate::files::forget(home, &saved.id);
        if left > 0 {
            let verb = if left == 1 { "stays" } else { "stay" };
            text += &format!("{} without a known end {verb} on record.\n", screen::count(left, "request"));
        }
        if let Err(code) = kept {
            let why = screen::failure(code, None, None, Place::Menu);
            text += &format!(
                "What its programs have left could not be removed. {why} After that, `lemma delete {id} --anyway` removes it.\n"
            );
        }
        for copy in store.copies() {
            let copy = screen::escape(&copy.display().to_string());
            text += &format!("It can still be in this copy from before an update: {copy}\n");
        }
        Ok(text)
    };
    match delete() {
        Err("request_unresolved") => {
            note(
                "This conversation has a request whose end nobody knows. It may still count toward your usage. \
                    `lemma delete --anyway` deletes everything but a record of that request, without its content.",
            );
            1
        }
        Err("has_artifacts") => {
            note(&format!(
                "Programs have left files in this conversation, or something was checked. `lemma export {id}` keeps a copy of \
                    all that in a new folder, and `lemma delete {id} --anyway` deletes it with the conversation."
            ));
            1
        }
        Err("payer_changed") => {
            note(
                "This conversation belongs to an account or key that is not connected. `lemma delete --anyway` deletes \
                    it all the same.",
            );
            1
        }
        done => finish(done),
    }
}

fn leftover(id: &str) -> String {
    format!("The conversation {id} was deleted before. Now what its programs had left is gone as well.\n")
}

/// Whether programs have left something in a conversation that nobody could make again.
#[cfg(windows)]
fn holds(home: &Path, id: &str) -> Result<bool, Refusal> {
    records::holds(records::At::own(home), id)
}

#[cfg(not(windows))]
fn holds(_: &Path, _: &str) -> Result<bool, Refusal> {
    Ok(false)
}

/// Removes what programs have left in a conversation, with all records of them. Returns whether there was anything.
#[cfg(windows)]
fn forget(home: &Path, id: &str) -> Result<bool, Refusal> {
    // Records without a conversation have no ID that somebody could name here.
    if id.is_empty() { Ok(false) } else { records::delete(records::At::own(home), id) }
}

#[cfg(not(windows))]
fn forget(_: &Path, _: &str) -> Result<bool, Refusal> {
    Ok(false)
}

fn open(home: &Path, demo: bool) -> Result<Store, Refusal> {
    if !Store::exists(home, scope(demo)) {
        return Err("unknown_conversation");
    }
    let store = Store::open(home, scope(demo), store::wall())?.recovering();
    if let Some(kept) = store.kept() {
        note(&screen::kept(kept));
    }
    Ok(store)
}

/// The conversation, if whoever pays for it is still connected.
fn ours(services: &Services, store: &Store, demo: bool, id: &str) -> Result<Saved, Refusal> {
    let saved = store.find(id)?;
    if demo || Payer::all(services).iter().any(|payer| payer.identity() == Some(&saved.party.payer)) {
        Ok(saved)
    } else {
        Err("payer_changed")
    }
}

fn finish(result: Result<String, Refusal>) -> i32 {
    match result {
        Ok(text) => {
            let mut stdout = io::stdout().lock();
            i32::from(stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()).is_err())
        }
        Err(code) => {
            note(&screen::failure(code, None, None, Place::Menu));
            1
        }
    }
}

/// How long ago something was. Nobody has to know a time zone for that.
pub fn ago(milliseconds: i64) -> String {
    let minutes = milliseconds.max(0) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_supported_answer_says_what_was_checked_also_later() {
        let shown = |body: serde_json::Value| Shown { run: "a".into(), seq: 1, body: body.to_string() };
        let check = |id: &str, says: &str| json!({"event": "check", "accepted": true, "summary": says, "evidence": id});
        let one = "ev-0123456789ab";
        let mut events = vec![
            json!({"event": "accepted", "prompt": "Is it so?"}),
            check(one, "a is\n\nev-0123456789ac  b"),
            check("ev-0123456789ad", "nobody asks about this"),
            json!({"event": "text", "delta": "Yes, see ev-01234"}),
            json!({"event": "text", "delta": "56789ab."}),
            json!({"event": "finished", "reason": "supported"}),
        ];
        let last = |events: &[serde_json::Value]| {
            let events: Vec<_> = events.iter().cloned().map(shown).collect();
            parts(&events, None).pop()
        };
        let supported = "The answer cites an accepted check.";
        let says = format!(
            "{supported} Only this was checked, and not whether the answer follows from it: a is ev-0123456789ac b"
        );
        assert_eq!(last(&events), Some(Part::Note(says)));
        // What was checked for an earlier question is not about this one.
        events.insert(3, json!({"event": "accepted", "prompt": "And that?"}));
        assert_eq!(last(&events), Some(Part::Note(supported.into())));
    }

    #[test]
    fn a_time_needs_no_time_zone() {
        let minute = 60_000;
        let times = [-5, 0, minute - 1, minute, 59 * minute, 60 * minute, 1439 * minute, 1440 * minute].map(ago);
        assert_eq!(times, ["just now", "just now", "just now", "1 min", "59 min", "1 h", "23 h", "1 d"]);
    }
}
