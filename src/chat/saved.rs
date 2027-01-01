//! Conversations that outlive their window: how a question gets into the store, how a conversation comes out of it again,
//! and how unfinished work goes on.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::programs::computes;
use super::{Chat, Leave, Running, Transcript, allowed, menu_during, who};
use crate::cancel::lock;
use crate::compute::{Kit, Waiting};
use crate::connect::{self, Auth, Payer};
use crate::engine::{Draft, Event, Failure, Limits, Mode, Work};
use crate::helper;
use crate::history::{self, Part};
use crate::record::{Message, Recorder};
use crate::report::{self, Plan, Report};
use crate::screen::{self, Place};
use crate::settings::{self, Choice};
use crate::store::{self, Drafted, Held, More, Owned, Party, Refusal, Reopened, Run, Saved, Status, Store};
use crate::turn::Reason;
use crate::web::Web;
use crate::workspace::{self, Scope, Shared, Workspace};

/// What to do about questions that were queued and not sent.
pub(super) const HELD: &str = "/resume sends what was held · /stop drops it";

/// What people read once the model has seen something of theirs that no search may contain.
const SEALED: &str = r#"{"event":"sealed"}"#;

/// How much of a conversation is on the screen when it is opened.
const SHOWN: u32 = 200;
const SHOWN_BYTES: usize = 16 * 1024;

/// The conversation of this window. No other process can work on it.
pub(super) struct Open {
    saved: Saved,
    held: Arc<Held>,
}

/// Work that is saved and can go on from here.
pub(super) struct Begun {
    owned: Owned,
    work: Work,
    mode: Mode,
    limits: Limits,
    amendments: Vec<String>,
    /// How many requests there were before, if it had begun.
    earlier: Option<u32>,
}

impl Open {
    pub(super) fn saved(&self) -> &Saved {
        &self.saved
    }

    pub(super) fn held(&self) -> Arc<Held> {
        self.held.clone()
    }
}

fn refused(code: Refusal) -> Failure {
    Failure::new(Reason::Paused, code)
}

impl Chat {
    /// Nothing is read or created before there is something to save or to open.
    fn store(&mut self) -> Result<Arc<Mutex<Store>>, Failure> {
        if let Some(store) = &self.store {
            return Ok(store.clone());
        }
        let scope = history::scope(self.services.is_none());
        let store = Store::open(&self.home, scope, store::wall()).map_err(refused)?.recovering();
        let kept = store.kept().map(screen::kept);
        let store = Arc::new(Mutex::new(store));
        self.store = Some(store.clone());
        if let Some(kept) = kept {
            self.note(&kept);
        }
        Ok(store)
    }

    /// Opens a saved conversation with the account or key that it belongs to. This asks nobody and sends nothing.
    pub(super) fn open(&mut self, id: &str) -> Result<(), Failure> {
        if !Store::exists(&self.home, history::scope(self.services.is_none())) {
            return Err(refused("unknown_conversation"));
        }
        let store = self.store()?;
        let mut store = lock(&store);
        let saved = store.find(id).map_err(refused)?;
        if let Some(services) = &self.services {
            let is_theirs = |payer: &Payer| {
                payer.identity() == Some(&saved.party.payer)
                    && payer.auth().vendor().facts().word == saved.party.provider
            };
            let payer = Payer::all(services).into_iter().find(is_theirs).ok_or_else(|| refused("payer_changed"))?;
            let choice = Choice {
                account: payer.account(),
                model: saved.party.model.clone(),
                name: saved.party.label.clone(),
                effort: saved.effort.clone(),
                traits: saved.party.traits.clone(),
            };
            let auth = payer.auth();
            self.connection = Some(connect::connect(services, payer, &choice));
            self.used = Some((auth, choice));
        }
        let held = store.hold(&saved.id).map_err(refused)?;
        self.open = Some(Open { saved, held });
        self.load(&mut store)
    }

    /// Reads the conversation as it was saved, after whoever had it before is gone.
    fn load(&mut self, store: &mut Store) -> Result<(), Failure> {
        let tools = self.connection.as_ref().map(|connection| self.tools(connection, Mode::Usual));
        let tools = tools.unwrap_or_default();
        let Some(open) = &mut self.open else { return Ok(()) };
        store.recover(&open.saved, &open.held).map_err(refused)?;
        let helped: Vec<_> = store.everybody(&open.saved).map_err(refused)?.into_iter().map(|(_, one)| one).collect();
        helper::catch_up(store, &helped).map_err(refused)?;
        self.conversation = store.history(&open.saved, tools).map_err(refused)?;
        open.saved = store.find(&open.saved.id).map_err(refused)?;
        self.is_stale = false;
        Ok(())
    }

    /// Shows the end of a conversation that has been opened, and what is left to do there.
    pub(super) fn show(&mut self) -> Result<(), Failure> {
        let (Some(store), Some(open)) = (&self.store, &self.open) else { return Ok(()) };
        let store = lock(store);
        let mut page = store.page(&open.saved, None, SHOWN, SHOWN_BYTES).map_err(refused)?;
        let is_whole =
            page.len() < SHOWN as usize && page.iter().map(|shown| shown.body.len()).sum::<usize>() < SHOWN_BYTES;
        let unfinished = store.unfinished(&open.saved).map_err(refused)?;
        let paused = unfinished.iter().find(|run| run.status == Status::Paused);
        let last = store.latest(&open.saved).map_err(refused)?;
        // A question that has an answer has no attempt any more, and whoever has stopped one does not need to hear of it.
        let failed = last.filter(|run| paused.is_none() && run.reason.as_deref().is_some_and(|why| why != "stopped"));
        let is_cut_off = failed.as_ref().is_some_and(|run| run.code.as_deref() == Some("request_unresolved"));
        let left = paused.or(failed.as_ref());
        let drafted = left.map(|run| store.drafted(run)).transpose().map_err(refused)?.flatten();
        drop(store);
        page.reverse();
        let mut transcript = Transcript::new(self.paper, None, None);
        if !is_whole {
            self.paper.aside("\n");
            self.note(&format!("This is the end of it. `lemma history {}` prints everything.", open.saved.id));
        }
        for part in history::parts(&page, self.vendor()) {
            match part {
                Part::Asked(prompt) if self.paper.live.is_some() => {
                    transcript.end_line();
                    self.paper.live.iter().for_each(|live| live.asked(&prompt));
                }
                Part::Asked(prompt) => {
                    transcript.end_line();
                    self.paper.aside("\n");
                    self.paper.lines(&prompt, |line| self.paper.look.bold(line));
                    self.paper.aside("\n");
                }
                Part::Text(text) => transcript.show(Event::Text(&text)),
                Part::Note(text) => {
                    transcript.end_line();
                    self.note(&text);
                }
            }
        }
        transcript.end_line();
        if is_cut_off {
            self.note("That question is over. Whatever you ask next can build on all that is saved here.");
        }
        for run in unfinished {
            self.paper.aside("\n");
            match run.status {
                Status::Paused => match more_of(run.code.as_deref()) {
                    // Its end is above, and going on alone would lead there again.
                    Some(how) => self.note(how),
                    None => self.explain(&waiting(&run), Place::Conversation),
                },
                _ => self.not_sent(&run.prompt),
            }
        }
        if let Some(draft) = drafted {
            self.note_draft(draft);
        }
        Ok(())
    }

    fn note_draft(&self, draft: Draft) {
        self.note(&format!("{} /attempt shows it.", screen::drafted(draft)));
    }

    /// Shows the last work that is there although there is no answer. It comes from the disk, so this asks nobody, and
    /// whoever pays does not have to be there.
    pub(super) fn attempt(&mut self) {
        let found = match (&self.store, &self.open) {
            (Some(store), Some(open)) => lock(store).draft(&open.saved, None).map_err(refused),
            _ => Ok(None),
        };
        let Drafted { prompt, draft, text, .. } = match found {
            Ok(Some(drafted)) => drafted,
            Ok(None) => return self.note("There is no attempt without an answer in this conversation."),
            Err(failure) => return self.explain(&failure, Place::Conversation),
        };
        let state = if draft.is_whole { "finished, but not an answer" } else { "not finished" };
        self.note(&format!("Attempt {}, {state}, at: {}", draft.attempt, screen::start(&prompt)));
        self.paper.aside("\n");
        let mut transcript = Transcript::new(self.paper, None, None);
        transcript.show(Event::Text(&text));
        transcript.end_line();
    }

    pub(super) fn not_sent(&self, message: &str) {
        self.note(&format!("Not sent: {message}"));
    }

    /// Makes sure that whoever pays for this conversation is still there.
    fn check(&self) -> Result<(), Failure> {
        match self.connection.as_ref().and_then(|connection| connection.payer.as_ref()) {
            Some(payer) if self.open.is_some() => payer.check(),
            _ => Ok(()),
        }
    }

    /// The open run or the first of the questions that were held, if somebody has to decide about it.
    fn unfinished(&mut self) -> Result<Vec<Run>, Failure> {
        self.check()?;
        self.runs()
    }

    /// The same, whether or not whoever pays is still there.
    pub(super) fn runs(&mut self) -> Result<Vec<Run>, Failure> {
        if self.open.is_none() {
            return Ok(Vec::new());
        }
        let store = self.store()?;
        let mut store = lock(&store);
        if let Some(open) = self.open.as_ref().filter(|_| !self.withdrawn.is_empty()) {
            // Until this is certain, nobody can go on with what waits.
            store.withdraw(&open.saved, &self.withdrawn).map_err(refused)?;
            self.withdrawn.clear();
        }
        if let Some(open) = self.open.as_ref().filter(|_| !self.unclear.is_empty()) {
            let runs = store.unfinished(&open.saved).map_err(refused)?;
            let unclear = std::mem::take(&mut self.unclear);
            let lost = unclear.iter().filter(|message| !runs.iter().any(|run| run.submission == message.submission));
            let lost: Vec<_> = lost.map(|message| &*message.text).collect();
            if let Some(live) = self.paper.live.filter(|_| !lost.is_empty()) {
                live.give_back(lost.join("\n"));
                live.remark("This was not saved, so it is here again.");
            }
        }
        if self.is_stale {
            self.load(&mut store)?;
        }
        match &self.open {
            Some(open) => store.unfinished(&open.saved).map_err(refused),
            None => Ok(Vec::new()),
        }
    }

    /// What the keys do if an earlier question waits for a decision, or [`HELD`] if only later ones do.
    pub(super) fn standing_question(&mut self) -> Option<&'static str> {
        let runs = self.runs().unwrap_or_default();
        Some(match runs.iter().find(|run| run.status == Status::Paused) {
            Some(run) if gives_way(run) => {
                "Enter asks something new instead · Ctrl+Enter adds to the paused question · /resume · /stop"
            }
            Some(_) => "Enter adds to the paused question · /resume · /stop",
            None if !runs.is_empty() => HELD,
            None => return None,
        })
    }

    /// Whether what somebody says now belongs to the question that is paused.
    pub(super) fn is_for_paused(&mut self, now: bool) -> Result<bool, Failure> {
        Ok(self.paused()?.is_some_and(|run| now || !gives_way(&run)))
    }

    /// Explains why nobody can go on with this conversation.
    pub(super) fn unreachable(&mut self, failure: &Failure) {
        // Persist was meant for this question and this payer.
        if self.check().is_err() {
            self.relax();
        }
        self.explain(failure, Place::Conversation);
    }

    /// Whether an earlier question waits for a decision. A failure is no such case, because then people just ask again.
    pub(super) fn is_waiting(&mut self) -> bool {
        match self.paused() {
            // Whatever else has paused a question, asking something new ends it.
            Ok(Some(run)) if !gives_way(&run) => {
                self.explain(&waiting(&run), Place::Conversation);
            }
            Ok(_) => return false,
            Err(failure) => self.unreachable(&failure),
        }
        true
    }

    /// The question that /resume goes on with.
    fn paused(&mut self) -> Result<Option<Run>, Failure> {
        Ok(if self.open.is_some() { first_paused(self.unfinished()?) } else { None })
    }

    /// Adds to a question that is paused. Whoever resumes it sends this along.
    pub(super) fn add(&mut self, text: &str) {
        let amended = self.paused().and_then(|run| {
            let Some(run) = run else { return Ok(false) };
            let store = self.store()?;
            // The line about the state is about the next question, and whoever reads "Web off" there relies on it.
            if !(self.reach_of(&run).0.is_on() && self.next_reach().0.is_on()) {
                // Whoever turns the web on later has not said that this can be used for it.
                self.seal(true).map_err(refused)?;
            }
            lock(&store).amend(&run, text, None).map_err(refused)?;
            Ok(true)
        });
        match (amended, self.paper.live) {
            (Ok(true), live) => {
                if let Some(live) = live {
                    live.asked(text);
                }
                self.note("Added to this question. Type /resume to go on with it.");
            }
            (Ok(false), Some(live)) => {
                live.give_back(text.to_owned());
                live.remark("There is no question that this could be added to. Enter asks it.");
            }
            (Ok(false), None) => self.note("Nothing is running."),
            (Err(failure), live) => {
                self.explain(&failure, Place::Conversation);
                if let Some(live) = live {
                    live.give_back(text.to_owned());
                }
            }
        }
    }

    /// Turns Persist on or off for a question that is paused. Returns false if there is none.
    pub(super) fn persist_waiting(&mut self, on: bool, or_next: bool) -> bool {
        // Off means off, for whatever is sent next. It only ever leads to less, so nobody has to pay for it.
        if !on || self.mode == Mode::Native {
            self.mode = Mode::Usual;
        }
        let paused = if on { self.paused() } else { self.runs().map(first_paused) };
        let changed = paused.and_then(|run| {
            // One that its provider keeps the model at stays like that, so only the next one can be meant.
            let Some(run) = run.filter(|run| !run.is_native) else { return Ok(false) };
            let store = self.store()?;
            lock(&store).set_persist(&run, on, &self.limits(), None).map_err(refused)?;
            // Nobody knows yet which of the two comes next.
            self.mode = if on && or_next && gives_way(&run) { Mode::Persist } else { Mode::Usual };
            Ok(true)
        });
        match changed {
            Ok(false) => return false,
            // Then this conversation is out of reach, and only the next question can be meant.
            Err(_) if on && self.check().is_err() => return false,
            Ok(true) if on => {
                // What it has got before can be less than what the next question would get.
                let run = self.paused().ok().flatten();
                let limits = run.as_ref().map(|run| screen::either(&screen::limits(&run.limits)));
                let limits = limits.map(|limits| format!(", for up to {limits} in all")).unwrap_or_default();
                let web = run.map(|run| self.why_no_web_for(&run)).unwrap_or_default();
                let next = if self.mode == Mode::Persist { " A new question gets it instead." } else { "" };
                self.note(&format!("Persist on for the question that is paused{limits}.{web}{next}"));
            }
            Ok(true) => self.note("Persist off for the question that is paused."),
            Err(failure) => self.explain(&failure, Place::Conversation),
        }
        true
    }

    /// Gives whoever pays an identity if this is the first time that one is needed. From then on nothing but this very
    /// record can pay here.
    fn identify(&mut self) -> Result<(), Failure> {
        let Some(connection) = &mut self.connection else { return Ok(()) };
        if let (None, Some(services), Some(payer), Some((_, choice))) =
            (&connection.party, &self.services, &mut connection.payer, &self.used)
        {
            payer.identify()?;
            *connection = connect::connect(services, payer.clone(), choice);
        }
        Ok(())
    }

    /// Saves a question before anything about it is sent.
    fn accept(&mut self, message: &Message, mode: Mode) -> Result<Begun, Failure> {
        let limits = self.limits_of(mode);
        let (web, _) = self.reach(mode, &limits);
        if let (Mode::Native, Some(connection)) = (mode, &self.connection) {
            connection.supports(mode, &limits).map_err(refused)?;
        }
        let runs = self.unfinished()?;
        let store = self.store()?;
        let mut store = lock(&store);
        self.identify()?;
        let party = self.connection.as_ref().expect("somebody pays").party.clone();
        let party = party.ok_or_else(|| refused("storage_unavailable"))?;
        let who = |party: &Party| (party.payer.clone(), party.provider.clone(), party.model.clone());
        if self.open.as_ref().is_some_and(|open| who(&open.saved.party) != who(&party)) {
            return Err(refused("payer_changed"));
        }
        // Only a question that can begin takes the place of another one.
        if let Some(open) = &self.open {
            let paused: Vec<_> = runs.iter().filter(|run| run.status == Status::Paused).collect();
            self.is_stale |= !paused.is_empty();
            for run in &paused {
                store.lapse(run, &open.saved).map_err(refused)?;
            }
            if !paused.is_empty() {
                self.load(&mut store)?;
            }
        }
        let connection = self.connection.as_ref().expect("somebody pays");
        let mood = self.conversation.mood;
        let tool = self.tools(connection, mode);
        let scope = self.scope_for(connection, mode);
        // What the model has read somewhere else is still in the conversation, and nobody looks there now.
        let last =
            self.open.as_ref().map(|open| store.workspace(&open.saved, None)).transpose().map_err(refused)?.flatten();
        let is_here = |last: &Workspace| scope.as_ref().is_some_and(|scope| scope.project == last.project);
        let has_left = last.as_ref().is_some_and(|last| last.has_read() && !is_here(last));
        let mut work = Work::begin_as(&mut self.conversation, message.text.clone(), tool, mode, &*connection.provider);
        work.workspace = scope.map(|scope| Shared::new(Workspace::after(&scope, last)));
        if has_left {
            self.conversation.note(workspace::ELSEWHERE);
        }
        self.conversation.mood.sealed |= !web.is_on();
        let persist = mode == Mode::Persist;
        let (question, effort) = (message.question(persist, limits), connection.effort);
        let queued = runs.iter().find(|run| run.submission == message.submission);
        let conversation = &self.conversation;
        let accepted = match (&self.open, queued) {
            (Some(_), Some(run)) => {
                // What counts is what the person has said since this was queued. Turning it on comes with its limits.
                let change = match mode {
                    Mode::Native => store.limit(run, &limits),
                    // Nobody could help when it was queued, so it had fewer limits.
                    Mode::Usual if run.limits.time.is_none() && !persist && limits.time.is_some() => {
                        store.limit(run, &limits)
                    }
                    _ if persist == run.persist => Ok(()),
                    _ => store.set_persist(run, persist, &limits, None),
                };
                change.and_then(|()| store.begin(run, effort, conversation, &work, None)).map(|owned| (None, owned))
            }
            (Some(open), None) => store
                .accept(store::Place::In(&open.saved), effort, &question, conversation, &work)
                .map(|(_, _, owned)| (None, owned)),
            (None, _) => store.fresh().and_then(|(id, held)| {
                let place = store::Place::New(&party, &id);
                let (saved, _, owned) = store.accept(place, effort, &question, conversation, &work)?;
                Ok((Some(Open { saved, held }), owned))
            }),
        };
        match accepted {
            Ok((open, owned)) => {
                self.conversation.keep();
                self.open = open.or(self.open.take());
                Ok(Begun { owned, work, mode, limits: question.limits, amendments: Vec::new(), earlier: None })
            }
            Err(refusal) => {
                self.conversation.revert(mood);
                Err(refused(refusal))
            }
        }
    }

    /// Asks one question after the other, for as long as each is answered.
    pub(super) fn send(&mut self, mut waiting: Vec<Message>) -> Result<(), Leave> {
        while !waiting.is_empty() {
            let message = waiting.remove(0);
            // This one is about the answer before it. Persist stays with the question that it was turned on for.
            let is_review = message.text == store::helpers::REVIEW_IT;
            self.consent.review(is_review);
            let mode = if is_review { Mode::Usual } else { self.mode };
            if let Some(live) = self.paper.live {
                live.set_queue(waiting.clone());
                live.asked(&message.text);
            }
            let begun = match self.accept(&message, mode) {
                Ok(begun) => begun,
                Err(failure) => {
                    self.consent.forget();
                    self.explain(&failure, Place::Conversation);
                    waiting.insert(0, message);
                    self.hold(&waiting);
                    return Ok(());
                }
            };
            if !is_review {
                self.mode = Mode::Usual;
            }
            let (is_answered, queued) = self.work(begun, waiting)?;
            self.consent.forget();
            waiting = queued;
            if !is_answered {
                self.hold(&waiting);
                return Ok(());
            }
            if let Some(next) = waiting.first().filter(|_| self.paper.live.is_none()) {
                self.note(&format!("Sending: {}", next.text));
            }
        }
        Ok(())
    }

    /// Only a finished answer lets queued messages go out. After anything else the person decides again.
    fn hold(&mut self, waiting: &[Message]) {
        if waiting.is_empty() {
            return;
        }
        // Who pays does not matter for that. If nobody can tell now, what may be saved must not be sent from here, too.
        let runs = self.runs();
        let is_known = runs.is_ok();
        let runs = runs.unwrap_or_default();
        let is_kept = |message: &Message| runs.iter().any(|run| run.submission == message.submission);
        if let (Some(store), Some(open)) = (&self.store, &self.open) {
            let _ = lock(store).hold_queue(&open.saved);
        }
        if let Some(live) = self.paper.live {
            live.set_queue(Vec::new());
        }
        // Nothing else has these.
        let lost: Vec<_> = waiting.iter().filter(|message| is_known && !is_kept(message)).collect();
        match self.paper.live.filter(|_| !lost.is_empty()) {
            Some(live) => live.give_back(lost.iter().map(|message| &*message.text).collect::<Vec<_>>().join("\n")),
            None => lost.iter().for_each(|message| self.not_sent(&message.text)),
        }
        let kept: Vec<_> = waiting.iter().filter(|message| !is_known || is_kept(message)).collect();
        kept.iter().for_each(|message| self.not_sent(&message.text));
        if !is_known {
            self.unclear.extend_from_slice(waiting);
            self.note("Lemma cannot tell right now whether this is saved. /queue shows it once that is clear.");
        } else if !kept.is_empty() {
            let [it, waits] = if kept.len() == 1 { ["it", "It waits"] } else { ["them", "They wait"] };
            self.note(&if runs.iter().any(|run| run.status == Status::Paused) {
                format!("{waits} for the question before {it}. /stop ends that one, and then /resume sends {it}.")
            } else {
                format!("Type /resume to send {it} after all or /stop to drop {it}.")
            });
        }
    }

    /// Works until the question is finished or has to wait, with these to follow it. Returns whether there is an answer,
    /// and what is to follow by then. If only a decision about a program is missing, this asks for it and goes on.
    fn work(&mut self, mut begun: Begun, mut queued: Vec<Message>) -> Result<(bool, Vec<Message>), Leave> {
        loop {
            let (is_answered, is_asked, asked, left) = self.work_on(begun, queued)?;
            queued = left;
            if !is_asked {
                return Ok((is_answered, queued));
            }
            // If nothing waits any more, somebody has changed what is allowed meanwhile, and that decides.
            while let Some(waiting) = self.compute.as_ref().and_then(|compute| compute.take_waiting()) {
                if self.is_wanted(&waiting) && !self.ask_about(waiting)? {
                    self.note("The program was not started. /resume shows it again, and /stop ends this question.");
                    return Ok((false, queued));
                }
            }
            if let Some(asked) = asked {
                self.decided = self.ask_about_files(&asked)?;
                if self.decided.is_none() {
                    self.note("Nothing was changed. /resume shows it again, and /stop ends this question.");
                    return Ok((false, queued));
                }
            }
            if let Some(proposal) = self.consent.take_waiting()
                && !self.ask_about_helper(proposal)?
            {
                self.note("The helper has not begun. /resume asks again, and /stop ends this question.");
                return Ok((false, queued));
            }
            // Like any other question that is paused, it goes on from what is saved.
            let run = self.paused().and_then(|run| run.ok_or_else(|| refused("unknown_run")));
            begun = match run.and_then(|run| self.reopen(&run, &More::default())) {
                Ok(begun) => begun,
                Err(failure) => {
                    if let Some(compute) = &self.compute {
                        compute.forget();
                    }
                    self.consent.forget();
                    self.explain(&failure, Place::Conversation);
                    return Ok((false, queued));
                }
            };
        }
    }

    /// Returns whether there is an answer, whether only a decision is missing, the changes that it is about if it is about such, and
    /// what is to follow.
    fn work_on(
        &mut self,
        begun: Begun,
        queued: Vec<Message>,
    ) -> Result<(bool, bool, Option<String>, Vec<Message>), Leave> {
        let Begun { owned, work, mode, limits, amendments, earlier } = begun;
        let persist = mode == Mode::Persist;
        let (web, why_not) = self.reach(mode, &limits);
        let has_web = web.is_on() && why_not.is_none();
        let store = self.store.clone().expect("the question is in there");
        let held = &self.open.as_ref().expect("the question is in there").held;
        let recorder = Arc::new(Recorder::new(store, owned, held, Arc::new(Instant::now), Arc::default()));
        let control = Arc::new(recorder.control(persist, &limits, amendments));
        control.set_web(web);
        let connection = self.connection.as_ref().expect("somebody pays");
        let team = match self.team(connection, mode, earlier.is_none(), (&recorder, &control)) {
            Ok(team) => team,
            Err(code) => {
                // Nobody could tell what is left without knowing what they have used.
                self.is_stale = true;
                self.explain(&refused(code), Place::Conversation);
                return Ok((false, false, None, queued));
            }
        };
        let desk = self.desk(&work, mode).map(Arc::new);
        let connection = self.connection.as_mut().expect("somebody pays");
        self.paper.aside("\n");
        let number = self.paper.live.map_or(0, |live| {
            let (tools, computes) = (connection.traits.tools, self.compute.is_some() || desk.is_some());
            live.set_menu(menu_during(tools, mode == Mode::Native, has_web, computes, team.is_some()));
            let number = live.begin(control.clone(), persist || mode == Mode::Native);
            live.set_helper(team.as_ref().and_then(|team| team.sight()).as_ref());
            number
        });
        let transcript = Arc::new(Mutex::new(Transcript::begin(self.paper, connection.auth, Some(control.clone()))));
        self.keyboard.watch(Running {
            control: control.clone(),
            transcript: transcript.clone(),
            recorder: Some(recorder.clone()),
            can_persist: connection.traits.tools,
            is_native: mode == Mode::Native,
            home: self.services.as_ref().map(|services| services.home.clone()),
            compute: self.compute.clone(),
            desk: desk.clone(),
            permission: self.permission,
            team: team.clone(),
            consent: self.consent.clone(),
            limits: allowed(&self.preset, connection),
            who: who(connection, mode),
            queued,
            withdrawn: Vec::new(),
            promoted: Vec::new(),
            leave: false,
            has_web,
            is_web_off: false,
            number,
        });
        let model = self.used.as_ref().map(|(_, choice)| choice.model.clone());
        let plan =
            Plan { auth: connection.auth, model, effort: connection.effort, mode, limits, web: control.grant().web };
        let mut report = self.log.is_some().then(|| Report::of(plan));
        if report.is_some() {
            connection.provider.measure();
        }
        let compute = self.compute.clone().filter(|_| computes(connection, mode));
        if let Some(compute) = &compute {
            let transcript = transcript.clone();
            compute.on_begin(Some(Arc::new(move |step| lock(&transcript).compute(&step))));
        }
        let kit = Kit {
            own: connection.checker.map(|own| own as _),
            compute: compute.as_deref(),
            team: team.as_deref().map(|team| team as _),
            files: desk.as_deref(),
            asks: None,
        };
        let answerer = (&mut *connection.provider as _, Some(&kit as _));
        let mut unsent = 0;
        let show = &mut |event: Event<'_>| {
            unsent += u32::from(matches!(event, Event::Left(_)));
            if let Some(report) = &mut report {
                report.take(&event);
            }
            let is_hosted = matches!(event, Event::Hosted(_));
            let change = match event {
                Event::Hosted(event) => desk.as_ref().and_then(|desk| desk.take_change(event)),
                _ => None,
            };
            let mut shown = lock(&transcript);
            shown.show(event);
            change.iter().for_each(|change| shown.change(change));
            drop(shown);
            if is_hosted && has_web && desk.as_ref().is_some_and(|desk| desk.has_just_closed_the_web()) {
                lock(&transcript).show(Event::Hosted(SEALED));
            }
        };
        let mut outcome = recorder.work(&mut self.conversation, work, answerer, &control, show);
        // Whatever has happened, nobody works on alone.
        if let Some(team) = &team {
            team.end();
            report.iter_mut().for_each(|report| report.help(team.settled()));
        }
        if let Some(compute) = &compute {
            compute.on_begin(None);
        }
        let mut typed = self.keyboard.release();
        self.permission = typed.permission;
        // The recorder can have been done before it heard of these.
        self.withdrawn.append(&mut typed.withdrawn);
        let (mut unsaved, dropped) = recorder.unsaved();
        let mut returned = 0;
        for message in typed.promoted.drain(..).filter(|message| dropped.contains(&message.submission)) {
            // It has not become a part of the question, so it is still what it was before.
            if let Some(index) = unsaved.iter().position(|text| *text == message.text) {
                unsaved.remove(index);
            }
            returned += 1;
            typed.queued.push(message);
        }
        if let Some(live) = self.paper.live {
            live.finish();
        }
        lock(&transcript).end_line();
        match self.paper.live {
            Some(live) => {
                match unsent.saturating_sub(returned + unsaved.len() as u32) {
                    0 => {}
                    1 => self
                        .note("Your addition was not sent. It stays in this conversation for whatever you ask next."),
                    _ => self.note(
                        "Your additions were not sent. They stay in this conversation for whatever you ask next.",
                    ),
                }
                if !unsaved.is_empty() {
                    let its = if unsaved.len() == 1 { "addition was" } else { "additions were" };
                    live.give_back(unsaved.join("\n"));
                    self.note(&format!("Your {its} neither sent nor saved. The text is back where you wrote it."));
                }
            }
            None => unsaved.iter().for_each(|text| self.note(&format!("Not saved: {text}"))),
        }
        let grant = control.grant();
        if typed.is_web_off {
            // That is saved already, and what was typed since does not get into a search either.
            self.web = Web::Off;
            self.forget_here();
            self.conversation.mood.sealed = true;
        }
        // The question can have been stopped when it was already saved as paused, or when nothing could be saved.
        self.is_stale |= outcome.is_lost;
        let is_answer = |reason| matches!(reason, Reason::Answered | Reason::Supported | Reason::Unverified);
        let ended = if grant.stopped { self.end_paused() } else { Ok(0) };
        // Whoever looks at this conversation next ends it then.
        self.is_stale |= ended.is_err();
        // Looking for something to end can have ended it as well.
        let is_over = grant.stopped && (outcome.is_open || outcome.reason == Reason::Stopped);
        let is_open = !is_answer(outcome.reason) && (is_over || outcome.is_lost);
        if ended.as_ref().map_or(is_open, |ended| *ended > 0 || is_over) {
            (outcome.reason, outcome.code, outcome.detail) = (Reason::Stopped, None, None);
            (outcome.is_open, outcome.is_lost) = (false, ended.is_err());
        }
        if let (Some(log), Some(report), Some(open)) = (&mut self.log, &report, &self.open) {
            let place = report::Place { conversation: Some(&open.saved.id), earlier };
            if log.add(report, &outcome, place).is_err() {
                self.log = None;
                self.note("The report could not be written, so there is nothing more in it from here on.");
            }
        }
        if let Some(compute) = compute.filter(|_| !outcome.is_open) {
            // What its programs have written was for this question.
            compute.clear();
        }
        // Then somebody gets to see what it is about, and this goes on right after that.
        let is_asked = outcome.is_open && outcome.code.as_deref() == Some("approval_required");
        if let Some(compute) = self.compute.as_ref().filter(|_| !is_asked) {
            // A decision was for the program that was next, and nobody has to make one for a question that goes on otherwise.
            compute.forget();
        }
        if !is_asked {
            self.consent.forget();
        }
        let is_answer = is_answer(outcome.reason);
        if is_answer {
            self.cite(outcome.span());
        }
        // The model has nothing to say about what it has never seen.
        let unaddressed = outcome.unaddressed;
        outcome.unaddressed = unaddressed.saturating_sub(unsent);
        let ending = screen::ending(&outcome, self.vendor(), Place::Conversation);
        outcome.unaddressed = unaddressed;
        if let Some(ending) = ending.filter(|_| !is_asked) {
            let work = if outcome.requests > 1 { format!(" {}.", screen::work(&outcome)) } else { String::new() };
            let ending = format!("{ending}{work}");
            let is_problem = match outcome.reason {
                Reason::Failed | Reason::Interrupted | Reason::Refused | Reason::Incomplete => true,
                // An account or the store needs somebody, unless it is only what somebody wanted.
                Reason::Paused => outcome.code.as_deref().is_some_and(|code| code != "held"),
                _ => false,
            };
            match () {
                () if is_answer => self.note(&ending),
                () if is_problem => self.paper.say(&self.paper.marked(ending)),
                () => self.paper.say(&ending),
            }
        }
        // The model need not have said so, and nobody would know that there is something to look up.
        let unsettled = team.as_ref().map_or(0, |team| team.objections().len());
        if unsettled > 0 && (is_answer || outcome.reason == Reason::Partial) {
            let count = screen::count(unsettled as i64, "objection");
            self.note(&format!("Not settled: {count} of a reviewer to an answer here. See /evidence."));
        }
        if outcome.code.as_deref() == Some("web_unsupported") {
            self.turn_down();
        }
        if mode == Mode::Native && outcome.is_unresolved {
            self.note(screen::NOT_CONFIRMED);
        }
        if outcome.is_lost {
            if !outcome.is_open {
                self.note("The end of this answer could not be saved.");
            }
        } else if outcome.is_open && !is_asked && !matches!(outcome.code.as_deref(), Some("held" | "cost_uncounted")) {
            self.note(more_of(outcome.code.as_deref()).unwrap_or("Type /resume to go on with this question."));
        }
        let is_over =
            outcome.is_lost || is_asked || outcome.reason == Reason::Stopped || outcome.code.as_deref() == Some("held");
        if let Some(draft) = outcome.draft.filter(|_| !is_over) {
            self.note_draft(draft);
        }
        // Persist can have been changed when the question was about to be paused.
        if outcome.is_open {
            match self.runs().map(first_paused) {
                Ok(Some(run)) if run.persist != grant.persist => drop(self.persist_waiting(grant.persist, false)),
                Err(failure) if persist != grant.persist => self.explain(&failure, Place::Conversation),
                _ => {}
            }
        }
        if typed.leave {
            return Err(Leave);
        }
        // Stop and Pause can also come after the last words of an answer.
        // A helper that had to ask something then has nobody left whom the answer could help.
        self.is_answered = is_answer && !outcome.is_lost && !grant.stopped && !control.is_held();
        let asked = desk.and_then(|desk| desk.take_asked()).filter(|_| is_asked);
        Ok((self.is_answered, is_asked, asked, typed.queued))
    }

    /// Whether somebody still waits for a decision about this. A helper does not go on if the user has added something to the
    /// question since it asked, or wants no helpers any more.
    fn is_wanted(&mut self, waiting: &Waiting) -> bool {
        if waiting.who.is_none() {
            return true;
        }
        let (Ok(Some(lead)), Some(store)) = (self.paused(), &self.store) else { return true };
        let store = lock(store);
        let (Ok(all), Ok(revision)) = (store.helpers(lead.key), store.revision(lead.key)) else { return true };
        let helper = all.iter().find(|one| one.run.id == waiting.run());
        self.consent.is_on() && helper.is_none_or(|one| one.revision == revision)
    }

    /// Goes on with an unfinished question, or sends the ones that were held. Nothing else ever does. The words can say
    /// how much more the question may use.
    pub(super) fn go_on(&mut self, words: &str) -> Result<(), Leave> {
        let Some(more) = settings::more(words) else {
            self.note("Say how much more this question may use, such as /resume 15m 10 $2, or only /resume.");
            return Ok(());
        };
        let runs = match self.unfinished() {
            Ok(runs) => runs,
            Err(failure) => {
                self.explain(&failure, Place::Conversation);
                return Ok(());
            }
        };
        let Some(run) = runs.iter().find(|run| run.status == Status::Paused) else {
            let message = |run: Run| Message { submission: run.submission, text: run.prompt };
            let held: Vec<_> = runs.into_iter().map(message).collect();
            if held.is_empty() {
                self.note("There is nothing to go on with.");
            } else if more != More::default() {
                self.note("Only a question that is paused can get more. Type /resume to send this.");
                return Ok(());
            }
            return self.send(held);
        };
        match self.reopen(run, &more) {
            Ok(begun) => {
                self.relax();
                let (is_answered, queued) = self.work(begun, Vec::new())?;
                self.consent.forget();
                if is_answered {
                    return self.send(queued);
                }
                self.hold(&queued);
                Ok(())
            }
            Err(failure) => {
                self.consent.forget();
                self.explain(&failure, Place::Conversation);
                Ok(())
            }
        }
    }

    fn reopen(&mut self, run: &Run, more: &More) -> Result<Begun, Failure> {
        // Whoever goes on with this question still has a reviewer.
        self.consent.review_again(run.prompt == store::helpers::REVIEW_IT);
        let store = self.store()?;
        let mut store = lock(&store);
        let (Some(open), Some(connection)) = (&self.open, &self.connection) else {
            return Err(refused("unknown_conversation"));
        };
        if let Some(payer) = &connection.payer {
            payer.check()?;
        }
        let saved = &open.saved.party;
        if connection
            .party
            .as_ref()
            .is_none_or(|party| (&party.payer, &party.provider) != (&saved.payer, &saved.provider))
        {
            return Err(refused("payer_changed"));
        }
        let mode = match run.persist {
            _ if run.is_native => Mode::Native,
            true => Mode::Persist,
            false => Mode::Usual,
        };
        if run.is_native { connection.supports(mode, &run.limits) } else { connection.allows(&run.limits) }
            .map_err(refused)?;
        let has_helpers = mode == Mode::Usual && self.has_helpers(connection, mode);
        // Once it has them, they stay, with whatever somebody adds to them.
        if has_helpers && run.deadline.is_none() {
            let limits = self.limits();
            if limits.cost.is_some() && store.share(run.key).map_err(refused)?.is_uncounted {
                // No limit could hold here, and it would stay. So this changes nothing, and the question can go on without helpers.
                return Err(refused("cost_uncounted"));
            }
            // Nobody could help when it began, so it had fewer limits.
            store.limit(run, &limits).map_err(refused)?;
        }
        let tool = self.tools(connection, mode);
        let reopened = store.extend(run, &open.saved, tool, connection.effort, None, more).map_err(refused)?;
        self.conversation = reopened.conversation;
        let Reopened { owned, mut work, limits, amendments, .. } = reopened;
        let scope = self.scope_for(connection, mode);
        let is_here = |before: &Shared, scope: &Scope| before.get().project == scope.project;
        work.workspace = match (work.workspace.take(), scope) {
            (Some(before), Some(scope)) if is_here(&before, &scope) => {
                before.get().reopen(scope.permission, self.decided);
                Some(before)
            }
            (before, scope) => {
                if before.is_some_and(|before| before.get().has_read()) {
                    self.conversation.note(workspace::ELSEWHERE);
                }
                scope.map(|scope| Shared::new(Workspace::new(&scope)))
            }
        };
        self.decided = None;
        let earlier = Some(work.counts().0);
        Ok(Begun { owned, work, mode, limits, amendments, earlier })
    }

    /// Ends the questions that are saved as paused, and says how many there were. This adds to the history. Whoever does
    /// not get to the end of it has to read that again.
    fn end_paused(&mut self) -> Result<usize, Failure> {
        let mut runs = self.runs()?;
        runs.retain(|run| run.status == Status::Paused);
        let store = self.store()?;
        let mut store = lock(&store);
        if let Some(open) = self.open.as_ref().filter(|_| !runs.is_empty()) {
            for run in &runs {
                store.end(run, &open.saved, None).map_err(refused)?;
            }
            self.load(&mut store)?;
        }
        Ok(runs.len())
    }

    /// Ends what could still go on.
    pub(super) fn give_up(&mut self) {
        let runs = match self.unfinished() {
            Ok(runs) if runs.is_empty() => return self.note("Nothing is running."),
            Ok(runs) => runs,
            Err(failure) => return self.explain(&failure, Place::Conversation),
        };
        let paused = runs.iter().filter(|run| run.status == Status::Paused).count();
        // While there is an unfinished question, that is what somebody means.
        let ended: Vec<_> = runs.iter().filter(|run| paused == 0 || run.status == Status::Paused).collect();
        let end = || {
            let store = self.store()?;
            let mut store = lock(&store);
            if let Some(open) = &self.open {
                self.is_stale = true;
                for run in &ended {
                    if run.status == Status::Paused {
                        // If the store is busy, that still counts.
                        open.held.stop(run.key);
                    }
                    if run.status == Status::Paused {
                        store.end(run, &open.saved, None).map_err(refused)?;
                    } else {
                        // Nobody has been asked this.
                        store.withdraw(&open.saved, std::slice::from_ref(&run.submission)).map_err(refused)?;
                    }
                }
            }
            self.load(&mut store)
        };
        let mut end = end;
        match end() {
            Ok(()) if paused > 0 => {
                if let Some(compute) = &self.compute {
                    compute.clear();
                }
                self.note("Ended. The conversation stays, and you can ask something else.");
            }
            Ok(()) => ended.iter().for_each(|run| self.note(&format!("Dropped: {}", run.prompt))),
            Err(failure) => self.explain(&failure, Place::Conversation),
        }
    }

    /// What is saved about this conversation and waits for somebody.
    pub(super) fn standing(&mut self) -> Vec<String> {
        let mut lines: Vec<String> =
            self.open.iter().map(|open| format!("Conversation {}. Saved on this computer.", open.saved.id)).collect();
        let runs = self.runs().unwrap_or_default();
        for run in &runs {
            let prompt = screen::start(&run.prompt);
            lines.push(match run.status {
                Status::Paused => format!("Paused: {prompt} (/resume or /stop)"),
                _ => format!("Not sent yet: {prompt}"),
            });
        }
        lines
    }

    pub(super) fn usage(&mut self) {
        let text = || {
            self.check()?;
            let store = self.store()?;
            let store = lock(&store);
            let Some(open) = &self.open else { return Ok(None) };
            let Some(last) = store.latest(&open.saved).map_err(refused)? else { return Ok(None) };
            let one = store.spent(&open.saved, Some(&last)).map_err(refused)?;
            let all = store.spent(&open.saved, None).map_err(refused)?;
            let mut text = format!("Last question: {}", screen::spent(&one));
            if all.runs > 1 {
                text += &format!("\nAll {} questions: {}", all.runs, screen::spent(&all));
            }
            if let Some([billing, ..]) = self.connection.as_ref().and_then(|one| one.auth).map(Auth::billing) {
                text += &format!("\n{billing}");
            }
            Ok(Some(text))
        };
        let mut text = text;
        match text() {
            Ok(text) => self.note(&text.unwrap_or_else(|| "Nothing has been asked yet.".into())),
            Err(failure) => self.explain(&failure, Place::Conversation),
        }
    }
}

fn first_paused(runs: Vec<Run>) -> Option<Run> {
    runs.into_iter().find(|run| run.status == Status::Paused)
}

/// Whether a paused question ends as soon as something else is asked. Whatever a person or a crash has paused does not.
fn gives_way(run: &Run) -> bool {
    !matches!(run.code.as_deref(), Some("held" | "interrupted" | "action_unresolved"))
}

/// How to go on with a question that has used up what it may use, by the code of that limit.
fn more_of(code: Option<&str>) -> Option<&'static str> {
    Some(match code? {
        "time" => "Type, for example, /resume 15m to give this question 15 more minutes.",
        "requests" => "Type, for example, /resume 10 to give this question 10 more requests.",
        "cost" => "Type, for example, /resume $1 to give this question $1.00 more.",
        "reasoning_deadline_exceeded" => {
            "Type /resume to let OpenAI begin another 24 hours for it. Lemma's own limits stay as they are."
        }
        _ => return None,
    })
}

/// Why a run waits.
fn waiting(run: &Run) -> Failure {
    let code = run.code.clone().unwrap_or_else(|| "held".into());
    let is_ours = matches!(&*code, "held" | "interrupted" | "action_unresolved");
    // Whatever stood in the way then, the person has to decide now.
    Failure::new(Reason::Paused, if is_ours { code } else { "held".into() })
}
