//! Decides what a run may do next.
//!
//! Every provider request, check and further attempt is admitted here. The module performs no I/O. The
//! caller passes in the clock and the user's current controls with each step.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::web::Web;

/// What the user allows right now. Any of it can change while a run is active.
#[derive(Clone, Debug)]
pub struct Grant {
    pub stopped: bool,
    /// Nothing further may begin for now. What has begun comes to its end.
    pub paused: bool,
    pub persist: bool,
    /// Provider requests this run may send in total. Missing if nobody counts them.
    pub requests: Option<u32>,
    /// What all of them together may cost, in the unit of a [`Tariff`](crate::price::Tariff).
    pub cost: Option<i64>,
    pub deadline: Option<Instant>,
    /// Something was added to the question that no request contains yet.
    pub amended: bool,
    /// Nobody is there.
    pub alone: bool,
    /// Until then the run may go on even if nobody is there.
    pub consent: Option<Instant>,
    /// How far the model may look around in public.
    pub web: Web,
}

impl Grant {
    pub fn new(persist: bool, requests: impl Into<Option<u32>>, deadline: Option<Instant>) -> Self {
        let requests = requests.into();
        let (stopped, paused, amended, alone) = (false, false, false, false);
        let (cost, consent, web) = (None, None, Web::Off);
        Self { stopped, paused, persist, requests, cost, deadline, amended, alone, consent, web }
    }

    /// Why nothing may begin right now, if there is a reason for that.
    fn refuses(&self, now: Instant) -> Option<Next> {
        if self.stopped {
            Some(Next::Finish(Reason::Stopped))
        } else if self.paused {
            Some(Next::Hold(Hold::Resume))
        } else if self.alone && self.consent.is_none_or(|until| now >= until) {
            Some(Next::Hold(Hold::Consent))
        } else if self.deadline.is_some_and(|deadline| now >= deadline) {
            Some(Next::Finish(Reason::Limit(Bound::Time)))
        } else {
            None
        }
    }

    /// Whether nothing more may be sent once there have been so many requests.
    pub fn is_used_up(&self, requests: u32) -> bool {
        self.requests.is_some_and(|most| requests >= most)
    }

    /// Whether something that was admitted before may still begin.
    pub fn still_admits(&self, now: Instant) -> bool {
        self.refuses(now).is_none()
    }
}

/// So many replies in a row may bring nothing new. Then the model has to do without tools for one reply.
const IDLE_IN_A_ROW: u32 = 3;
/// A model that goes on like that all the same gets this far.
const IDLE_AT_MOST: u32 = 5;

/// What just happened.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    Submitted,
    /// The provider completed one response. `calls` says whether it asked for checks, and `is_idle` whether it has brought
    /// nothing new so far.
    Sampled {
        text: &'a str,
        calls: bool,
        report: Option<Report>,
        is_idle: bool,
    },
    /// The response only contained notes for later. They change nothing about what was said before.
    Noted {
        is_idle: bool,
    },
    /// The model could only have used words, and has not.
    Empty,
    /// Every check from that response has a recorded result.
    Checked,
}

/// A model's typed statement about its own attempt. It is a claim and never counts as evidence.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Report {
    Complete,
    /// There is a whole answer, and nothing here has checked it.
    Candidate,
    /// Something is settled, but not everything.
    Partial,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Send the next request of the current attempt.
    Sample,
    /// Run the checks the model asked for.
    Check,
    /// The objective is still open and one more attempt was admitted.
    Attempt,
    /// Not now. The same step can be asked for again later.
    Hold(Hold),
    Finish(Reason),
}

/// What a run waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Somebody paused it.
    Resume,
    /// Nobody is there, and nobody has agreed that it goes on alone.
    Consent,
}

/// What would come next, before anybody has admitted it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Want {
    #[default]
    Sample,
    Check,
    /// Another attempt, or else the end that the last one deserves.
    Attempt(Reason),
    Finish(Reason),
}

/// Which limit ended a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Time,
    Requests,
    Cost,
}

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Answered,
    /// The answer cites evidence that a check accepted.
    Supported,
    /// There is an answer that nothing here has confirmed: the latest check rejected something, or the model says itself
    /// that nobody has checked it.
    Unverified,
    /// A part of the question is settled, and the rest is still open.
    Partial,
    /// Going on needs something the run cannot supply.
    Blocked,
    Stopped,
    Limit(Bound),
    /// The model declined.
    Refused,
    /// The provider ended the reply early, for example at its output limit.
    Incomplete,
    /// The connection ended before the provider confirmed the reply.
    Interrupted,
    /// The account needs attention before work can go on.
    Paused,
    Failed,
}

/// Replies that bring nothing new. A note is for later and settles nothing, and neither does a call that nobody can carry
/// out or that tells what was known before. A model could go on like that until every limit is reached. Only work begins
/// the count again: a check that ran, or words that are more than a remark about a note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Idle {
    /// How many there were in a row, up to the last reply.
    pub in_a_row: u32,
    pub most_in_a_row: u32,
    /// How many replies only contained notes, or a report that nobody can read.
    pub notes: u32,
    /// How often the model had to do without tools because of that.
    pub withheld: u32,
    /// The model knows that it has to say something now.
    is_told: bool,
    /// The calls of the last reply have not told anybody anything yet.
    is_waiting: bool,
}

impl Idle {
    fn count(&mut self) {
        self.in_a_row += 1;
        self.most_in_a_row = self.most_in_a_row.max(self.in_a_row);
    }
}

/// How far a run has come. This is all it takes to go on later, also in another process.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Turn {
    pub requests: u32,
    pub attempts: u32,
    pub checks: u32,
    /// The accepted evidence that the last answer cites.
    cited: Option<String>,
    accepted: Vec<String>,
    /// What the latest check said.
    rejected: bool,
    /// What the model has said about its last answer.
    #[serde(default)]
    claim: Option<Report>,
    /// What the question ends with if nobody answers the attempt that was admitted last.
    #[serde(default)]
    worth: Option<Reason>,
    /// A report that arrived before its answer.
    report: Option<Report>,
    /// How many of the checks have only said what was known before.
    #[serde(default)]
    known: u32,
    /// The previous attempt's answer and the number of checks with news by then.
    previous: Option<(u64, u32)>,
    #[serde(default)]
    idle: Idle,
    want: Want,
}

impl Turn {
    /// Records the outcome of one executed check.
    pub fn record(&mut self, accepted: bool, evidence: Option<&str>) {
        self.checks += 1;
        self.rejected = !accepted;
        if accepted && let Some(id) = evidence {
            self.accepted.push(id.to_owned());
        }
    }

    /// The check that was recorded last has said nothing new.
    pub fn is_old_news(&mut self) {
        self.known += 1;
    }

    pub fn idle(&self) -> Idle {
        self.idle
    }

    /// The model has done something about the question.
    pub fn advance(&mut self) {
        (self.idle.in_a_row, self.idle.is_told, self.idle.is_waiting) = (0, false, false);
    }

    /// The model has learned something, which is not work yet.
    pub fn learn(&mut self) {
        self.idle.is_waiting = false;
    }

    /// Whether the model has reported already and only its answer is missing.
    pub fn has_reported(&self) -> bool {
        self.report.is_some()
    }

    /// Whether the next reply has to be words, because nothing new has come for so long.
    pub fn owes_words(&self) -> bool {
        self.idle.in_a_row >= IDLE_IN_A_ROW
    }

    /// Whether even that has not helped.
    pub fn is_stuck(&self) -> bool {
        self.idle.in_a_row >= IDLE_AT_MOST
    }

    /// Takes note that the model has to say something now, and whether it does without tools for that. Returns whether it
    /// has to be told.
    pub fn withhold(&mut self, is_possible: bool) -> bool {
        let is_new = !std::mem::replace(&mut self.idle.is_told, true);
        self.idle.withheld += u32::from(is_new && is_possible);
        is_new
    }

    /// One more reply that brings nothing new.
    fn idled(&mut self) -> Want {
        self.idle.count();
        if self.is_stuck() { Want::Finish(Reason::Blocked) } else { Want::Sample }
    }

    /// The evidence behind an answer that was supported.
    pub fn evidence(&self, reason: Reason) -> Option<String> {
        self.cited.clone().filter(|_| reason == Reason::Supported)
    }

    /// All evidence that a text cites, as far as it was accepted for this question.
    pub fn cited_in<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a str> {
        let mut seen = Vec::new();
        self.accepted.iter().map(|id| &**id).filter(move |id| {
            let is_new = !seen.contains(id) && cites(text, id);
            seen.extend(is_new.then_some(*id));
            is_new
        })
    }

    /// What was accepted under this name does not count any more for the last answer, or for another one.
    pub fn disown(&mut self, id: &str, answer: &str) {
        self.accepted.retain(|one| one != id);
        let cited = self.cited_in(answer).next().map(str::to_owned);
        self.cited = cited;
    }

    /// What the last answer is worth, as far as checks say something about that.
    pub fn deserved(&self) -> Reason {
        match self.cited {
            Some(_) => Reason::Supported,
            None if self.rejected => Reason::Unverified,
            None => Reason::Answered,
        }
    }

    /// Whether the model itself has said this about its last answer, and not a check or anybody here.
    pub fn claims(&self, report: Report) -> bool {
        self.claim == Some(report)
    }

    /// Whether the latest check has rejected something.
    pub fn is_rejected(&self) -> bool {
        self.rejected
    }

    /// Whether the request that was admitted last may still leave. Without Persist no further attempt begins.
    pub fn still_lets_go(&self, grant: &Grant, now: Instant) -> bool {
        grant.still_admits(now) && (grant.persist || self.worth.is_none())
    }

    /// Takes note of a step and works out what should follow.
    pub fn take(&mut self, step: Step<'_>, persist: bool) {
        let worth = self.worth.take();
        self.want = match step {
            Step::Submitted => {
                self.attempts = 1;
                Want::Sample
            }
            Step::Empty => {
                // It is no attempt either, so the last answer still counts.
                self.worth = worth;
                self.idled()
            }
            Step::Checked if std::mem::take(&mut self.idle.is_waiting) => self.idled(),
            Step::Checked => Want::Sample,
            Step::Noted { is_idle } => {
                self.idle.notes += u32::from(is_idle);
                self.idle.is_waiting |= is_idle;
                Want::Check
            }
            Step::Sampled { calls: true, is_idle, .. } => {
                // Whoever goes on checking has not finished, whatever they said before.
                self.report = None;
                self.idle.is_waiting |= is_idle;
                Want::Check
            }
            // Finished, but nothing was said. Ask for the answer within the same attempt, once.
            Step::Sampled { text: "", report: Some(report), .. } => match self.report.replace(report) {
                Some(_) => Want::Finish(Reason::Incomplete),
                None => Want::Sample,
            },
            Step::Sampled { text, report, is_idle, .. } => {
                let report = report.or(self.report.take());
                // Whoever has said how the question stands was asked for these words, however few they are.
                let is_idle = is_idle && report.is_none();
                if is_idle {
                    self.idle.count()
                } else {
                    self.advance()
                }
                match self.judge(text, report, persist) {
                    Want::Attempt(_) if is_idle && self.is_stuck() => Want::Finish(Reason::Blocked),
                    want => want,
                }
            }
        };
    }

    /// Admits what should follow, unless something stands in the way right now. This can be asked again after a pause.
    pub fn admit(&mut self, grant: &Grant, now: Instant) -> Next {
        if grant.stopped {
            return Next::Finish(Reason::Stopped);
        }
        if grant.amended && self.want != Want::Check {
            // An answer to the question as it was does not settle it any more, and neither does its evidence.
            (self.want, self.rejected, self.report, self.previous) = (Want::Sample, false, None, None);
            (self.worth, self.accepted) = (None, Vec::new());
        }
        let another = match self.want {
            Want::Finish(reason) => return Next::Finish(reason),
            Want::Attempt(reason) if !grant.persist => return Next::Finish(reason),
            Want::Attempt(reason) => {
                self.worth = Some(reason);
                true
            }
            Want::Sample
                if !grant.persist
                    && let Some(reason) = self.worth =>
            {
                return Next::Finish(reason);
            }
            Want::Sample | Want::Check => false,
        };
        if let Some(refusal) = grant.refuses(now) {
            return refusal;
        }
        if self.want == Want::Check {
            return Next::Check;
        }
        if grant.is_used_up(self.requests) {
            return Next::Finish(Reason::Limit(Bound::Requests));
        }
        self.requests += 1;
        // If this request is never sent, the attempt goes on with another one.
        self.want = Want::Sample;
        if another {
            self.attempts += 1;
            Next::Attempt
        } else {
            Next::Sample
        }
    }

    /// Takes back the admission of a request that must not leave after all. Whoever goes on later begins with it again.
    pub fn withdraw(&mut self, next: Next) {
        self.requests -= 1;
        if next == Next::Attempt {
            self.attempts -= 1;
            self.want = Want::Attempt(self.worth.take().unwrap_or(Reason::Answered));
        }
    }

    /// Ends the run because the request that was just admitted could cost more than what is left.
    pub fn exhaust(&mut self, next: Next) {
        self.withdraw(next);
        self.want = Want::Finish(Reason::Limit(Bound::Cost));
    }

    /// Whether the run would end here if nothing stood in the way.
    pub fn is_done(&self) -> bool {
        matches!(self.want, Want::Finish(_))
    }

    /// Whether more is needed for the same answer.
    pub fn goes_on(&self) -> bool {
        self.want == Want::Sample
    }

    /// What a finished attempt means for the request.
    ///
    /// Checks decide what an answer is worth. Whether it answers the whole question is something only the model can
    /// say. If it says that something is missing, that counts in any case.
    fn judge(&mut self, text: &str, report: Option<Report>, persist: bool) -> Want {
        self.cited = self.accepted.iter().find(|id| cites(text, id)).cloned();
        let worth = self.deserved();
        self.claim = report;
        match report {
            Some(Report::Blocked) => Want::Finish(Reason::Blocked),
            Some(Report::Partial) => Want::Finish(Reason::Partial),
            // Evidence for some of it is not evidence for all of it.
            Some(Report::Candidate) => Want::Finish(Reason::Unverified),
            Some(Report::Complete) if worth != Reason::Unverified => Want::Finish(worth),
            _ if !persist => Want::Finish(worth),
            _ if self.repeats(text) => Want::Finish(Reason::Blocked),
            _ => Want::Attempt(worth),
        }
    }

    /// Whether an attempt ends exactly like the one before. Another would only buy the same words again.
    fn repeats(&mut self, text: &str) -> bool {
        // FNV-1a. A saved run may go on in another version of Lemma, so this has to stay the same.
        let hash = text
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325, |hash: u64, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
        let attempt = Some((hash, self.checks.saturating_sub(self.known)));
        std::mem::replace(&mut self.previous, attempt) == attempt
    }
}

/// Whether a text names this evidence, and not just something with a longer name.
pub fn cites(text: &str, id: &str) -> bool {
    let goes_on = |character: char| character.is_alphanumeric() || matches!(character, '-' | '_');
    !id.is_empty()
        && text
            .match_indices(id)
            .any(|(at, _)| !text[..at].ends_with(goes_on) && !text[at + id.len()..].starts_with(goes_on))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn grant(persist: bool) -> Grant {
        Grant::new(persist, 24, None)
    }

    impl Turn {
        fn next(&mut self, step: Step<'_>, grant: &Grant, now: Instant) -> Next {
            self.take(step, grant.persist);
            self.admit(grant, now)
        }
    }

    fn said(text: &str) -> Step<'_> {
        Step::Sampled { text, calls: false, report: None, is_idle: false }
    }

    fn reported(text: &str, report: Report) -> Step<'_> {
        Step::Sampled { text, calls: false, report: Some(report), is_idle: false }
    }

    const ASKED: Step<'static> = Step::Sampled { text: "", calls: true, report: None, is_idle: false };

    /// Runs the first attempt of the arithmetic problem: one rejected check, then an honest failure.
    fn after_failed_attempt(grant: &Grant, now: Instant) -> Turn {
        let mut turn = Turn::default();
        assert_eq!(turn.next(Step::Submitted, grant, now), Next::Sample);
        assert_eq!(turn.next(ASKED, grant, now), Next::Check);
        turn.record(false, None);
        assert_eq!(turn.next(Step::Checked, grant, now), Next::Sample);
        turn
    }

    #[test]
    fn what_stands_in_the_way_can_go_away_again() {
        let now = Instant::now();
        let later = now + Duration::from_secs(1);
        let mut turn = after_failed_attempt(&grant(true), now);
        turn.take(said("1 does not work."), true);
        let paused = Grant { paused: true, ..grant(true) };
        let alone = Grant { alone: true, ..grant(true) };
        let until = |until| Grant { consent: Some(until), ..alone.clone() };
        for (grant, next) in [
            (paused.clone(), Next::Hold(Hold::Resume)),
            (alone.clone(), Next::Hold(Hold::Consent)),
            // The permission is over at that moment, and not after it.
            (until(now), Next::Hold(Hold::Consent)),
            // Nobody's permission undoes a stop, a pause or a limit.
            (Grant { paused: true, ..until(later) }, Next::Hold(Hold::Resume)),
            (Grant { deadline: Some(now), ..until(later) }, Next::Finish(Reason::Limit(Bound::Time))),
            (Grant { requests: Some(2), ..until(later) }, Next::Finish(Reason::Limit(Bound::Requests))),
            (Grant { stopped: true, ..until(later) }, Next::Finish(Reason::Stopped)),
            // Without Persist there is nothing left that anybody would have to agree to.
            (Grant { persist: false, ..alone.clone() }, Next::Finish(Reason::Unverified)),
        ] {
            assert_eq!(turn.admit(&grant, now), next, "{grant:?}");
        }
        assert_eq!((turn.requests, turn.attempts), (2, 1));
        assert_eq!(turn.admit(&until(later), now), Next::Attempt);
        assert_eq!((turn.requests, turn.attempts), (3, 2));
    }

    /// Whoever turns Persist off gets what there is. A reply without anything in it does not change that.
    #[test]
    fn an_empty_reply_takes_no_answer_back() {
        let now = Instant::now();
        let mut turn = Turn::default();
        turn.next(Step::Submitted, &grant(true), now);
        for text in ["It holds for 1.", "It holds for 2.", "It holds for 3."] {
            let step = Step::Sampled { text, calls: false, report: None, is_idle: true };
            assert_eq!(turn.next(step, &grant(true), now), Next::Attempt);
        }
        turn.take(Step::Empty, true);
        assert_eq!(turn.admit(&grant(false), now), Next::Finish(Reason::Answered));
        assert_eq!(turn.admit(&grant(true), now), Next::Sample);
    }

    #[test]
    fn a_greeting_takes_one_request() {
        let (mut turn, now) = (Turn::default(), Instant::now());
        assert_eq!(turn.next(Step::Submitted, &grant(false), now), Next::Sample);
        assert_eq!(turn.next(said("Hello!"), &grant(false), now), Next::Finish(Reason::Answered));
        assert_eq!((turn.requests, turn.checks, turn.attempts), (1, 0, 1));
    }

    #[test]
    fn ordinary_chat_ends_with_the_failed_attempt() {
        let now = Instant::now();
        let mut turn = after_failed_attempt(&grant(false), now);
        assert_eq!(turn.next(said("1 does not work."), &grant(false), now), Next::Finish(Reason::Unverified));
        assert_eq!((turn.requests, turn.checks, turn.attempts), (2, 1, 1));
    }

    #[test]
    fn persist_admits_one_more_attempt_and_closes_on_cited_evidence() {
        let now = Instant::now();
        let on = grant(true);
        let mut turn = after_failed_attempt(&on, now);
        assert_eq!(turn.next(said("1 does not work."), &on, now), Next::Attempt);
        assert_eq!(turn.next(ASKED, &on, now), Next::Check);
        turn.record(true, Some("ev:x"));
        assert_eq!(turn.next(Step::Checked, &on, now), Next::Sample);
        assert_eq!(
            turn.next(reported("x works, see ev:x.", Report::Complete), &on, now),
            Next::Finish(Reason::Supported)
        );
        assert_eq!((turn.requests, turn.checks, turn.attempts), (4, 2, 2));
        assert_eq!(turn.evidence(Reason::Supported).as_deref(), Some("ev:x"));
    }

    #[test]
    fn evidence_for_a_part_does_not_settle_the_whole() {
        let now = Instant::now();
        let part = "It holds for 2, see ev:2. The general case is open.";
        let after_check = |grant: &Grant| {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, grant, now);
            turn.next(ASKED, grant, now);
            turn.record(true, Some("ev:2"));
            assert_eq!(turn.next(Step::Checked, grant, now), Next::Sample);
            turn
        };
        // Only the model can say whether the question is settled, and with Persist it has a way to say so.
        let mut open = after_check(&grant(true));
        assert_eq!(open.next(said(part), &grant(true), now), Next::Attempt);
        let mut blocked = after_check(&grant(true));
        assert_eq!(blocked.next(reported(part, Report::Blocked), &grant(true), now), Next::Finish(Reason::Blocked));
        assert_eq!(blocked.evidence(Reason::Blocked), None);
        let mut single = after_check(&grant(false));
        assert_eq!(single.next(said(part), &grant(false), now), Next::Finish(Reason::Supported));
    }

    #[test]
    fn an_evidence_id_counts_only_as_a_whole() {
        let now = Instant::now();
        for (id, text, cited) in [
            ("ev-1", "Proved, see ev-1.", true),
            ("ev-1", "ev-1", true),
            ("ev-1", "Unlike ev-12, (ev-1) holds.", true),
            ("ev-1", "Proved, see ev-12.", false),
            ("ev-1", "Proved, see ev-1-b.", false),
            ("ev-1", "Proved, see prev-1.", false),
            ("ev-1", "Proved, see 2ev-1é.", false),
            ("", "Proved.", false),
        ] {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, &grant(false), now);
            turn.record(true, Some(id));
            let reason = if cited { Reason::Supported } else { Reason::Answered };
            assert_eq!(turn.next(said(text), &grant(false), now), Next::Finish(reason), "{id:?} in {text:?}");
        }
    }

    #[test]
    fn the_latest_check_decides_what_an_answer_without_evidence_is_worth() {
        let now = Instant::now();
        for (checks, off, on) in [
            ([true, false], Reason::Unverified, Next::Attempt),
            ([false, true], Reason::Answered, Next::Finish(Reason::Answered)),
        ] {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, &grant(true), now);
            for accepted in checks {
                turn.record(accepted, accepted.then_some("ev:x"));
            }
            assert_eq!(turn.next(reported("1 works.", Report::Complete), &grant(true), now), on, "{checks:?}");
            assert_eq!(turn.next(said("1 works."), &grant(false), now), Next::Finish(off), "{checks:?}");
        }
    }

    #[test]
    fn a_claim_of_success_cannot_replace_a_failed_check() {
        let now = Instant::now();
        let mut off = after_failed_attempt(&grant(false), now);
        assert_eq!(off.next(said("Solved."), &grant(false), now), Next::Finish(Reason::Unverified));
        let mut on = after_failed_attempt(&grant(true), now);
        assert_eq!(on.next(reported("Solved.", Report::Complete), &grant(true), now), Next::Attempt);
    }

    #[test]
    fn evidence_has_to_be_cited() {
        let now = Instant::now();
        let on = grant(true);
        let mut turn = after_failed_attempt(&on, now);
        assert_eq!(turn.next(said("Next I will try x."), &on, now), Next::Attempt);
        assert_eq!(turn.next(ASKED, &on, now), Next::Check);
        turn.record(true, Some("ev:x"));
        assert_eq!(turn.next(Step::Checked, &on, now), Next::Sample);
        assert_eq!(turn.next(said("Something works."), &on, now), Next::Attempt);
    }

    #[test]
    fn stop_wins_at_every_boundary() {
        let now = Instant::now();
        let mut stopped = grant(true);
        stopped.stopped = true;
        for step in [Step::Submitted, ASKED, Step::Checked, said("partial"), reported("done", Report::Complete)] {
            let mut turn = Turn::default();
            assert_eq!(turn.next(step, &stopped, now), Next::Finish(Reason::Stopped), "{step:?}");
            assert_eq!(turn.requests, 0);
        }
    }

    #[test]
    fn turning_persist_off_after_a_failed_attempt_ends_like_ordinary_chat() {
        let now = Instant::now();
        let mut turn = after_failed_attempt(&grant(true), now);
        assert_eq!(turn.next(said("1 does not work."), &grant(false), now), Next::Finish(Reason::Unverified));
        assert_eq!(turn.requests, 2);
    }

    #[test]
    fn the_deadline_is_exclusive_and_covers_checks() {
        let start = Instant::now();
        let mut on = grant(true);
        on.deadline = Some(start + Duration::from_secs(60));
        let before = start + Duration::from_millis(59_999);
        let at = start + Duration::from_secs(60);

        let mut turn = after_failed_attempt(&on, before);
        assert_eq!(turn.next(said("1 does not work."), &on, at), Next::Finish(Reason::Limit(Bound::Time)));
        assert_eq!(turn.requests, 2);

        let mut turn = after_failed_attempt(&on, before);
        assert_eq!(turn.next(said("1 does not work."), &on, before), Next::Attempt);
        assert_eq!(turn.next(ASKED, &on, at), Next::Finish(Reason::Limit(Bound::Time)));
    }

    #[test]
    fn a_finished_answer_is_kept_even_if_the_deadline_has_passed() {
        let now = Instant::now();
        let mut off = grant(false);
        off.deadline = Some(now);
        let mut turn = Turn { requests: 1, attempts: 1, ..Turn::default() };
        assert_eq!(turn.next(said("Hello!"), &off, now), Next::Finish(Reason::Answered));
    }

    #[test]
    fn the_request_allowance_is_exact() {
        let now = Instant::now();
        let mut two = grant(true);
        two.requests = Some(2);
        let mut turn = after_failed_attempt(&two, now);
        assert_eq!(turn.next(said("1 does not work."), &two, now), Next::Finish(Reason::Limit(Bound::Requests)));
        assert_eq!(turn.requests, 2);

        let mut three = grant(true);
        three.requests = Some(3);
        let mut turn = after_failed_attempt(&three, now);
        assert_eq!(turn.next(said("1 does not work."), &three, now), Next::Attempt);
        assert_eq!(turn.requests, 3);

        let mut none = grant(false);
        none.requests = Some(0);
        assert_eq!(Turn::default().next(Step::Submitted, &none, now), Next::Finish(Reason::Limit(Bound::Requests)));
    }

    /// Without a count, everything else still ends a run.
    #[test]
    fn whoever_counts_nothing_still_stops_for_everything_else() {
        let now = Instant::now();
        let free = Grant { requests: None, ..grant(true) };
        for (grant, next) in [
            (free.clone(), Next::Attempt),
            (Grant { deadline: Some(now), ..free.clone() }, Next::Finish(Reason::Limit(Bound::Time))),
            (Grant { stopped: true, ..free.clone() }, Next::Finish(Reason::Stopped)),
            (Grant { paused: true, ..free.clone() }, Next::Hold(Hold::Resume)),
            (Grant { alone: true, ..free.clone() }, Next::Hold(Hold::Consent)),
            (Grant { persist: false, ..free.clone() }, Next::Finish(Reason::Unverified)),
        ] {
            let mut turn = after_failed_attempt(&free, now);
            turn.requests = 10_000;
            assert_eq!(turn.next(said("1 does not work."), &grant, now), next, "{grant:?}");
        }
        assert!(!free.is_used_up(u32::MAX) && grant(true).is_used_up(24) && !grant(true).is_used_up(23));
    }

    #[test]
    fn a_typed_report_closes_an_objective_nothing_contradicts() {
        let now = Instant::now();
        let on = grant(true);
        for (report, reason) in [(Report::Complete, Reason::Answered), (Report::Blocked, Reason::Blocked)] {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, &on, now);
            assert_eq!(turn.next(reported("Here it is.", report), &on, now), Next::Finish(reason));
        }
    }

    #[test]
    fn a_report_without_an_answer_asks_for_the_answer_once() {
        let now = Instant::now();
        let on = grant(true);
        let mut turn = Turn::default();
        turn.next(Step::Submitted, &on, now);
        assert_eq!(turn.next(reported("", Report::Complete), &on, now), Next::Sample);
        assert_eq!(turn.next(said("The answer is 3."), &on, now), Next::Finish(Reason::Answered));
        assert_eq!((turn.requests, turn.attempts), (2, 1));
    }

    #[test]
    fn a_report_is_no_answer_even_while_persist_is_off() {
        let now = Instant::now();
        let mut turn = Turn::default();
        turn.next(Step::Submitted, &grant(false), now);
        assert_eq!(turn.next(reported("", Report::Complete), &grant(false), now), Next::Sample);
        // Asking once is enough. A model that says nothing twice has nothing to say.
        assert_eq!(turn.next(reported("", Report::Complete), &grant(false), now), Next::Finish(Reason::Incomplete));
        assert_eq!(turn.requests, 2);
    }

    #[test]
    fn a_report_is_void_once_the_model_goes_on_checking() {
        let now = Instant::now();
        let on = grant(true);
        for report in [Report::Complete, Report::Blocked] {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, &on, now);
            assert_eq!(turn.next(reported("", report), &on, now), Next::Sample);
            assert_eq!(turn.next(ASKED, &on, now), Next::Check);
            turn.record(true, None);
            assert_eq!(turn.next(Step::Checked, &on, now), Next::Sample);
            assert_eq!(turn.next(said("I was wrong. It is still open."), &on, now), Next::Attempt, "{report:?}");
        }
    }

    #[test]
    fn what_the_model_says_is_missing_counts_without_persist_too() {
        let now = Instant::now();
        for (report, reason) in [
            (Report::Complete, Reason::Answered),
            (Report::Candidate, Reason::Unverified),
            (Report::Partial, Reason::Partial),
            (Report::Blocked, Reason::Blocked),
        ] {
            let mut turn = Turn::default();
            turn.next(Step::Submitted, &grant(false), now);
            assert_eq!(turn.next(reported("That is all.", report), &grant(false), now), Next::Finish(reason));
            assert!(turn.claims(report));
        }
    }

    /// However the next attempt is called off, the last answer is worth what it was.
    #[test]
    fn an_attempt_that_never_leaves_changes_nothing_about_the_last_answer() {
        let now = Instant::now();
        for is_withdrawn in [true, false] {
            let mut turn = after_failed_attempt(&grant(true), now);
            assert_eq!(turn.next(said("It is so."), &grant(true), now), Next::Attempt);
            assert!(turn.still_lets_go(&grant(true), now) && !turn.still_lets_go(&grant(false), now));
            if is_withdrawn {
                turn.withdraw(Next::Attempt);
            }
            assert_eq!(turn.admit(&grant(false), now), Next::Finish(Reason::Unverified));
        }
        // With Persist it goes on, and once it has brought an answer, that one counts.
        let mut turn = after_failed_attempt(&grant(true), now);
        turn.next(said("It is so."), &grant(true), now);
        assert_eq!(turn.admit(&grant(true), now), Next::Sample);
        assert_eq!(turn.next(ASKED, &grant(true), now), Next::Check);
        turn.record(true, Some("ev"));
        assert_eq!(turn.next(Step::Checked, &grant(false), now), Next::Sample);
        assert_eq!(turn.next(said("See ev."), &grant(false), now), Next::Finish(Reason::Supported));
    }

    #[test]
    fn repeating_an_answer_without_new_work_ends_the_run() {
        let now = Instant::now();
        let on = grant(true);
        let mut turn = Turn::default();
        turn.next(Step::Submitted, &on, now);
        assert_eq!(turn.next(said("I am not sure."), &on, now), Next::Attempt);
        assert_eq!(turn.next(said("I am not sure."), &on, now), Next::Finish(Reason::Blocked));
        assert_eq!(turn.requests, 2);
    }
}
