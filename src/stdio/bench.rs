//! What a model can do for a host besides its documents: run programs, and have somebody help. The host says with each
//! question how far that goes, and nothing of it is taken from the disk. Whatever somebody has to decide about waits here, and
//! only as long as this process lives. After that the model asks for it again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Outbox, VERSION};
use crate::cancel::lock;
use crate::compute::{Acquire, Allowed, Ceiling, Compute, Getting, Install, MEMORIES, SECONDS, Step, Waiting, is_id};
use crate::engine::{Tool, Tools};
use crate::helper::{self, Consent, Delegation, Proposal, Sight, Team};
use crate::store::Refusal;
use crate::vault::opaque;
use crate::web::Web;
use crate::workspace::{Permission, Scope};

/// Where everything of one host is, and what runs programs here.
pub struct Place {
    pub home: PathBuf,
    pub scope: String,
    /// Missing in a Lemma that came without it.
    pub install: Option<Arc<Install>>,
}

impl Place {
    /// What only this host has.
    pub fn own(&self) -> PathBuf {
        self.home.join(&self.scope)
    }
}

/// The most files of others that one question can use.
const INPUTS: usize = 64;
/// So many questions can wait for a decision at the same time.
const WAITING: usize = 32;
/// How often the host hears how far something has come.
const MOMENT: Duration = Duration::from_millis(250);

/// What programs may do for one question. Whatever is missing is not allowed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Programs {
    pub permission: Permission,
    /// Whether they may have packages, tools and libraries downloaded.
    #[serde(default)]
    acquire: Acquire,
    /// They may leave files for good.
    #[serde(default)]
    keep: bool,
    /// Also more than is usual, each time after a question.
    #[serde(default)]
    keep_large: bool,
    #[serde(default)]
    lean: bool,
    /// Kept files of other conversations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    memory_gb: Option<u64>,
}

impl Programs {
    fn is_valid(&self) -> bool {
        self.inputs.len() <= INPUTS
            && self.inputs.iter().all(|id| is_id(id))
            && self.seconds.is_none_or(|seconds| SECONDS.contains(&seconds))
            && self.memory_gb.is_none_or(|memory| MEMORIES.contains(&memory))
            && (self.keep || !self.keep_large)
    }

    fn ceiling(&self) -> Ceiling {
        let usual = Ceiling::default();
        Ceiling { seconds: self.seconds.unwrap_or(usual.seconds), memory_gb: self.memory_gb }
    }

    fn allowed(&self, conversation: &str) -> Allowed {
        let inputs = Some((conversation.to_owned(), self.inputs.clone()));
        Allowed { acquire: self.acquire, keep: self.keep, keep_large: self.keep_large, inputs }
    }

    /// The same, but nothing that this one does not allow.
    fn within(&self, other: &Self) -> Self {
        let (own, most) = (self.ceiling(), other.ceiling());
        let (usual, gb) = (Ceiling::default(), |one: &Ceiling| [one.python_gb(), one.cpp_gb()]);
        let is_least = |one: &Ceiling, other: &Ceiling| gb(one).iter().zip(gb(other)).all(|(one, other)| *one <= other);
        Self {
            permission: self.permission.max(other.permission),
            acquire: self.acquire.min(other.acquire),
            keep: self.keep && other.keep,
            keep_large: self.keep_large && other.keep_large,
            lean: self.lean && other.lean,
            inputs: self.inputs.iter().filter(|id| other.inputs.contains(id)).cloned().collect(),
            seconds: Some(own.seconds.min(most.seconds)).filter(|seconds| *seconds != usual.seconds),
            memory_gb: match () {
                () if is_least(&own, &most) => self.memory_gb,
                () if is_least(&most, &own) => other.memory_gb,
                // Each of them allows less for one of the languages.
                () => gb(&own).into_iter().chain(gb(&most)).min(),
            },
        }
    }
}

/// On what terms a question is worked on. None of it follows from anything else that a host allows.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Terms {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computation: Option<Programs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegation: Option<Delegation>,
    /// Somebody else is to look for errors in the last answer, this once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub review: bool,
}

impl Terms {
    pub fn is_any(&self) -> bool {
        self.computation.is_some() || self.delegation.is_some()
    }

    pub fn runs(&self) -> bool {
        self.computation.as_ref().is_some_and(|programs| programs.permission != Permission::ReadOnly)
    }

    /// Programs may read files that nobody has said may be seen by everybody.
    pub fn is_private(&self) -> bool {
        self.runs() && self.computation.as_ref().is_some_and(|programs| !programs.inputs.is_empty())
    }

    /// Nothing that is not allowed any more stays allowed for what was to follow.
    fn lower(&mut self, now: &Self) {
        if let (Some(own), Some(now)) = (&mut self.computation, &now.computation) {
            *own = own.within(now);
        }
        if let (Some(own), Some(now)) = (&mut self.delegation, now.delegation) {
            *own = (*own).min(now);
        }
        self.review &= now.delegation != Some(Delegation::Off);
    }

    /// Puts this in place of what it names. Whoever takes helpers back means somebody who was to look for errors as well.
    pub fn change(&mut self, change: &Self) {
        self.computation = change.computation.clone().or(self.computation.take());
        self.delegation = change.delegation.or(self.delegation);
        self.review &= change.delegation != Some(Delegation::Off);
    }
}

/// What holds for one question as long as this process knows of it.
pub(super) struct Standing {
    pub conversation: String,
    pub terms: Terms,
    pub scope: Option<Scope>,
    pub web: Web,
    /// What the host was told. By then the question before it can have had another one.
    pub effort: Option<String>,
}

pub(super) enum What {
    Program(Box<Waiting>),
    Helper(Proposal),
}

impl What {
    fn is_changed(&self, change: &Terms) -> bool {
        match self {
            Self::Program(_) => change.computation.is_some(),
            Self::Helper(_) => change.delegation.is_some(),
        }
    }
}

struct Pending {
    approval: String,
    run: String,
    what: What,
}

/// Whoever works on one question besides the model, and what they may do.
pub(super) struct Crew {
    pub compute: Option<Arc<Compute>>,
    pub consent: Arc<Consent>,
    pub terms: Mutex<Terms>,
    pub team: Mutex<Option<Arc<Team>>>,
}

impl Crew {
    /// What the model can ask for from here on. Nobody reads about what is not allowed anyway.
    pub fn tools(&self) -> Vec<Tool> {
        let compute = self.compute.as_deref().filter(|_| lock(&self.terms).runs());
        let helpers = helper::TOOLS.into_iter().filter(|_| self.consent.is_on());
        compute.map(Tools::tools).unwrap_or_default().into_iter().chain(helpers).collect()
    }

    /// Somebody has paused or changed the question.
    pub fn make_way(&self) {
        if let Some(compute) = &self.compute {
            let _ = compute.make_way();
        }
    }

    pub fn shorten(&self, deadline: Option<Instant>) {
        self.compute.iter().for_each(|compute| compute.shorten(deadline));
    }

    pub fn stop_helper(&self) -> bool {
        let team = lock(&self.team).clone();
        team.is_some_and(|team| team.stop().is_some())
    }
}

#[derive(Default)]
struct State {
    standing: HashMap<String, Standing>,
    pending: Vec<Pending>,
    /// Why a question that was to follow does not.
    held: HashMap<String, Refusal>,
}

pub(super) struct Bench {
    pub place: Option<Place>,
    /// One thing runs at a time here, whatever it is for.
    pub compute: Option<Arc<Compute>>,
    capabilities: Arc<[&'static str]>,
    state: Mutex<State>,
}

impl Bench {
    /// `place` is only asked for if the host wants anything that needs one.
    pub fn new(place: impl FnOnce() -> Option<Place>, capabilities: Arc<[&'static str]>) -> Self {
        const NEED: [&str; 5] = ["computation", "evidence", "tools", "deletion", "services"];
        let place = capabilities.iter().any(|one| NEED.contains(one)).then(place).flatten();
        let compute = place.as_ref().and_then(|place| {
            let compute = Compute::hosted(place.install.clone()?, &place.home, &place.scope);
            let is_attended = capabilities.contains(&"approvals");
            let compute = if is_attended { compute } else { compute.unattended() };
            Some(Arc::new(if capabilities.contains(&"plots") { compute.drawing() } else { compute }))
        });
        Self { place, compute, capabilities, state: Mutex::default() }
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities.contains(&capability)
    }

    /// Whether this host can let a question be worked on like that.
    pub fn admits(&self, terms: &Terms, has_tools: bool, web: Web) -> Result<(), Refusal> {
        if web.is_on() && terms.is_private() {
            // What a program prints about them could get into what the model searches for.
            return Err("web_sealed");
        }
        if let Some(programs) = &terms.computation {
            if !self.can("computation") || !programs.is_valid() {
                return Err("invalid_request");
            }
            if programs.acquire.is_planned() && !self.can("acquisition") {
                return Err("invalid_request");
            }
            if (programs.permission == Permission::Ask || programs.acquire.is_planned()) && !self.can("approvals") {
                return Err("capability_missing");
            }
            if terms.runs() {
                let compute = self.compute.as_ref().ok_or("computation_unavailable")?;
                if compute.trouble().is_some() {
                    return Err("computation_unavailable");
                }
                if programs.memory_gb.is_some_and(|memory| !compute.has_memory(memory)) {
                    return Err("memory_unavailable");
                }
                if !self.know(&programs.inputs) {
                    return Err("unknown_item");
                }
            }
        }
        if (terms.delegation.is_some() || terms.review) && !self.can("delegation") {
            return Err("invalid_request");
        }
        if terms.delegation == Some(Delegation::Ask) && !self.can("approvals") {
            return Err("capability_missing");
        }
        let is_helped = terms.review || terms.delegation.is_some_and(|delegation| delegation != Delegation::Off);
        if (terms.runs() || is_helped) && !has_tools { Err("tools_unsupported") } else { Ok(()) }
    }

    #[cfg(windows)]
    fn know(&self, items: &[String]) -> bool {
        let Some(archive) = self.place.as_ref().filter(|_| !items.is_empty()).map(Place::archive) else {
            return items.is_empty();
        };
        archive.is_ok_and(|archive| {
            items.iter().all(|id| archive.find(id).is_ok_and(|one| one.is_some_and(|one| one.gone.is_none())))
        })
    }

    #[cfg(not(windows))]
    fn know(&self, items: &[String]) -> bool {
        items.is_empty()
    }

    /// Lets this hold for the question that begins or goes on now. Nobody is there if no host has asked for anybody.
    pub fn crew(&self, conversation: &str, terms: Terms, has_tools: bool) -> Option<Arc<Crew>> {
        if !has_tools || !(self.can("computation") || self.can("delegation")) {
            return None;
        }
        let compute = self.compute.clone().filter(|_| self.can("computation"));
        if let Some(compute) = &compute {
            let (permission, ceiling, lean, allowed) = held(&terms, conversation);
            compute.bind(permission, ceiling, lean, allowed);
        }
        let consent = Consent::new(terms.delegation.unwrap_or_default());
        consent.review(terms.review);
        let (consent, team) = (Arc::new(consent), Mutex::default());
        Some(Arc::new(Crew { compute, consent, terms: Mutex::new(terms), team }))
    }

    /// Changes what holds for a question that is being worked on. A program that this ends has ended or is about to. Whoever
    /// helps has to be stopped by the caller, if they were taken back.
    pub fn change(&self, conversation: &str, crew: &Crew, change: &Terms) {
        let now = {
            let mut terms = lock(&crew.terms);
            terms.change(change);
            terms.clone()
        };
        if let (Some(compute), Some(_)) = (&crew.compute, &change.computation) {
            let (permission, ceiling, lean, allowed) = held(&now, conversation);
            compute.rebind(permission, ceiling, lean, allowed);
        }
        if let Some(delegation) = change.delegation {
            crew.consent.allow(delegation);
        }
        self.lower(conversation, |standing| standing.terms.lower(change));
    }

    /// The same for everything in this conversation that waits or is to follow.
    pub fn lower(&self, conversation: &str, lower: impl Fn(&mut Standing)) {
        let mut state = lock(&self.state);
        state.standing.values_mut().filter(|standing| standing.conversation == conversation).for_each(lower);
    }

    /// Remembers what holds for a question that waits or is to follow.
    pub fn stand(&self, run: &str, standing: Standing) {
        lock(&self.state).standing.insert(run.to_owned(), standing);
    }

    pub fn standing<T>(&self, run: &str, read: impl FnOnce(&mut Standing) -> T) -> Option<T> {
        lock(&self.state).standing.get_mut(run).map(read)
    }

    /// Whatever was decided or asked about this question before does not count any more.
    pub fn forget(&self, run: &str) -> Option<Standing> {
        let mut state = lock(&self.state);
        state.pending.retain(|one| one.run != run);
        state.held.remove(run);
        state.standing.remove(run)
    }

    pub fn hold(&self, run: &str, why: Refusal) {
        lock(&self.state).held.insert(run.to_owned(), why);
    }

    pub fn why_held(&self, run: &str) -> Option<Refusal> {
        lock(&self.state).held.get(run).copied()
    }

    /// What somebody has to decide about before this run goes on. The event has everything that they have to see.
    pub fn asks(&self, run: &str, crew: &Crew) -> Option<String> {
        let waiting = crew.compute.as_ref().and_then(|compute| compute.take_waiting());
        let what = match waiting {
            Some(waiting) => What::Program(Box::new(waiting)),
            None => What::Helper(crew.consent.take_waiting()?),
        };
        let approval = format!("a{}", &opaque().ok()?[..12]);
        let mut event = json!({"event": "approval_required", "approval": approval});
        let call = match &what {
            What::Program(waiting) if matches!(waiting.getting, Getting::Asks(_)) => {
                let Getting::Asks(plan) = &waiting.getting else { return None };
                event["kind"] = "acquisition".into();
                event["who"] = waiting.who.unwrap_or("model").to_lowercase().into();
                event["purpose"] = json!({"language": waiting.language});
                event["plan"] = plan.told();
                event["amendments"] = waiting.revision().into();
                waiting.call()
            }
            What::Program(waiting) => {
                event["kind"] = "computation".into();
                event["who"] = waiting.who.unwrap_or("model").to_lowercase().into();
                event["language"] = waiting.language.into();
                event["limits"] = json!({"seconds": waiting.seconds, "memory_bytes": waiting.memory});
                event["reads_kept"] = waiting.has_inputs.into();
                event["notes"] = waiting.notes.clone().into();
                if waiting.is_own {
                    // Lemma's own program does that, and this is what it gets.
                    event["about"] = waiting.code.clone().into();
                }
                event["amendments"] = waiting.revision().into();
                waiting.call()
            }
            What::Helper(proposal) => {
                event["kind"] = "delegation".into();
                event["role"] = proposal.role.word().into();
                event["task"] = proposal.task.clone().into();
                event["again"] = proposal.is_again.into();
                event["amendments"] = proposal.revision().into();
                proposal.call()
            }
        };
        let arguments: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
        event["operations"] = json!([{"tool": call.name, "arguments": arguments}]);
        let mut state = lock(&self.state);
        state.pending.retain(|one| one.run != run);
        if state.pending.len() >= WAITING {
            state.pending.remove(0);
        }
        state.pending.push(Pending { approval, run: run.to_owned(), what });
        Some(event.to_string())
    }

    /// Whether this process still knows what this approval is about.
    pub fn waits_for(&self, run: &str, approval: Option<&str>) -> Option<String> {
        let state = lock(&self.state);
        let one = state.pending.iter().find(|one| one.run == run)?;
        approval.is_none_or(|approval| approval == one.approval).then(|| one.approval.clone())
    }

    /// Changes what holds for a question that waits. Somebody who is to decide has seen it with what held before, so they
    /// have to be asked again.
    pub fn change_waiting(&self, run: &str, change: &Terms) -> bool {
        let mut state = lock(&self.state);
        let Some(standing) = state.standing.get_mut(run) else { return false };
        standing.terms.change(change);
        state.pending.retain(|one| one.run != run || !one.what.is_changed(change));
        true
    }

    /// Whether what somebody decides about was shown to them with these terms.
    pub fn was_shown_with(&self, run: &str, now: &Terms) -> bool {
        let state = lock(&self.state);
        let Some(before) = state.standing.get(run).map(|standing| &standing.terms) else { return false };
        state.pending.iter().filter(|one| one.run == run).all(|one| match one.what {
            What::Program(_) => before.computation == now.computation,
            What::Helper(_) => before.delegation == now.delegation,
        })
    }

    pub fn take(&self, run: &str) -> Option<What> {
        let pending = &mut lock(&self.state).pending;
        let at = pending.iter().position(|one| one.run == run)?;
        Some(pending.remove(at).what)
    }

    /// What a host hears of the terms, with everything that it has left open.
    pub fn told(&self, terms: &Terms) -> Value {
        let mut told = json!({});
        if self.can("computation") {
            let (permission, ceiling, lean, allowed) = held(terms, "");
            let inputs = allowed.inputs.map(|(_, inputs)| inputs).unwrap_or_default();
            told["computation"] = json!({"permission": permission, "acquire": allowed.acquire, "keep": allowed.keep,
                "keep_large": allowed.keep_large, "lean": lean, "inputs": inputs, "seconds": ceiling.seconds,
                "memory_gb": {"python": ceiling.python_gb(), "cpp": ceiling.cpp_gb()}});
        }
        if self.can("delegation") {
            told["delegation"] = terms.delegation.unwrap_or_default().word().into();
            told["review"] = terms.review.into();
        }
        told
    }
}

fn held(terms: &Terms, conversation: &str) -> (Permission, Ceiling, bool, Allowed) {
    match &terms.computation {
        Some(programs) => (programs.permission, programs.ceiling(), programs.lean, programs.allowed(conversation)),
        None => {
            let inputs = Some((conversation.into(), vec![]));
            let allowed = Allowed { acquire: Acquire::No, keep: false, keep_large: false, inputs };
            (Permission::ReadOnly, Ceiling::default(), false, allowed)
        }
    }
}

/// Tells the host how far something has come. That is not kept and has no number, and the host gets it only if it reads fast enough.
pub(super) struct Progress {
    outbox: Arc<Outbox>,
    about: Value,
    last: Mutex<Option<(String, Instant)>>,
}

impl Progress {
    /// `about` says what this belongs to, such as a run.
    pub fn new(outbox: Arc<Outbox>, about: Value) -> Self {
        Self { outbox, about, last: Mutex::default() }
    }

    fn tell(&self, more: Value, kind: String) {
        {
            let mut last = lock(&self.last);
            if last.as_ref().is_some_and(|(before, at)| *before == kind && at.elapsed() < MOMENT) {
                return;
            }
            *last = Some((kind, Instant::now()));
        }
        let mut line = json!({"v": VERSION, "event": "progress"});
        for part in [self.about.clone(), more] {
            if let (Value::Object(line), Value::Object(part)) = (&mut line, part) {
                line.extend(part);
            }
        }
        self.outbox.hint(format!("{line}\n"));
    }

    pub fn step(&self, step: &Step) {
        let about = step.about();
        let kind = format!("{}{}", about["step"], about["name"]);
        self.tell(about, kind);
    }

    pub fn helper(&self, sight: Option<&Sight>) {
        let Some(sight) = sight else { return self.tell(json!({"helper": null}), "nobody".into()) };
        let helper = json!({"name": sight.name(), "role": sight.role.word(), "doing": sight.doing,
            "requests": sight.requests, "tokens": sight.tokens});
        self.tell(json!({"helper": helper}), format!("{} {}", sight.name(), sight.doing));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_was_lowered_gets_more_in_any_language() {
        let programs = |memory_gb| Programs {
            permission: Permission::Auto,
            acquire: Acquire::No,
            keep: false,
            keep_large: false,
            lean: false,
            inputs: Vec::new(),
            seconds: None,
            memory_gb,
        };
        for own in [None, Some(1), Some(2), Some(4), Some(8)] {
            for most in [None, Some(1), Some(2), Some(4), Some(8)] {
                let all = [programs(own), programs(most), programs(own).within(&programs(most))];
                let [own, most, now] = all.each_ref().map(Programs::ceiling);
                assert!(now.python_gb() <= own.python_gb().min(most.python_gb()));
                assert!(now.cpp_gb() <= own.cpp_gb().min(most.cpp_gb()));
                assert!(all[2].is_valid());
            }
        }
    }

    #[test]
    fn whoever_takes_helpers_back_means_the_reviewer_too() {
        let change = Terms { delegation: Some(Delegation::Off), ..Terms::default() };
        for put in [Terms::change, Terms::lower] {
            let mut terms = Terms { review: true, ..Terms::default() };
            put(&mut terms, &change);
            assert!(!terms.review);
        }
    }
}
