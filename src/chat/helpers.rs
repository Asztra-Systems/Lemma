//! Those who help with a question: how far the model may have that, the decision about one of them, and what they do.

use std::sync::Arc;
use std::time::Instant;

use super::{Chat, Leave};
use crate::cancel::lock;
#[cfg(windows)]
use crate::compute::Trouble;
use crate::connect::{self, Connection};
use crate::engine::{Control, Failure, Mode, Tool, Tools};
use crate::files::Desk;
#[cfg(windows)]
use crate::helper::Verdict;
use crate::helper::{self, Delegation, Lead, Proposal, Sight, Team};
use crate::record::{Message, Recorder};
#[cfg(windows)]
use crate::records::{self, Said};
use crate::screen::{self, Place};
use crate::settings;
use crate::store::helpers::{Helper, Objection, REVIEW_IT, Role, State};
use crate::store::{Refusal, Run, Saved, Status, Store};
use crate::turn::Reason;

/// What counts from now on, for people.
pub(super) fn allowed(delegation: Delegation) -> &'static str {
    match delegation {
        Delegation::Off => "Helpers off: one model works on your question, and nobody helps it.",
        Delegation::Ask => "Helpers ask: the model can propose somebody who helps it, and you decide about each.",
        Delegation::Auto => {
            "Helpers auto: the model can have somebody look into a part of your question, work it out independently or look for \
                errors in the answer. It is the same model with the same payer, and its requests count toward the same limits."
        }
    }
}

pub(super) const NOT_IN_DEMO: &str = "Nobody can help in the demo.";
pub(super) const WHICH: &str = "Type /delegation off, /delegation ask or /delegation auto.";

pub(super) const NO_TOOLS: &str = "Nobody helps this one, because that takes a model that is known to use tools. Type /model to choose \
    another one.";

/// What models have said about answers.
#[cfg(windows)]
#[derive(Default)]
struct Reviews {
    reviewed: Vec<String>,
    disputed: Vec<String>,
    unresolved: Vec<String>,
}

/// Whether somebody can help the model of this connection. One that its provider keeps at a question cannot wait for them.
/// Before the first question of all nobody has given the payer a name yet, and this counts for that question as well.
pub(super) fn can_have(connection: &Connection, mode: Mode) -> bool {
    let is_known = connection.party.is_some() || connection.payer.is_some();
    connection.traits.tools && mode != Mode::Native && is_known
}

impl Chat {
    /// Everything that the model can ask for with a question like this.
    pub(super) fn tools(&self, connection: &Connection, mode: Mode) -> Vec<Tool> {
        let mut tools = self.kit(connection, mode).tools();
        tools.extend(helper::TOOLS.iter().filter(|_| self.has_helpers(connection, mode)));
        if let Some(folder) = self.folder_for(connection, mode) {
            tools.extend(Desk::tools_for(folder, self.permission, self.compute.as_deref()));
        }
        tools
    }

    pub(super) fn has_helpers(&self, connection: &Connection, mode: Mode) -> bool {
        self.services.is_some() && can_have(connection, mode) && self.consent.is_on()
    }

    /// Whether anybody has ever helped here.
    pub(super) fn has_helped(&self) -> bool {
        let helped = |(store, open): (&Arc<_>, &super::saved::Open)| lock::<Store>(store).helped(open.saved());
        self.store.as_ref().zip(self.open.as_ref()).is_some_and(|both| helped(both).is_ok_and(|all| !all.is_empty()))
    }

    /// `/verify` alone: somebody else looks for errors in the last answer, this once and whatever is allowed otherwise.
    pub(super) fn review(&mut self) -> Result<(), Leave> {
        const HOW: &str = "Type /verify and the ID of a check or a file. /artifacts and /evidence show them.";
        let is_possible = self.services.is_some()
            && self.connection.as_ref().is_some_and(|connection| can_have(connection, Mode::Usual));
        if !is_possible || self.conversation.items.is_empty() || !self.is_answered || self.is_waiting() {
            self.note(HOW);
            return Ok(());
        }
        let web = self.why_no_web_with(&self.limits());
        let limits = screen::either(&screen::limits(&self.limits()));
        let title = format!(
            "Have somebody look for errors in the last answer?\n\nIt is the same model in a fresh conversation. It gets what you have \
                asked and the answer, and nothing else of this conversation. Then the model corrects what is wrong. This is a question of its \
                own for up to {limits}, and your settings stay as they are.{web} That nothing is found proves nothing. To check a file or a \
                certificate again instead, type /verify and its ID."
        );
        let names = ["No", "Yes · ask that now"].map(str::to_owned);
        if self.in_panel(|chat| chat.choose(&title, &names, 0, super::setup::BACK))? != Some(1) {
            return Ok(());
        }
        let Ok(message) = Message::new(REVIEW_IT.into()) else { return Ok(()) };
        self.send(vec![message])
    }

    /// `/delegation`
    pub(super) fn set_delegation(&mut self, words: &str) -> Result<(), Leave> {
        if self.services.is_none() {
            self.note(NOT_IN_DEMO);
            return Ok(());
        }
        let delegation = match (words, Delegation::named(words)) {
            ("", _) => match self.in_panel(Self::choose_delegation)? {
                Some(delegation) => delegation,
                None => return Ok(()),
            },
            (_, Some(delegation)) => delegation,
            _ => {
                self.note(WHICH);
                return Ok(());
            }
        };
        self.consent.allow(delegation);
        let save = |all: &mut settings::Settings| all.delegation = Some(delegation.word().into());
        if self.services.as_ref().is_some_and(|services| settings::update(&services.home, save).is_err()) {
            self.note("This could not be saved, so it counts for this window only.");
        }
        let more = match delegation {
            Delegation::Off => String::new(),
            _ if self.lacks_tools() => format!(" {NO_TOOLS}"),
            _ => format!(
                " From now on a question may use up to {} for all of them together, see /limits.{}{}",
                screen::either(&screen::limits(&self.limits())),
                self.why_no_dollars(),
                self.why_no_web_with(&self.limits())
            ),
        };
        self.note(&format!("{}{more}", allowed(delegation)));
        Ok(())
    }

    /// Nobody has said that this model can use tools, and without them it cannot have anybody help it.
    fn lacks_tools(&self) -> bool {
        self.connection.as_ref().is_some_and(|connection| !connection.traits.tools)
    }

    fn choose_delegation(&mut self) -> Result<Option<Delegation>, Leave> {
        let title = "May the model have somebody help it?\n\nThis is an experiment. A helper is the same model in a fresh \
            conversation: it looks into one part of your question, works it out independently, or looks for errors in the answer. \
            One works at a time. Its requests have the same payer and count toward the same limits as the rest of the question. That \
            two of them agree proves nothing.";
        let names = [
            "Off · nobody helps",
            "Ask · you decide about each one",
            "Auto · the model decides, within the limits of the question",
        ];
        let current = Delegation::ALL.iter().position(|one| *one == self.consent.delegation()).unwrap_or(0);
        let chosen = self.choose(title, &names.map(str::to_owned), current, super::setup::BACK)?;
        Ok(chosen.map(|index| Delegation::ALL[index]))
    }

    /// Whoever has not switched it on does not have to read about it.
    pub(super) fn delegation_state(&self) -> Option<&'static str> {
        match self.consent.delegation() {
            Delegation::Off => None,
            Delegation::Ask => Some("Helpers ask"),
            Delegation::Auto => Some("Helpers auto"),
        }
    }

    pub(super) fn delegation_status(&self) -> Option<String> {
        self.services.as_ref()?;
        let delegation = self.consent.delegation();
        let is_vain = delegation != Delegation::Off && self.lacks_tools();
        Some(format!("{}{}", allowed(delegation), if is_vain { format!(" {NO_TOOLS}") } else { String::new() }))
    }

    /// Shows whom the model wants to have help and asks whether they may. Returns whether there was an answer.
    pub(super) fn ask_about_helper(&mut self, proposal: Proposal) -> Result<bool, Leave> {
        let who = helper::title(proposal.role);
        if !proposal.task.trim().is_empty() {
            self.paper.aside("\n");
            let to = if proposal.is_again { "to go on with this" } else { "to look into this" };
            self.note(&format!("The model wants a helper ({who}) {to}:"));
            self.paper.aside("\n");
            self.paper.code(proposal.task.trim());
            self.paper.aside("\n");
        }
        let what = match (proposal.role, proposal.is_again) {
            (Role::Explorer, _) => "It gets the task above.",
            (Role::Solver, false) => "It works on your question without anything that the model has found so far.",
            (Role::Solver, true) => "It goes on from its own work with the words above.",
            (Role::Reviewer, false) => "It looks for errors in the answer that the model has now.",
            (Role::Reviewer, true) => "It looks once more at the answer as it is now.",
        };
        let left = self.paper.live.map_or("", |_| "\n\nThe limits of this question stay as they are.");
        let title = format!(
            "Let a helper work on this? ({who})\n\n{what} It is the same model, its requests have the same payer, and it may do \
                nothing that the model itself may not do.{left}"
        );
        let names = ["No · the model goes on alone", "Yes · this time only"].map(str::to_owned);
        self.keyboard.call_back();
        let chosen = self.in_panel(|chat| {
            if let Some(live) = chat.paper.live {
                live.uncover();
            }
            chat.choose(&title, &names, 0, super::setup::BACK)
        })?;
        if let Some(index) = chosen {
            self.consent.decide(proposal, index == 1);
        }
        Ok(chosen.is_some())
    }

    /// `/agents`: everybody who has helped with a question here, and what came of it. This reads what is saved and asks nobody.
    pub(super) fn show_agents(&mut self, words: &str) {
        const NOBODY: &str =
            "Nobody has helped in this conversation. /delegation says whether the model can have that.";
        let found = match (&self.store, &self.open) {
            (Some(store), Some(open)) => lock(store).everybody(open.saved()),
            _ => Ok(Vec::new()),
        };
        let all = match found {
            Ok(all) if all.is_empty() => return self.note(NOBODY),
            Ok(all) => all,
            Err(code) => return self.explain(&Failure::new(Reason::Paused, code), Place::Conversation),
        };
        if words == "stop" {
            return self.note("Nobody is helping right now.");
        }
        if !words.is_empty() {
            // Everything else that is shown here calls it Explorer 1 or Independent solver 1.
            let name = words.to_lowercase().replace(' ', "-");
            let is_it = |one: &Helper| {
                let title = format!("{} {}", helper::title(one.role), one.number).to_lowercase().replace(' ', "-");
                [helper::name(one.role, one.number), title].contains(&name)
            };
            let Some((_, found)) = all.iter().rev().find(|(_, one)| is_it(one)) else {
                return self.note("There is no such helper here. /agents lists them.");
            };
            let found = found.clone();
            return self.show_agent(&found);
        }
        let mut lines = Vec::new();
        let mut question = None;
        for (lead, one) in &all {
            if question != Some(lead.key) {
                lines.extend(question.map(|_| String::new()));
                lines.push(screen::start(&lead.prompt));
                question = Some(lead.key);
            }
            lines.extend(self.about(one, false));
        }
        lines.push(String::new());
        lines.push(
            "Nobody has checked what they say. /agents and a name, such as explorer-1, shows the whole report.".into(),
        );
        self.note(&lines.join("\n"));
    }

    fn show_agent(&self, one: &Helper) {
        let Some(store) = &self.store else { return };
        let report = lock(store).report(one).map(|(text, _)| text).unwrap_or_default();
        self.note(&self.about(one, true).join("\n"));
        self.paper.aside("\n");
        if report.trim().is_empty() {
            self.note("It has written nothing.");
        } else {
            self.paper.code(report.trim());
        }
    }

    /// What there is to say about one of them.
    fn about(&self, one: &Helper, is_whole: bool) -> Vec<String> {
        let Some(store) = &self.store else { return Vec::new() };
        let store = lock(store);
        let is_done = store.report(one).is_ok_and(|(_, is_done)| is_done);
        let state = if one.ended.is_none() && one.run.status == Status::Paused {
            "waits for the question to go on"
        } else {
            helper::ended(one, is_done)
        };
        let mut lines = vec![format!(
            "  {} {} · {} · {state}",
            helper::title(one.role),
            one.number,
            helper::name(one.role, one.number)
        )];
        if !one.task.trim().is_empty() {
            let task = if is_whole { one.task.trim().to_owned() } else { screen::start(&one.task) };
            lines.push(format!("    Task: {task}"));
        }
        if let Ok(spent) = store.spent_by(one) {
            lines.push(format!("    {}", screen::spent(&spent).replace('\n', " ")));
        }
        if store.revision(one.lead).is_ok_and(|revision| revision != one.revision) {
            lines.push("    The question was changed after this had begun.".into());
        }
        let objections = store.objections(one.lead).unwrap_or_default();
        let kept = self.compute.as_ref().map(|compute| compute.made_in(&one.conversation.id)).unwrap_or_default();
        drop(store);
        lines.extend(
            objections.iter().filter(|found| found.helper == one.run.key).map(|found| objection(found, is_whole)),
        );
        lines.extend(kept.0.iter().map(|(id, name)| format!("    Kept: {id} {name}")));
        lines.extend(kept.1.iter().map(|check| format!("    Checked by Lemma: {} {}", check.id, check.claim)));
        lines
    }

    /// What was checked here. That of whoever helps counts as much for what it says, and no answer is called supported by it.
    #[cfg(windows)]
    pub(super) fn checks(&self, conversation: &str) -> Result<[Vec<String>; 2], Trouble> {
        let mut both = records::checks(records::At::own(&self.home), conversation)?;
        let (Some(store), Some(open)) = (&self.store, &self.open) else { return Ok(both) };
        let helpers = lock(store).everybody(open.saved()).unwrap_or_default();
        let mut seen = Vec::new();
        for (_, one) in helpers {
            // Whoever goes on with something is in the same conversation as before.
            if seen.contains(&one.conversation.id) {
                continue;
            }
            seen.push(one.conversation.id.clone());
            let who = helper::name(one.role, one.number);
            for (all, own) in both.iter_mut().zip(records::checks(records::At::own(&self.home), &one.conversation.id)?)
            {
                if !own.is_empty() {
                    all.extend((!all.is_empty()).then(String::new));
                    all.push(format!("Asked for by {who}, and not by the model that answers:"));
                    all.extend(own);
                }
            }
        }
        Ok(both)
    }

    /// Everything that speaks for or against the answers here, each kind for itself: what a checker has found, what somebody has
    /// looked at, what is disputed and what nobody knows. A model that has looked at something is no checker, however sure it is.
    #[cfg(windows)]
    pub(super) fn evidence(&self, [checked, open]: [Vec<String>; 2]) -> Said {
        const NONE: &str = "Nothing was checked in this conversation by a checker of Lemma. That a program has run to its end is no \
            check, and neither is that somebody agrees.";
        let mut lines = Vec::new();
        if checked.is_empty() {
            lines.push(NONE.to_owned());
        } else {
            lines.push("CHECKED by a checker of Lemma. Each of these says what stands there and nothing else.".into());
            lines.extend(checked);
            lines.push("This is what is on record. `lemma verify` with an ID does a check again.".into());
        }
        let Reviews { reviewed, disputed, mut unresolved } = self.reviews();
        unresolved.splice(0..0, open);
        for (title, all) in [
            ("REVIEWED by a model that helps. Nobody has checked what it says.", reviewed),
            ("DISPUTED. Somebody objects to this, and that is not settled.", disputed),
            ("UNRESOLVED. Nobody has come to a result here.", unresolved),
        ] {
            if !all.is_empty() {
                lines.extend([String::new(), title.into()]);
                lines.extend(all);
            }
        }
        Said::good(lines)
    }

    /// What somebody has said about the answers here, and what became of it.
    #[cfg(windows)]
    fn reviews(&self) -> Reviews {
        let mut all = Reviews::default();
        let (Some(store), Some(open)) = (&self.store, &self.open) else { return all };
        let store = lock(store);
        let everybody = store.everybody(open.saved()).unwrap_or_default();
        let last = store.latest(open.saved()).ok().flatten().map(|run| run.key);
        for (lead, one) in everybody.iter().filter(|(_, one)| one.role == Role::Reviewer) {
            let mut name = helper::name(one.role, one.number);
            if last != Some(lead.key) {
                // Others have the same name with other questions, and the last answer is not the last one here.
                // What `/verify` asks is no question of the user, and the answer to one is what it was about.
                let asked = store.asked_in(lead.key).map_or_else(|_| lead.prompt.clone(), |(_, asked)| asked.prompt);
                let with =
                    if lead.prompt == REVIEW_IT { "With /verify after the question" } else { "With the question" };
                name = format!("{with} \"{}\": {name}", screen::start(&asked));
            }
            let (report, is_done) = store.report(one).unwrap_or_default();
            let raised = store.objections(lead.key).unwrap_or_default();
            let found: Vec<_> = raised.iter().filter(|found| found.helper == one.run.key).collect();
            // Whoever looks again can leave it at what they have said before.
            let is_before = |found: &Objection| {
                let raiser = everybody.iter().find(|(_, other)| other.run.key == found.helper);
                raiser
                    .is_some_and(|(_, other)| other.conversation.id == one.conversation.id && other.number < one.number)
            };
            let left: Vec<_> = raised.iter().filter(|found| is_before(found) && !found.state.is_settled()).collect();
            let has_objections = !found.is_empty() || left.iter().any(|found| found.state == State::Open);
            let of = one.candidate.as_ref().map_or("", |candidate| &candidate.hash[..12]);
            // An answer that was changed since has no review, and neither has one to a question that was changed since.
            let is_same = store
                .candidate(lead.key)
                .ok()
                .flatten()
                .is_some_and(|(now, _)| one.candidate.as_ref().is_some_and(|then| then.hash == now.hash));
            let is_current = is_same && store.revision(lead.key).is_ok_and(|revision| revision == one.revision);
            let is_from_before =
                || one.candidate.as_ref().is_some_and(|then| store.is_from_before(lead.key, then).unwrap_or(false));
            let which = match is_current {
                true => "the last answer",
                false if is_same => "the same answer to the question as it was before",
                false if is_from_before() => "the answer to the question before",
                false => "an earlier version of the answer",
            };
            let (has_result, state) = match Verdict::of(&report) {
                _ if !is_done => (false, "came to no result"),
                _ if has_objections => (true, "has objections"),
                Some(Verdict::NoObjection) if left.is_empty() => (true, "found nothing wrong, which proves nothing"),
                Some(Verdict::NoObjection) => {
                    (true, "found nothing else wrong, and has not settled what it objected to before")
                }
                Some(Verdict::Objections) if !left.is_empty() => (true, "has objections"),
                Some(Verdict::Undecided) => (false, "could not decide whether it is right"),
                // Nobody has to guess what it means. The whole report is there to be read.
                Some(Verdict::Objections) | None => (false, "has given no clear verdict"),
            };
            let place = if has_result { &mut all.reviewed } else { &mut all.unresolved };
            place.push(format!("{name} has looked at {which} ({of}) and {state}."));
            for found in found {
                let (place, is_told) = match found.state {
                    State::Open | State::Repair => (&mut all.disputed, false),
                    State::Inconclusive => (&mut all.unresolved, !is_done),
                    State::Examined | State::Resolved | State::Superseded => (&mut all.reviewed, true),
                };
                let about = format!("{name} about {which}:");
                if !is_told && place.iter().rev().find(|line| !line.starts_with(' ')) != Some(&about) {
                    place.push(about);
                }
                place.push(objection(found, false));
            }
        }
        all
    }

    /// Brings together everybody who helps with this question, or has. Nobody can if that is off and nobody ever has.
    pub(super) fn team(
        &self,
        connection: &Connection,
        mode: Mode,
        is_new: bool,
        (recorder, control): (&Arc<Recorder>, &Arc<Control>),
    ) -> Result<Option<Arc<Team>>, Refusal> {
        let (Some(services), Some(store), Some(open)) = (&self.services, &self.store, &self.open) else {
            return Ok(None);
        };
        let owned = recorder.owned();
        if !self.has_helpers(connection, mode) && (is_new || lock(store).helpers(owned.run)?.is_empty()) {
            return Ok(None);
        }
        let (services, payer) = (services.clone(), connection.payer.clone());
        let choice = self.used.as_ref().map(|(_, choice)| choice.clone());
        let connect = move || {
            let (payer, choice) = (payer.clone()?, choice.as_ref()?);
            payer.check().ok()?;
            Some(connect::connect(&services, payer, choice))
        };
        let live = self.paper.live;
        // Elsewhere people read what comes of it, and that comes with what the model does.
        let tell = move |sight: Option<&Sight>| live.iter().for_each(|live| live.set_helper(sight));
        let lead = Lead {
            consent: self.consent.clone(),
            store: store.clone(),
            owned,
            held: open.held(),
            recorder: recorder.clone(),
            control: control.clone(),
            clock: Arc::new(Instant::now),
            connect: Arc::new(connect),
            compute: self.compute.clone().filter(|_| super::programs::computes(connection, mode)),
            is_attended: true,
            tell: Arc::new(tell),
        };
        Team::new(lead).map(|team| Some(Arc::new(team)))
    }
}

fn objection(found: &Objection, is_whole: bool) -> String {
    let state = match found.state {
        State::Open => "open",
        State::Repair => "answered, and nobody has said whether that settles it",
        State::Examined => "repaired, as the reviewer says",
        State::Resolved => "withdrawn",
        State::Superseded => "about an earlier version",
        State::Inconclusive => "undecided",
    };
    let body = if is_whole { found.body.clone() } else { screen::start(&found.body) };
    // Whoever reads all of it also reads who has said that it is dealt with, and why.
    let who = if found.state == State::Repair { "The model" } else { "The reviewer" };
    let how = found.how.as_ref().filter(|_| is_whole).map(|how| format!("\n    {who}: {how}")).unwrap_or_default();
    format!("    Objection {}, {state}: {body}{how}", found.number)
}

/// Whoever works now, for somebody who asks while the question is being answered.
pub(super) fn now(team: &Team) -> String {
    let Some(sight) = team.sight() else {
        return "Nobody is helping right now. /agents shows everybody once this answer is finished.".into();
    };
    let seconds = Instant::now().saturating_duration_since(sight.since).as_secs();
    let mut text = format!(
        "{} {} · {} · {} s · {}",
        helper::title(sight.role),
        sight.number,
        sight.doing,
        seconds,
        screen::count(sight.requests.into(), "request")
    );
    if sight.tokens > 0 {
        text += &format!(" · {} tokens", screen::grouped(sight.tokens));
    }
    if !sight.task.trim().is_empty() {
        text += &format!("\nTask: {}", screen::start(&sight.task));
    }
    text + "\n/agents stop ends it, and the model goes on without it."
}

/// The question that somebody means who lists these.
pub(super) type Everybody = Vec<(Run, Helper)>;

impl Store {
    /// Everybody who has helped in a conversation, each with the question.
    pub(super) fn everybody(&self, conversation: &Saved) -> Result<Everybody, Refusal> {
        let mut all = Vec::new();
        for lead in self.helped(conversation)? {
            all.extend(self.helpers(lead.key)?.into_iter().map(|helper| (lead.clone(), helper)));
        }
        Ok(all)
    }
}
