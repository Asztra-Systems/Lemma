//! Decides what a run may do next.
//!
//! Every provider request, check and further attempt is admitted here. The module performs no I/O. The
//! caller passes in the clock and the user's current controls with each step.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use serde::Deserialize;

/// What the user allows right now. Any of it can change while a run is active.
#[derive(Clone, Debug)]
pub struct Grant {
    pub stopped: bool,
    pub persist: bool,
    /// Provider requests this run may send in total.
    pub requests: u32,
    pub deadline: Option<Instant>,
}

/// What just happened.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    Submitted,
    /// The provider completed one response. `calls` says whether it asked for checks.
    Sampled {
        text: &'a str,
        calls: bool,
        report: Option<Report>,
    },
    /// Every check from that response has a recorded result.
    Checked,
}

/// A model's typed statement about its own attempt. It is a claim and never counts as evidence.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Report {
    Complete,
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
    Finish(Reason),
}

/// Which limit ended a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Time,
    Requests,
}

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Answered,
    /// The answer cites evidence that a check accepted.
    Supported,
    /// There is an answer, but it cites no evidence and the latest check rejected something.
    Unverified,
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

#[derive(Debug, Default)]
pub struct Turn {
    pub requests: u32,
    pub attempts: u32,
    pub checks: u32,
    /// The accepted evidence that the final answer cites.
    pub cited: Option<String>,
    accepted: Vec<String>,
    /// What the latest check said.
    rejected: bool,
    /// A report that arrived before its answer.
    report: Option<Report>,
    /// The previous attempt's answer and the number of checks run by then.
    previous: Option<(u64, u32)>,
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

    pub fn next(&mut self, step: Step<'_>, grant: &Grant, now: Instant) -> Next {
        if grant.stopped {
            return Next::Finish(Reason::Stopped);
        }
        let late = grant.deadline.is_some_and(|deadline| now >= deadline);
        let mut another = false;
        match step {
            Step::Submitted => self.attempts = 1,
            Step::Checked => {}
            Step::Sampled { calls: true, .. } => {
                // Whoever goes on checking has not finished, whatever they said before.
                self.report = None;
                return if late { Next::Finish(Reason::Limit(Bound::Time)) } else { Next::Check };
            }
            // Finished, but nothing was said. Ask for the answer within the same attempt, once.
            Step::Sampled { text: "", report: Some(report), .. } => {
                if self.report.replace(report).is_some() {
                    return Next::Finish(Reason::Incomplete);
                }
            }
            Step::Sampled { text, report, .. } => {
                let report = report.or(self.report.take());
                if let Some(reason) = self.judge(text, report, grant.persist) {
                    return Next::Finish(reason);
                }
                another = true;
            }
        }
        if late {
            return Next::Finish(Reason::Limit(Bound::Time));
        }
        if self.requests >= grant.requests {
            return Next::Finish(Reason::Limit(Bound::Requests));
        }
        self.requests += 1;
        if another {
            self.attempts += 1;
            Next::Attempt
        } else {
            Next::Sample
        }
    }

    /// Whether a finished attempt settles the request. `None` leaves the objective open.
    ///
    /// Checks decide what an answer is worth. Whether it answers the whole question is something only the model can
    /// say, and it can do so only with Persist.
    fn judge(&mut self, text: &str, report: Option<Report>, persist: bool) -> Option<Reason> {
        let cited = self.accepted.iter().find(|id| cites(text, id));
        let worth = match cited {
            Some(_) => Reason::Supported,
            None if self.rejected => Reason::Unverified,
            None => Reason::Answered,
        };
        let is_settled = match report {
            _ if !persist => true,
            Some(Report::Blocked) => return Some(Reason::Blocked),
            Some(Report::Complete) => worth != Reason::Unverified,
            None => false,
        };
        if !is_settled {
            return self.repeats(text).then_some(Reason::Blocked);
        }
        self.cited = cited.cloned();
        Some(worth)
    }

    /// Whether an attempt ends exactly like the one before. Another would only buy the same words again.
    fn repeats(&mut self, text: &str) -> bool {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        let attempt = Some((hasher.finish(), self.checks));
        std::mem::replace(&mut self.previous, attempt) == attempt
    }
}

/// Whether a text names this evidence, and not just something with a longer name.
fn cites(text: &str, id: &str) -> bool {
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
        Grant { stopped: false, persist, requests: 24, deadline: None }
    }

    fn said(text: &str) -> Step<'_> {
        Step::Sampled { text, calls: false, report: None }
    }

    fn reported(text: &str, report: Report) -> Step<'_> {
        Step::Sampled { text, calls: false, report: Some(report) }
    }

    const ASKED: Step<'static> = Step::Sampled { text: "", calls: true, report: None };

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
        assert_eq!(turn.cited.as_deref(), Some("ev:x"));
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
        assert_eq!((open.cited, blocked.cited), (None, None));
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
        two.requests = 2;
        let mut turn = after_failed_attempt(&two, now);
        assert_eq!(turn.next(said("1 does not work."), &two, now), Next::Finish(Reason::Limit(Bound::Requests)));
        assert_eq!(turn.requests, 2);

        let mut three = grant(true);
        three.requests = 3;
        let mut turn = after_failed_attempt(&three, now);
        assert_eq!(turn.next(said("1 does not work."), &three, now), Next::Attempt);
        assert_eq!(turn.requests, 3);

        let mut none = grant(false);
        none.requests = 0;
        assert_eq!(Turn::default().next(Step::Submitted, &none, now), Next::Finish(Reason::Limit(Bound::Requests)));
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
    fn a_report_is_ignored_while_persist_is_off() {
        let now = Instant::now();
        let mut turn = Turn::default();
        turn.next(Step::Submitted, &grant(false), now);
        assert_eq!(
            turn.next(reported("I am stuck.", Report::Blocked), &grant(false), now),
            Next::Finish(Reason::Answered)
        );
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
