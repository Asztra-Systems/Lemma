//! What a host can ask for besides questions: what there is here, who pays, who has helped, and that a conversation goes.
//! Whatever takes long is a chore. There is one at a time, it ends with the session, and nothing is lost if it is done again.

use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::bench::{Place, Progress};
use super::durable::{Desk, PAGE_BYTES, clipped};
use super::{Body, FRAME_BYTES, line};
use crate::cancel::{Cancel, lock};
use crate::compute::{Halt, MEMORIES, SECONDS, Step, Trouble};
use crate::connect::Accounts;
use crate::helper;
use crate::store::helpers::{Helper, Objection, Role};
use crate::store::{Refusal, Status};

use std::sync::Arc;

/// What a command needs, each part once.
pub(super) struct Given(Map<String, Value>);

const WRONG: Refusal = "invalid_request";

impl Given {
    pub fn read(text: &str) -> Result<Self, Refusal> {
        let mut all: Map<String, Value> = serde_json::from_str(text).map_err(|_| WRONG)?;
        ["v", "op", "id"].iter().for_each(|name| drop(all.remove(*name)));
        all.retain(|_, value| !value.is_null());
        Ok(Self(all))
    }

    pub fn maybe(&mut self, name: &str) -> Result<Option<String>, Refusal> {
        match self.0.remove(name) {
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(WRONG),
            None => Ok(None),
        }
    }

    pub fn text(&mut self, name: &str) -> Result<String, Refusal> {
        self.maybe(name)?.ok_or(WRONG)
    }

    pub fn flag(&mut self, name: &str) -> Result<bool, Refusal> {
        self.0.remove(name).map_or(Ok(false), |value| value.as_bool().ok_or(WRONG))
    }

    pub fn count(&mut self, name: &str) -> Result<Option<u64>, Refusal> {
        self.0.remove(name).map(|value| value.as_u64().ok_or(WRONG)).transpose()
    }

    pub fn names(&mut self, name: &str) -> Result<Vec<String>, Refusal> {
        self.0.remove(name).map_or(Ok(Vec::new()), |value| serde_json::from_value(value).map_err(|_| WRONG))
    }

    /// Whatever is left is a mistake.
    pub fn end(&self) -> Result<(), Refusal> {
        if self.0.is_empty() { Ok(()) } else { Err(WRONG) }
    }
}

/// What the host has to offer for this command. Nothing if it is no errand.
pub(super) fn needs(op: &str) -> Option<&'static str> {
    Some(match op {
        "services" => "services",
        "accounts" | "remove_key" | "sign_in" | "sign_out" | "disable_chatgpt" => "accounts",
        "helpers" | "report" => "delegation",
        "delete" => "deletion",
        "evidence" | "inspect" | "read_kept" | "import" | "import_data" | "drop_import" | "keep" | "remove_kept"
        | "verify" | "check" | "export" => "evidence",
        "tools" | "add_tool" | "remove_tool" | "check_installation" => "tools",
        // Somebody who can begin no chore has none to end either.
        "cancel" => "services",
        _ => return None,
    })
}

/// How a chore can fail: with a code, and with what else there is to say.
pub(super) type Failed = (&'static str, String);

pub(super) fn failed(code: &'static str) -> Failed {
    (code, String::new())
}

pub(super) fn troubled(trouble: Trouble) -> Failed {
    (if trouble.code == "stopped" { "cancelled" } else { trouble.code }, trouble.more)
}

impl Desk {
    pub(super) fn errand(self: &Arc<Self>, id: &str, op: &str, mut given: Given) -> Result<(), Refusal> {
        let given = &mut given;
        match op {
            "services" => {
                given.end()?;
                self.tell(id, op, self.services())
            }
            "cancel" => {
                let chore = given.text("chore")?;
                given.end()?;
                self.cancel(id, &chore)
            }
            "helpers" => {
                let run = given.text("run")?;
                given.end()?;
                self.helpers(id, &run)
            }
            "report" => {
                let (run, helper, offset) = (given.text("run")?, given.text("helper")?, given.count("offset")?);
                given.end()?;
                self.report(id, &run, &helper, offset.unwrap_or_default() as usize)
            }
            "delete" => {
                let (conversation, insist) = (given.text("conversation")?, given.flag("insist")?);
                given.end()?;
                self.delete(id, &conversation, insist)
            }
            "accounts" | "remove_key" | "sign_in" | "sign_out" | "disable_chatgpt" => {
                let is_other = op == "sign_in" && given.flag("other")?;
                given.end()?;
                self.pay(id, op, is_other)
            }
            #[cfg(windows)]
            _ => self.kept(id, op, given),
            #[cfg(not(windows))]
            _ => Err("unsupported_operation"),
        }
    }

    /// Answers with what somebody has asked for.
    pub(super) fn tell(&self, id: &str, event: &str, mut about: Value) -> Result<(), Refusal> {
        (about["event"], about["id"]) = (event.into(), id.into());
        self.reply(line(about));
        Ok(())
    }

    /// Lets something be done that takes long. Its end is an event of its own, whatever comes of it.
    pub(super) fn chore(
        self: &Arc<Self>,
        id: &str,
        op: &str,
        work: impl FnOnce(&Halt, &dyn Fn(Step)) -> Result<Value, Failed> + Send + 'static,
    ) -> Result<(), Refusal> {
        let cancel = Cancel::default();
        self.takes_chore(id, &cancel)?;
        let (desk, id, op) = (self.clone(), id.to_owned(), op.to_owned());
        // The host hears that it has begun before it hears anything else about it.
        self.reply(line(Body::Ack { id: &id, run: None, state: "started", reason: None, settings: None }));
        let chore = id.clone();
        let begun = std::thread::Builder::new().spawn(move || {
            let progress = Progress::new(desk.outbox.clone(), json!({"chore": chore, "op": op}));
            let halt = Halt::with(&cancel);
            let has_heard = desk.can("acquisition");
            let tell = |step| {
                if has_heard || step != Step::Waiting {
                    progress.step(&step);
                }
            };
            let work = || work(&halt, &tell);
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or(Err(failed("internal")));
            let mut event = json!({"event": "done", "chore": chore, "op": op});
            match done {
                Ok(result) => event["result"] = result,
                Err((code, more)) => {
                    event["code"] = code.into();
                    if !more.is_empty() {
                        event["about"] = more.into();
                    }
                }
            }
            desk.has_done_chore();
            desk.outbox.text(line(event), &Cancel::default());
            desk.ends_chore();
        });
        if begun.is_err() {
            self.ends_chore();
            self.outbox.text(line(json!({"event": "done", "chore": id, "code": "internal"})), &Cancel::default());
        }
        Ok(())
    }

    fn cancel(&self, id: &str, chore: &str) -> Result<(), Refusal> {
        let state = if self.cancels_chore(chore) { "stopping" } else { "finished" };
        self.reply(line(Body::Ack { id, run: None, state, reason: None, settings: None }));
        Ok(())
    }

    /// What this Lemma is and can do here. This starts nothing and asks nobody.
    fn services(&self) -> Value {
        let place = self.bench.place.as_ref();
        let install = place.and_then(|place| place.install.as_ref());
        let computation = match (install, &self.bench.compute) {
            (Some(install), Some(compute)) => {
                let trouble = compute.trouble().or_else(|| install.missing());
                let memories = MEMORIES.into_iter().filter(|memory| compute.has_memory(*memory)).collect::<Vec<_>>();
                json!({"state": if trouble.is_some() { "unavailable" } else { "ready" }, "code": trouble,
                    "languages": ["python", "cpp"], "at_once": 1, "memory_gb": memories,
                    "seconds": {"least": SECONDS.start(), "usual": 300, "most": SECONDS.end()},
                    "solver": compute.solves(), "lean": compute.proves(), "checkers": checkers()})
            }
            _ => json!({"state": "not_in_this_build"}),
        };
        json!({
            "lemma": env!("CARGO_PKG_VERSION"), "revision": option_env!("LEMMA_SOURCE_REVISION"), "protocol": super::VERSION,
            "build": {"chatgpt": cfg!(feature = "chatgpt"), "demo": cfg!(feature = "demo"), "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH},
            "state_formats": {"conversations": crate::store::format(), "evidence": crate::compute::evidence_format()},
            "limits": {"frame_bytes": FRAME_BYTES, "page_bytes": PAGE_BYTES},
            "computation": computation,
            "capabilities": self.capabilities.to_vec(),
        })
    }

    /// Whoever has helped with a question, from the disk. This begins nothing.
    fn helpers(&self, id: &str, run: &str) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (_, run) = self.look(&mut store, run)?;
        let all = store.helpers(run.key)?;
        let objections = store.objections(run.key)?;
        let revision = store.revision(run.key)?;
        let now = store.candidate(run.key)?.map(|(now, _)| now.hash);
        let show = |one: &Helper| -> Result<Value, Refusal> {
            let (text, is_whole) = store.report(one)?;
            let spent = store.spent_by(one)?;
            let state = match one.run.status {
                Status::Active => "active",
                Status::Paused if one.ended.is_none() => "paused",
                _ if is_whole => "finished",
                _ => "ended",
            };
            let found = objections.iter().filter(|found| found.helper == one.run.key).map(told).collect::<Vec<_>>();
            Ok(json!({
                "helper": helper::name(one.role, one.number), "role": one.role.word(), "run": one.run.id,
                "conversation": one.conversation.id, "task": clipped(&one.task, 4_096), "state": state,
                "code": one.run.code, "amendments": one.revision, "current": one.revision == revision,
                "candidate": one.candidate.as_ref().map(|candidate| &candidate.hash),
                // Nobody has looked at an answer that was changed since.
                "about_this_answer": one.candidate.as_ref().map(|then| Some(&then.hash) == now.as_ref()),
                "inputs": serde_json::from_str::<Value>(&one.grants).unwrap_or_default(),
                "verdict": (one.role == Role::Reviewer && is_whole).then(|| helper::Verdict::of(&text).map(word)).flatten(),
                "objections": found, "report_bytes": text.len(), "read_by_model": one.is_told,
                "usage": {"requests": spent.requests, "input": spent.input, "output": spent.output},
            }))
        };
        let helpers = all.iter().map(show).collect::<Result<Vec<_>, _>>()?;
        drop(store);
        // That somebody agrees proves nothing, and no answer is called checked by it.
        self.tell(id, "helpers", json!({"run": run.id, "helpers": helpers, "checked": false}))
    }

    fn report(&self, id: &str, run: &str, name: &str, offset: usize) -> Result<(), Refusal> {
        let mut store = lock(&self.store);
        let (_, run) = self.look(&mut store, run)?;
        let all = store.helpers(run.key)?;
        let one = all.iter().find(|one| helper::name(one.role, one.number) == name).ok_or("unknown_helper")?;
        let (text, is_whole) = store.report(one)?;
        drop(store);
        let rest = text.get(offset..).ok_or("invalid_cursor")?;
        let piece = clipped(rest, PAGE_BYTES / 4);
        let about = json!({"run": run.id, "helper": name, "complete": is_whole, "offset": offset, "total": text.len(),
            "text": piece, "checked": false});
        self.tell(id, "report", about)
    }

    /// Removes a conversation, everybody who has helped there, and what programs have left in it. What a host has changed in
    /// its documents stays, because that is not here.
    fn delete(&self, id: &str, conversation: &str, insist: bool) -> Result<(), Refusal> {
        self.finished();
        if self.has_chore_for(conversation) {
            return Err("busy");
        }
        let mut store = lock(&self.store);
        let saved = match self.find(&store, conversation) {
            // Somebody who helps has worked there. That goes together with the question that it was for.
            Err("unknown_conversation") if insist && !store.has(conversation)? => {
                // Something can have come in between before, and then these are all that is left.
                let is_there = self.forget_evidence(conversation)?;
                drop(store);
                return match is_there {
                    true => self.tell(id, "deleted", json!({"conversation": conversation, "unresolved": 0})),
                    false => Err("unknown_conversation"),
                };
            }
            found => found?,
        };
        let Some(held) = self.own(&mut store, &saved)? else { return Err("run_open") };
        let all: Vec<String> = std::iter::once(saved.id.clone()).chain(store.hidden(&saved)?).collect();
        if !insist && all.iter().try_fold(false, |any, one| self.has_evidence(one).map(|has| any || has))? {
            return Err("has_artifacts");
        }
        store.is_deletable(&saved, insist)?;
        for one in &all {
            self.forget_evidence(one)?;
        }
        let runs = store.unfinished(&saved)?;
        let left = store.delete(&saved, insist)?;
        drop((held, store));
        runs.iter().for_each(|run| drop(self.bench.forget(&run.id)));
        self.tell(id, "deleted", json!({"conversation": conversation, "unresolved": left}))
    }

    #[cfg(windows)]
    fn has_evidence(&self, conversation: &str) -> Result<bool, Refusal> {
        self.bench.place.as_ref().map_or(Err("evidence_unavailable"), |place| {
            let own = place.own();
            crate::records::holds(place.at(&own), conversation)
        })
    }

    #[cfg(windows)]
    fn forget_evidence(&self, conversation: &str) -> Result<bool, Refusal> {
        self.bench.place.as_ref().map_or(Err("evidence_unavailable"), |place| {
            let own = place.own();
            crate::records::delete(place.at(&own), conversation)
        })
    }

    #[cfg(not(windows))]
    fn has_evidence(&self, _: &str) -> Result<bool, Refusal> {
        Ok(false)
    }

    #[cfg(not(windows))]
    fn forget_evidence(&self, _: &str) -> Result<bool, Refusal> {
        Ok(false)
    }

    /// A new key takes the place of the old one. What was asked before stays with whoever has paid for it.
    pub(super) fn set_key(&self, id: &str, key: &Zeroizing<String>, workspace: Option<&str>) -> Result<(), Refusal> {
        let accounts = self.accounts()?;
        accounts.set_key(key, workspace)?;
        self.tell(id, "accounts", accounts.states())
    }

    fn accounts(&self) -> Result<Arc<Accounts>, Refusal> {
        self.host.accounts.clone().ok_or("unsupported_operation")
    }

    fn pay(self: &Arc<Self>, id: &str, op: &str, is_other: bool) -> Result<(), Refusal> {
        let accounts = self.accounts()?;
        match op {
            "remove_key" => accounts.remove_key()?,
            "sign_in" | "sign_out" if !accounts.methods().contains(&"chatgpt") => return Err("auth_not_allowed"),
            "sign_in" => {
                return self.chore(id, op, move |halt, _| {
                    accounts.sign_in(is_other, &halt.cancel).map_err(failed)?;
                    Ok(accounts.states())
                });
            }
            "sign_out" => {
                return self.chore(id, op, move |halt, _| {
                    let is_confirmed = accounts.sign_out(&halt.cancel).map_err(failed)?;
                    let mut states = accounts.states();
                    // Here it is over in any case.
                    states["confirmed"] = is_confirmed.into();
                    Ok(states)
                });
            }
            "disable_chatgpt" => accounts.forbid_plans(),
            _ => {}
        }
        self.tell(id, "accounts", accounts.states())
    }
}

fn word(verdict: helper::Verdict) -> &'static str {
    match verdict {
        helper::Verdict::NoObjection => "no_objection",
        helper::Verdict::Objections => "objections",
        helper::Verdict::Undecided => "undecided",
    }
}

fn told(found: &Objection) -> Value {
    json!({"number": found.number, "state": found.state.word(), "text": clipped(&found.body, 8_192),
        "answer": found.how.as_ref().map(|how| clipped(how, 8_192))})
}

#[cfg(windows)]
fn checkers() -> Vec<&'static str> {
    crate::compute::checkers().collect()
}

#[cfg(not(windows))]
fn checkers() -> Vec<&'static str> {
    Vec::new()
}

#[cfg(windows)]
impl Place {
    /// Its own records. `own` is what [`Place::own`] returns.
    pub(super) fn at<'a>(&'a self, own: &'a std::path::Path) -> crate::records::At<'a> {
        crate::records::At { home: own, tools: &self.home, scope: &self.scope }
    }

    pub(super) fn archive(&self) -> Result<crate::compute::evidence::Archive, Refusal> {
        self.at(&self.own()).open()
    }
}
