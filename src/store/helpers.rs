//! Runs that help another one with its question. Each has a conversation of its own that no list shows. What it uses
//! counts for whoever it helps, and so does whatever is still uncertain about it.

use super::*;
use crate::engine::REMARK;
use crate::helper::{UNCLEAR, begins_review, wants_answer};

/// The run `?1` and everybody who works on the same question, whoever of them it is.
pub(super) const FAMILY: &str = "WITH lead(key) AS (SELECT coalesce((SELECT lead FROM helper WHERE run = ?1), ?1)), \
    family(key) AS (SELECT key FROM lead UNION ALL SELECT run FROM helper WHERE lead = (SELECT key FROM lead))";
/// Runs that help with a question of the conversation `?1`.
macro_rules! helping {
    () => {
        "SELECT helper.run FROM helper JOIN run AS lead ON lead.key = helper.lead WHERE lead.conversation = ?1"
    };
}
pub(super) use helping;
pub(super) const HELPING: &str = helping!();
/// Whether a run has ended with an answer. Whoever was ended because nothing new came any more has given none, and their last words
/// stand next to a call.
const IS_ANSWERED: &str = "status = 'finished' AND code IS NOT 'no_progress' AND reason IN \
    ('answered', 'supported', 'unverified', 'partial', 'blocked')";
/// So often somebody looks at an answer to one question: once, and once more after it was changed.
pub const REVIEWS: u32 = 2;

/// What somebody who helps is there for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Looks into something that whoever leads has named.
    Explorer,
    /// Works on the question itself, and knows nothing of what anybody else has found.
    Solver,
    /// Looks for what is wrong with one answer.
    Reviewer,
}

impl Role {
    pub const ALL: [Self; 3] = [Self::Explorer, Self::Solver, Self::Reviewer];

    pub fn word(self) -> &'static str {
        match self {
            Self::Explorer => "explorer",
            Self::Solver => "solver",
            Self::Reviewer => "reviewer",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.word() == word)
    }
}

/// An answer exactly as it was at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub first: u64,
    pub last: u64,
    /// The SHA-256 of its text.
    pub hash: String,
}

/// What `/verify` asks. These are words of Lemma, and the question that they are about is the one before.
pub const REVIEW_IT: &str = "Have a reviewer look for errors in your last answer. Then give the answer as it should be, and \
    say what the reviewer has found and what is still open.";

/// What whoever leads has said last.
#[derive(Default)]
pub struct Latest {
    /// The last that somebody could look at as an answer.
    pub answer: Option<(Candidate, String)>,
    /// After that it has said something so short that this can be its answer now or only a remark next to a call.
    pub is_unclear: bool,
    /// The same about an earlier reply, and nobody has asked what it was.
    pub is_passed_over: bool,
}

/// The words of the user, and nothing that anybody else has said about them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub prompt: String,
    pub additions: Vec<String>,
    /// What they had said before that, the first of it first. Only for whoever may read it.
    pub earlier: Vec<String>,
}

impl Asked {
    pub fn revision(&self) -> u32 {
        self.additions.len() as u32
    }
}

/// Somebody who helps, or has.
#[derive(Clone, Debug)]
pub struct Helper {
    pub run: Run,
    /// The run that it helps.
    pub lead: i64,
    pub conversation: Saved,
    pub number: u32,
    pub role: Role,
    pub task: String,
    /// What it may use besides its own work, as JSON.
    pub grants: String,
    /// How many additions the question had when it began.
    pub revision: u32,
    pub candidate: Option<Candidate>,
    pub ended: Option<i64>,
    /// Whoever leads has what came of it.
    pub is_told: bool,
}

/// What somebody is to help with.
pub struct Hire<'a> {
    pub role: Role,
    pub task: &'a str,
    /// Everything that it gets to read at first.
    pub prompt: &'a str,
    pub grants: &'a str,
    pub revision: u32,
    pub candidate: Option<&'a Candidate>,
    /// It goes on from what this one knows.
    pub after: Option<&'a Helper>,
}

/// What has become of something that a helper has found wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    /// Whoever leads has changed the answer because of it.
    Repair,
    /// Somebody else has looked at that change.
    Examined,
    Resolved,
    /// It was about an answer or a question that is no longer the one.
    Superseded,
    Inconclusive,
}

impl State {
    pub const ALL: [Self; 6] =
        [Self::Open, Self::Repair, Self::Examined, Self::Resolved, Self::Superseded, Self::Inconclusive];

    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Repair => "repair",
            Self::Examined => "examined",
            Self::Resolved => "resolved",
            Self::Superseded => "superseded",
            Self::Inconclusive => "inconclusive",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.word() == word)
    }

    /// Whether whoever has raised it has taken it back or calls it dealt with. Until then somebody may have to look at it.
    pub fn is_settled(self) -> bool {
        matches!(self, Self::Examined | Self::Resolved | Self::Superseded)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Objection {
    /// The run that has raised it.
    pub helper: i64,
    pub number: u32,
    pub body: String,
    pub state: State,
    pub how: Option<String>,
}

impl Store {
    /// Has somebody begin to help with a question, or does nothing at all. Whoever leads says neither who pays nor which
    /// model this is, because all of that is as it is for the question itself.
    pub fn employ(
        &mut self,
        lead: &Owned,
        hire: &Hire<'_>,
        history: &Conversation,
        work: &Work,
    ) -> Result<(Helper, Owned), Refusal> {
        let (transaction, now) = self.write()?;
        let conversation = still(&transaction, lead)?;
        still_wanted(&transaction, lead.run)?;
        let sql = "SELECT EXISTS (SELECT 1 FROM helper WHERE run = ?1), \
            EXISTS (SELECT 1 FROM helper WHERE lead = ?1 AND ended IS NULL), \
            (SELECT count(*) FROM helper WHERE lead = ?1), \
            (SELECT count(*) FROM helper WHERE lead = ?1 AND role = 'reviewer')";
        let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get::<_, u32>(2)?, row.get::<_, u32>(3)?));
        let (is_helper, is_busy, count, reviews) = transaction.query_row(sql, [lead.run], read).map_err(refusal)?;
        match () {
            () if is_helper => return Err("helper_depth"),
            () if is_busy => return Err("helper_busy"),
            () if hire.role == Role::Reviewer && reviews >= REVIEWS => return Err("reviews_used"),
            () => {}
        }
        let own = match hire.after {
            Some(earlier) => {
                let sql = "SELECT conversation FROM helper WHERE run = ?1 AND lead = ?2 AND role = ?3";
                let values = params![earlier.run.key, lead.run, hire.role.word()];
                let found = transaction.query_row(sql, values, |row| row.get(0)).optional();
                found.map_err(refusal)?.ok_or("unknown_helper")?
            }
            None => {
                let sql = "INSERT INTO conversation (id, payer, auth, provider, model, label, effort, title, created, \
                    updated, traits, sealed) SELECT ?2, payer, auth, provider, model, label, effort, ?3, ?4, ?4, traits, \
                    sealed FROM conversation WHERE key = ?1";
                let values = params![conversation, name('c')?, title(hire.task), now];
                transaction.execute(sql, values).map_err(refusal)?;
                transaction.last_insert_rowid()
            }
        };
        let sql = "SELECT CASE WHEN unlimited = 0 THEN max_requests END, cap, deadline, effort FROM run JOIN conversation \
            ON conversation.key = run.conversation WHERE run.key = ?1";
        let read = |row: &Row<'_>| {
            let limits = Limits { requests: row.get(0)?, time: None, cost: row.get(1)? };
            Ok((limits, row.get::<_, Option<i64>>(2)?, row.get::<_, Option<String>>(3)?))
        };
        let (limits, deadline, effort) = transaction.query_row(sql, [lead.run], read).map_err(refusal)?;
        let submission = opaque().map_err(|_| "history_unavailable")?;
        let question = Question { submission: &submission, request: "{}", prompt: hire.prompt, persist: false, limits };
        let (key, _) = insert(&transaction, own, &question, Status::Queued, now)?;
        let mut owned = begin(&transaction, key, effort.as_deref(), history, work, now)?;
        // Its time is that of the question. It gets none of its own.
        transaction.execute("UPDATE run SET deadline = ?2 WHERE key = ?1", params![key, deadline]).map_err(refusal)?;
        owned.deadline = deadline;
        let sql = "INSERT INTO helper (run, lead, conversation, number, role, task, grants, revision, first, last, hash) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";
        let Hire { role, task, grants, revision, candidate, .. } = hire;
        let span = |at: fn(&Candidate) -> u64| candidate.map(|candidate| at(candidate) as i64);
        let (first, last) = (span(|candidate| candidate.first), span(|candidate| candidate.last));
        let hash = candidate.map(|candidate| &candidate.hash);
        let values = params![key, lead.run, own, count + 1, role.word(), task, grants, revision, first, last, hash];
        transaction.execute(sql, values).map_err(refusal)?;
        let helper = helpers(&transaction, lead.run)?.pop().ok_or("history_damaged")?;
        transaction.commit().map_err(refusal)?;
        Ok((helper, owned))
    }

    /// Everybody who has helped with this question, in the order in which they began.
    pub fn helpers(&self, lead: i64) -> Result<Vec<Helper>, Refusal> {
        helpers(&self.db, lead)
    }

    /// The questions of a conversation with which somebody has helped.
    pub fn helped(&self, conversation: &Saved) -> Result<Vec<Run>, Refusal> {
        let sql = format!(
            "SELECT {RUN} WHERE run.conversation = ?1 AND run.key IN (SELECT lead FROM helper) ORDER BY run.key"
        );
        let list = self.db.prepare(&sql);
        list.and_then(|mut list| list.query_map([conversation.key], run)?.collect()).map_err(refusal)
    }

    /// Lets somebody go on who had to stop because the question was paused. It has whatever the question may use by now.
    pub fn rejoin(
        &mut self,
        helper: &Helper,
        lead: &Owned,
        tools: impl IntoIterator<Item = Tool>,
    ) -> Result<Reopened, Refusal> {
        let sql = "UPDATE run SET (max_requests, unlimited, cap, deadline) = (SELECT max_requests, unlimited, cap, \
            deadline FROM run WHERE key = ?2 AND generation = ?3 AND status = 'active') WHERE key = ?1 AND status = 'paused' \
            AND EXISTS (SELECT 1 FROM run WHERE key = ?2 AND generation = ?3 AND status = 'active') \
            AND EXISTS (SELECT 1 FROM helper WHERE run = ?1 AND lead = ?2)";
        let values = params![helper.run.key, lead.run, lead.generation];
        if self.db.execute(sql, values).map_err(refusal)? == 0 {
            return Err("not_paused");
        }
        // Somebody can have chosen another one for the question in the meantime.
        let sql = "SELECT effort FROM conversation WHERE key = (SELECT conversation FROM run WHERE key = ?1)";
        let effort: Option<String> = self.db.query_row(sql, [lead.run], |row| row.get(0)).map_err(refusal)?;
        self.extend(&helper.run, &helper.conversation, tools, effort.as_deref(), None, &More::default())
    }

    /// The question of a run in the words of whoever has asked it.
    pub fn asked(&self, run: &Owned) -> Result<Asked, Refusal> {
        Ok(self.asked_in(run.run)?.1)
    }

    /// Also says which run has asked it. One that only has somebody look at an answer is about the question of that answer, with
    /// whatever was added to either of them.
    pub fn asked_in(&self, mut run: i64) -> Result<(i64, Asked), Refusal> {
        let mut asked = self.said_in(run)?;
        while asked.prompt == REVIEW_IT
            && let Some(before) = self.answered_before(run)?
        {
            let later = std::mem::replace(&mut asked, self.said_in(before)?);
            asked.additions.extend(later.additions);
            run = before;
        }
        Ok((run, asked))
    }

    /// The question right before this one, if it is over.
    fn before(&self, run: i64) -> Result<Option<i64>, Refusal> {
        let sql = "SELECT key FROM run WHERE conversation = (SELECT conversation FROM run WHERE key = ?1) AND key < ?1 \
            AND status = 'finished' ORDER BY key DESC LIMIT 1";
        self.db.query_row(sql, [run], |row| row.get(0)).optional().map_err(refusal)
    }

    /// The last question before this one that has an answer. One that was stopped has none, whatever was said by then.
    fn answered_before(&self, run: i64) -> Result<Option<i64>, Refusal> {
        let sql = format!(
            "SELECT key FROM run WHERE conversation = (SELECT conversation FROM run WHERE key = ?1) AND key < ?1 \
            AND {IS_ANSWERED} ORDER BY key DESC LIMIT 1"
        );
        self.db.query_row(&sql, [run], |row| row.get(0)).optional().map_err(refusal)
    }

    /// What the user had said in this conversation before that run. Of a long one that is only the end.
    fn said_before(&self, run: i64) -> Result<Vec<String>, Refusal> {
        const MOST: usize = 32 << 10;
        let (mut all, mut bytes, mut run) = (Vec::new(), 0, run);
        while let Some(before) = self.before(run)? {
            let Asked { prompt, additions, .. } = self.said_in(before)?;
            let said: Vec<_> = std::iter::once(prompt).filter(|text| text != REVIEW_IT).chain(additions).collect();
            bytes += said.iter().map(String::len).sum::<usize>();
            if bytes > MOST {
                break;
            }
            all.extend(said.into_iter().rev());
            run = before;
        }
        all.reverse();
        Ok(all)
    }

    fn said_in(&self, run: i64) -> Result<Asked, Refusal> {
        let prompt = self.db.query_row("SELECT prompt FROM run WHERE key = ?1", [run], |row| row.get(0));
        let prompt = prompt.map_err(refusal)?;
        let additions = self
            .db
            .prepare("SELECT body FROM amendment WHERE run = ?1 ORDER BY key")
            .and_then(|mut list| list.query_map([run], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>());
        Ok(Asked { prompt, additions: additions.map_err(refusal)?, earlier: Vec::new() })
    }

    /// What the user has added to a question since it had so many additions.
    pub fn added_since(&self, run: i64, revision: u32) -> Result<Vec<String>, Refusal> {
        let Asked { additions, .. } = self.said_in(run)?;
        Ok(additions.into_iter().skip(revision as usize).collect())
    }

    /// How many additions a question has, also those that nobody has read yet.
    pub fn revision(&self, run: i64) -> Result<u32, Refusal> {
        let sql = "SELECT count(*) FROM amendment WHERE run = ?1";
        self.db.query_row(sql, [run], |row| row.get(0)).map_err(refusal)
    }

    /// The last thing in this run that somebody could look at as an answer, exactly as it was said. A remark next to a call is
    /// none. But whoever was told right before to write the answer down has done that, however short it is.
    pub fn candidate(&self, run: i64) -> Result<Option<(Candidate, String)>, Refusal> {
        self.last_said(run).map(|latest| latest.answer)
    }

    pub fn last_said(&self, run: i64) -> Result<Latest, Refusal> {
        // If somebody has ended it before there was an answer, its last words are what stands next to a call.
        let sql =
            format!("SELECT conversation, json_extract(work, '$.question'), {IS_ANSWERED} FROM run WHERE key = ?1");
        let read = |row: &Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, bool>(2)?));
        let (conversation, question, is_answered) = self.db.query_row(&sql, [run], read).map_err(refusal)?;
        let mut latest = Latest::default();
        let Some(question) = question else { return Ok(latest) };
        // What somebody has looked at as an answer is one, however short it is.
        let sql = "SELECT last FROM helper WHERE lead = ?1 AND last IS NOT NULL";
        let list = self.db.prepare(sql);
        let known = list.and_then(|mut list| list.query_map([run], |row| row.get(0))?.collect::<Result<Vec<i64>, _>>());
        let known = known.map_err(refusal)?;
        // A new window repeats the question, so only the question of another run is the end of this one.
        let sql = format!(
            "SELECT {ITEM} WHERE conversation = ?1 AND number > ?2 AND kind IN ('model', 'result') \
            AND number < coalesce((SELECT min(json_extract(work, '$.question')) FROM run WHERE conversation = ?1 \
            AND json_extract(work, '$.question') > ?2), 9e18) ORDER BY number DESC"
        );
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let mut rows = list.query(params![conversation, question]).map_err(refusal)?;
        // The few words of the last reply, or of one that a reviewer got, until it shows whether they are what was asked for. This
        // is on record and not kept in mind, because a decision of the user can take until tomorrow.
        let (mut few, mut has_replied, mut was_given, mut was_asked) = (None, false, false, false);
        while let Some(row) = rows.next().map_err(refusal)? {
            let (number, item) = item(row, &[], None)?;
            if let Item::Result { output, .. } = &item {
                if few.is_some() && wants_answer(output) {
                    (latest.answer, latest.is_unclear) = (few, false);
                    break;
                }
                was_given |= begins_review(output);
                // Then it was settled what the words before that are.
                was_asked |= was_given || *output == UNCLEAR;
                continue;
            }
            let text = context::words(&item);
            let (length, is_last) = (text.trim().len(), !has_replied);
            let found = (Candidate { first: number, last: number, hash: hash(&text) }, text);
            let least = if is_answered && is_last { 0 } else { REMARK };
            if length > least || known.contains(&(number as i64)) {
                latest.answer = Some(found);
                break;
            }
            latest.is_passed_over |= !is_last && length > 0 && !was_asked;
            latest.is_unclear |= is_last && length > 0;
            few = ((is_last || was_given) && length > 0).then_some(found);
            (has_replied, was_given) = (true, false);
        }
        Ok(latest)
    }

    /// What there is to look at for whoever leads: its own answer or, if it has none yet, the one to the question right before
    /// this. The question that it is about comes with it, and what the user had said before unless that `stands_alone`.
    pub fn answer_to_review(
        &self,
        lead: &Owned,
        stands_alone: bool,
    ) -> Result<Option<(Asked, Candidate, String)>, Refusal> {
        let (own, now) = (self.candidate(lead.run)?, self.said_in(lead.run)?);
        let (run, found) = match own {
            Some(found) => (lead.run, Some(found)),
            None => match self.answered_before(lead.run)? {
                Some(before) => (before, self.candidate(before)?),
                None => return Ok(None),
            },
        };
        let Some((candidate, text)) = found else { return Ok(None) };
        let (first, mut asked) = self.asked_in(run)?;
        if run != lead.run {
            asked.additions.extend(now.additions);
        }
        if now.prompt == REVIEW_IT || !stands_alone {
            asked.earlier = self.said_before(first)?;
        }
        Ok(Some((asked, candidate, text)))
    }

    /// Whether somebody has looked at something from before this run, such as the answer to an earlier question.
    pub fn is_from_before(&self, run: i64, candidate: &Candidate) -> Result<bool, Refusal> {
        let sql = "SELECT coalesce(json_extract(work, '$.question') > ?2, 0) FROM run WHERE key = ?1";
        self.db.query_row(sql, params![run, candidate.last as i64], |row| row.get(0)).map_err(refusal)
    }

    /// Whether anything was asked in this conversation before.
    pub fn has_earlier(&self, lead: &Owned) -> Result<bool, Refusal> {
        let sql = "SELECT EXISTS (SELECT 1 FROM run WHERE conversation = (SELECT conversation FROM run WHERE key = ?1) \
            AND key < ?1)";
        self.db.query_row(sql, [lead.run], |row| row.get(0)).map_err(refusal)
    }

    /// Notes which answer whoever leads had before it got to read what this helper has found. Only the first time counts.
    pub fn freeze(&self, helper: &Helper, own: &Candidate) -> Result<(), Refusal> {
        let sql = "UPDATE helper SET first = ?2, last = ?3, hash = ?4 WHERE run = ?1 AND hash IS NULL";
        let values = params![helper.run.key, own.first as i64, own.last as i64, own.hash];
        self.db.execute(sql, values).map(drop).map_err(refusal)
    }

    /// Ends somebody who helps and cannot go on by themselves, whoever had them. The question itself goes on.
    pub fn dismiss(&mut self, helper: &Helper, reason: Reason, code: Option<&str>) -> Result<(), Refusal> {
        let recovers = self.recovers;
        let (transaction, now) = self.write()?;
        let sql = "UPDATE run SET generation = generation + 1 WHERE key = ?1 AND status <> 'finished'";
        if transaction.execute(sql, [helper.run.key]).map_err(refusal)? > 0 {
            let sql = "UPDATE dispatch SET state = 'unknown' WHERE run = ?1 AND state = 'sent'";
            transaction.execute(sql, [helper.run.key]).map_err(refusal)?;
            close(&transaction, helper.run.key, helper.conversation.key, reason, code, now, recovers)?;
        }
        transaction.commit().map_err(refusal)
    }

    /// What a helper has said in the end, and whether it had come to an end of its own.
    pub fn report(&self, helper: &Helper) -> Result<(String, bool), Refusal> {
        let sql = "SELECT coalesce(json_extract(work, '$.answer'), ''), status = 'finished' AND reason IN \
            ('answered', 'supported', 'unverified') FROM run WHERE key = ?1";
        let read = |row: &Row<'_>| Ok((row.get::<_, String>(0)?, row.get(1)?));
        let (answer, is_whole) = self.db.query_row(sql, [helper.run.key], read).map_err(refusal)?;
        if is_whole && !answer.trim().is_empty() {
            return Ok((answer, true));
        }
        let conversation = helper.conversation.key;
        let draft = drafted(&self.db, helper.run.key)?;
        let draft = draft.map(|draft| self.said(conversation, draft.first, draft.last)).transpose()?;
        Ok((draft.filter(|text| !text.trim().is_empty()).unwrap_or(answer), false))
    }

    /// Keeps what a helper has found wrong. Only the first time counts.
    pub fn object(&mut self, helper: i64, found: &[(u32, String)], state: State) -> Result<(), Refusal> {
        let (transaction, _) = self.write()?;
        let sql = "INSERT OR IGNORE INTO objection (helper, number, body, state) VALUES (?1, ?2, ?3, ?4)";
        for (number, body) in found {
            transaction.execute(sql, params![helper, number, body, state.word()]).map_err(refusal)?;
        }
        transaction.commit().map_err(refusal)
    }

    /// Everything that was found wrong with answers to this question.
    pub fn objections(&self, lead: i64) -> Result<Vec<Objection>, Refusal> {
        let sql = "SELECT objection.helper, objection.number, body, state, how FROM objection \
            JOIN helper ON helper.run = objection.helper WHERE lead = ?1 ORDER BY helper.number, objection.number";
        let read = |row: &Row<'_>| {
            let state = State::named(&row.get::<_, String>(3)?).unwrap_or(State::Open);
            Ok(Objection { helper: row.get(0)?, number: row.get(1)?, body: row.get(2)?, state, how: row.get(4)? })
        };
        let list = self.db.prepare(sql).and_then(|mut list| list.query_map([lead], read)?.collect());
        list.map_err(refusal)
    }

    /// Says what has become of one of them.
    pub fn answer_objection(&mut self, which: &Objection, state: State, how: &str) -> Result<(), Refusal> {
        let sql = "UPDATE objection SET state = ?3, how = ?4 WHERE helper = ?1 AND number = ?2";
        let values = params![which.helper, which.number, state.word(), how];
        self.db.execute(sql, values).map(drop).map_err(refusal)
    }

    /// Whoever leads says that it has dealt with everything that is still open, and how. Whether that is so shows once somebody
    /// looks at it again, which is what this helper is there for.
    pub fn claim_repairs(&mut self, lead: i64, examiner: i64, how: &str) -> Result<(), Refusal> {
        let sql = "UPDATE objection SET state = 'repair', how = ?3 WHERE state = 'open' AND helper IN (SELECT run FROM helper \
            WHERE lead = ?1 AND conversation = (SELECT conversation FROM helper WHERE run = ?2))";
        self.db.execute(sql, params![lead, examiner, how]).map(drop).map_err(refusal)
    }

    /// The conversations of everybody who has helped here, by their IDs. What their programs have kept goes with this one.
    pub fn hidden(&self, conversation: &Saved) -> Result<Vec<String>, Refusal> {
        let sql = format!(
            "SELECT DISTINCT conversation.id FROM conversation JOIN run ON run.conversation = conversation.key \
            WHERE run.key IN ({HELPING})"
        );
        let list = self.db.prepare(&sql);
        let list = list.and_then(|mut list| list.query_map([conversation.key], |row| row.get(0))?.collect());
        list.map_err(refusal)
    }

    /// What one helper has used, without anybody else.
    pub fn spent_by(&self, helper: &Helper) -> Result<Spent, Refusal> {
        self.spent(&helper.conversation, Some(&helper.run))
    }

    /// What one run has used of what the question may use, whether it leads or helps.
    pub(crate) fn share(&self, run: i64) -> Result<crate::purse::Share, Refusal> {
        let sql = "SELECT count(*), coalesce(sum(coalesce(cost, reserved)), 0), coalesce(max(reserved), 0), \
            total(state IN ('answered', 'unknown') AND cost IS NULL AND (reserved IS NULL OR input IS NOT NULL)) > 0, \
            coalesce(json_extract((SELECT work FROM run WHERE key = ?1), '$.is_overrun'), 0) FROM dispatch WHERE run = ?1";
        let read = |row: &Row<'_>| {
            let (requests, spent, worst) = (row.get(0)?, row.get(1)?, row.get(2)?);
            let (is_uncounted, is_overrun) = (row.get(3)?, row.get(4)?);
            Ok(crate::purse::Share { requests, spent, worst, is_uncounted, is_overrun, ..Default::default() })
        };
        self.db.query_row(sql, [run], read).map_err(refusal)
    }

    fn said(&self, conversation: i64, first: u64, last: u64) -> Result<String, Refusal> {
        let sql = format!(
            "SELECT {ITEM} WHERE conversation = ?1 AND number BETWEEN ?2 AND ?3 AND kind = 'model' ORDER BY number"
        );
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let mut rows = list.query(params![conversation, first as i64, last as i64]).map_err(refusal)?;
        let mut text = String::new();
        while let Some(row) = rows.next().map_err(refusal)? {
            let words = context::words(&item(row, &[], None)?.1);
            if !words.is_empty() {
                text += if text.is_empty() { "" } else { "\n\n" };
                text += &words;
            }
        }
        Ok(text)
    }
}

/// Names a text by what is in it.
fn hash(text: &str) -> String {
    let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, text.as_bytes());
    hash.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn helpers(db: &Connection, lead: i64) -> Result<Vec<Helper>, Refusal> {
    type Line = (i64, i64, u32, String, String, String, u32, Option<Candidate>, Option<i64>, bool);
    let sql = "SELECT run, conversation, number, role, task, grants, revision, first, last, hash, ended, told IS NOT NULL \
        FROM helper WHERE lead = ?1 ORDER BY number";
    let read = |row: &Row<'_>| -> rusqlite::Result<Line> {
        let number = |index| row.get::<_, Option<i64>>(index).map(|number| number.map(i64::unsigned_abs));
        let candidate = number(7)?.zip(number(8)?).zip(row.get::<_, Option<String>>(9)?);
        let candidate = candidate.map(|((first, last), hash)| Candidate { first, last, hash });
        let (role, task, grants) = (row.get(3)?, row.get(4)?, row.get(5)?);
        let (key, conversation, number) = (row.get(0)?, row.get(1)?, row.get(2)?);
        Ok((key, conversation, number, role, task, grants, row.get(6)?, candidate, row.get(10)?, row.get(11)?))
    };
    let lines = db.prepare(sql).and_then(|mut list| list.query_map([lead], read)?.collect::<Result<Vec<_>, _>>());
    let whole = |line: Line| {
        let (key, conversation, number, role, task, grants, revision, candidate, ended, is_told) = line;
        let run = db.query_row(&format!("SELECT {RUN} WHERE run.key = ?1"), [key], run).map_err(refusal)?;
        let sql = format!("SELECT {SAVED} FROM conversation WHERE key = ?1");
        let conversation = db.query_row(&sql, [conversation], saved).map_err(refusal)?;
        let role = Role::named(&role).ok_or("history_damaged")?;
        Ok(Helper { run, lead, conversation, number, role, task, grants, revision, candidate, ended, is_told })
    };
    lines.map_err(refusal)?.into_iter().map(whole).collect()
}

/// Whoever leads has read what came of these. That stays, however often somebody says it again.
pub(super) fn tell(db: &Connection, lead: i64, told: &[i64], now: i64) -> Result<(), Refusal> {
    let sql = "UPDATE helper SET told = ?3 WHERE run = ?1 AND lead = ?2 AND told IS NULL";
    told.iter().try_for_each(|run| db.execute(sql, params![run, lead, now]).map(drop).map_err(refusal))
}

/// Ends everybody who still helps with this question. Nobody works on it any more, and nobody begins again by themselves.
/// If a request of theirs has no known end, that stays on record.
pub(super) fn dismiss(db: &Connection, lead: i64, reason: Reason, now: i64, recovers: bool) -> Result<(), Refusal> {
    let sql = "SELECT run.key, run.conversation, EXISTS (SELECT 1 FROM dispatch WHERE run = run.key AND state = 'sent') \
        FROM helper JOIN run ON run.key = helper.run WHERE lead = ?1 AND status <> 'finished'";
    let read = |row: &Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, bool>(2)?));
    let open = db.prepare(sql).and_then(|mut list| list.query_map([lead], read)?.collect::<Result<Vec<_>, _>>());
    for (run, conversation, is_sent) in open.map_err(refusal)? {
        db.execute("UPDATE run SET generation = generation + 1 WHERE key = ?1", [run]).map_err(refusal)?;
        let sql = "UPDATE dispatch SET state = 'unknown' WHERE run = ?1 AND state = 'sent'";
        db.execute(sql, [run]).map_err(refusal)?;
        let code = Some("request_unresolved").filter(|_| is_sent && reason == Reason::Interrupted);
        close(db, run, conversation, reason, code, now, recovers)?;
    }
    Ok(())
}
