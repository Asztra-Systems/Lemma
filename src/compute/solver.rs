//! The tool for a question that somebody has turned into a formula. A solver looks for a solution, or for a proof that there is
//! none. What it says is a claim: the model only hears of a result once a checker of Lemma has accepted the solution or
//! the proof. Whether the formula says what the question is about is something that nobody here can know.

use std::fs::{self, File};
use std::io::Read as _;
use std::time::Duration;

use lemma_exec::Status;
use lemma_exec::place::sum;
use serde::Deserialize;
use serde_json::{Value, json};

use super::ended::End;
use super::evidence::{Job, Verdict};
use super::lab::{Bench, Kept, Record, adapter, halted};
use super::local::{Compute, Work};
use super::sandbox::{Limits, Ran, hex};
use super::sat::dimacs::{Dropped, Fault, Formula};
use super::sat::programs::{self, Claim, FORMULA, PROOF, SOLUTION, SOLVER, Task};
use super::sat::{self, MOST, TEXT};
use super::wanted::is_id;
use super::{About, CADICAL, Ceiling, Output, SOLVE, Step, Trouble, Waiting, unavailable, undecided};
use crate::engine::{Checked, Done, Reply};

const UNREADABLE: &str = "Not run. This takes either `formula`, the ID of a kept DIMACS file such as art-0123456789ab, or `clauses`, \
    lists of whole numbers without 0, and besides that `meaning` with at most 2,000 characters, `seconds` from 1 to 3600, \
    `memory_gb` from 1 to 8, `proof_megabytes` from 1 to 4096 and `seed` from 0 to 2000000000.";
/// What its records are called.
pub const KIND: &str = "cadical";
/// So many true variables a model gets to read. The others are in the file.
const TOLD: usize = 1_000;
/// A larger solution is not read for that.
const SMALL: u64 = 256 << 10;

/// What a model has asked for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    formula: String,
    clauses: Vec<Vec<i64>>,
    meaning: String,
    seconds: u64,
    memory_gb: u64,
    proof_megabytes: u64,
    seed: u32,
}

impl Wanted {
    pub fn read(arguments: &str) -> Result<Self, &'static str> {
        let wanted: Self = serde_json::from_str(arguments).map_err(|_| UNREADABLE)?;
        let is_readable = wanted.formula.is_empty() != wanted.clauses.is_empty()
            && (wanted.formula.is_empty() || is_id(&wanted.formula))
            && wanted.meaning.chars().count() <= 2_000
            && (1..=3_600).contains(&wanted.seconds)
            && (1..=8).contains(&wanted.memory_gb)
            && (1..=4_096).contains(&wanted.proof_megabytes)
            && wanted.seed <= 2_000_000_000;
        if is_readable { Ok(wanted) } else { Err(UNREADABLE) }
    }

    pub fn within(self, ceiling: Ceiling) -> Self {
        let (seconds, memory_gb) = (self.seconds.min(ceiling.seconds), self.memory_gb.min(ceiling.cpp_gb()));
        Self { seconds, memory_gb, ..self }
    }

    /// The kept file with the formula, if it is not written out here.
    pub fn file(&self) -> Option<&str> {
        Some(&*self.formula).filter(|formula| !formula.is_empty())
    }

    /// How much it may leave for good: a proof, and the formula as Lemma writes it. How long that will be is not known before
    /// somebody has read the file.
    pub fn leaves(&self) -> u64 {
        let numbers = self.clauses.iter().map(|clause| clause.len() as u64 + 1).sum::<u64>();
        let text = if self.formula.is_empty() { longest(numbers) } else { TEXT };
        (self.proof_megabytes << 20) + text
    }

    /// Whether an earlier call has had at least as much of everything, with the same seed.
    fn is_within(&self, earlier: &Value) -> bool {
        let had = |name: &str, now: u64| earlier["asked"][name].as_u64().is_some_and(|before| before >= now);
        let all = [("seconds", self.seconds), ("memory_gb", self.memory_gb), ("proof_megabytes", self.proof_megabytes)];
        earlier["seed"] == self.seed && all.into_iter().all(|(name, now)| had(name, now))
    }

    fn given(&self) -> Vec<String> {
        Some(self.formula.clone()).filter(|id| !id.is_empty()).into_iter().collect()
    }

    fn limits(&self, wall_ms: u64) -> Limits {
        Limits {
            wall_ms,
            // It has one thread, so this never comes first.
            cpu_ms: 3_600_000,
            memory: self.memory_gb << 30,
            processes: 1,
            output: 64 << 10,
            disk: 1 << 20,
            files: 10,
        }
    }
}

/// How long the text of so many numbers can be, see [`TEXT`].
fn longest(numbers: u64) -> u64 {
    (9 * numbers + 64).min(TEXT)
}

/// What the solver works on, once it is written.
struct Ready {
    bench: Bench,
    /// SHA-256 of the text.
    hash: String,
    /// The file that was given, if it is this text byte for byte.
    same: Option<String>,
    dropped: Dropped,
    variables: u32,
    clauses: usize,
}

impl Ready {
    /// How the text differs from what was given. Whoever has written the file does not know the numbers of its clauses here.
    fn note(&self, wanted: &Wanted) -> String {
        let is_own = !wanted.formula.is_empty() && self.same.is_none();
        match (is_own, self.dropped.words()) {
            (false, None) => String::new(),
            (false, Some(left)) => format!(" `formula` leaves out {left}."),
            (true, None) => " `formula` is Lemma's own text of the file that was given.".into(),
            (true, Some(left)) => format!(" `formula` is Lemma's own text of the file that was given, without {left}."),
        }
    }
}

/// What the solver claims, and the formula and the file that has to show it.
struct Solved {
    claim: Claim,
    files: [String; 2],
    /// See [`Ready::note`].
    note: String,
    time: Duration,
    /// What it has left now. Nothing if this is from before and the solver has not run again for it.
    kept: Option<Vec<Kept>>,
    /// Somebody had an answer about this formula before.
    is_known: bool,
}

/// What had happened around the solver by the time it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    Nobody,
    /// Somebody has stopped it.
    User,
    /// Somebody has taken back the permission.
    Permission,
    /// The time for the question is over.
    Time,
}

/// What there is to say if nobody has confirmed anything.
struct Answer {
    status: &'static str,
    outcome: &'static str,
    about: String,
    why: Option<&'static str>,
    /// What the solver claims.
    says: Option<&'static str>,
    time: Duration,
    kept: Vec<Kept>,
    /// The IDs of the files, also if they are from before.
    files: Vec<(&'static str, String)>,
    is_known: bool,
}

impl Answer {
    fn new(status: &'static str, outcome: &'static str, about: impl Into<String>) -> Self {
        let (kept, files) = (Vec::new(), Vec::new());
        let (why, says, time) = (None, None, Duration::ZERO);
        Self { status, outcome, about: about.into(), why, says, time, kept, files, is_known: false }
    }

    fn unavailable(trouble: &Trouble) -> Self {
        let about = format!("{} {}", unavailable(trouble.code), trouble.more).trim_end().to_owned();
        Self { why: Some(trouble.code), ..Self::new("unavailable", "unavailable", about) }
    }

    fn served(self) -> Done {
        let mut event = event(self.outcome, self.time, &self.kept);
        let mut told = json!({"status": self.status, "about": self.about});
        if self.status == "unknown" {
            told["reason"] = self.outcome.into();
        }
        if let Some(why) = self.why {
            (event["why"], told["why"]) = (why.into(), why.into());
        }
        if let Some(says) = self.says {
            (event["says"], told["solver_says"]) = (says.into(), says.into());
        }
        for (role, id) in self.files {
            told[role] = id.into();
        }
        let failed = self.status == "unavailable";
        let (event, output) = (event.to_string(), told.to_string());
        Done::Served(Reply { event, output, failed, is_work: false, is_known: self.is_known, picture: None })
    }
}

/// What people read about a search, and what it has left for good.
fn event(outcome: &str, time: Duration, kept: &[Kept]) -> Value {
    let mut event = json!({"event": "tool", "tool": SOLVE.name, "outcome": outcome, "ms": time.as_millis() as u64});
    if !kept.is_empty() {
        event["kept"] = kept.iter().map(|one| json!([one.name, one.bytes])).collect();
    }
    event
}

fn storage<T>(_: T) -> Trouble {
    Trouble::new("storage")
}

impl Compute {
    /// Returns nothing if it has not begun and somebody has to look at it again.
    pub(super) fn solve(&self, work: &Work<'_>, wanted: &Wanted) -> Option<Done> {
        self.tell(Step::Running(CADICAL));
        let trouble = |trouble: Trouble| {
            if trouble.code == "stopped" && work.is_put_off() {
                return None;
            }
            self.heed(trouble.code);
            Some(match trouble.code {
                "stopped" => {
                    let end = End::before(&trouble, self.is_withdrawn(), work.control.cancel().tripped());
                    Answer::new("unknown", end.outcome, end.about).served()
                }
                _ => Answer::unavailable(&trouble).served(),
            })
        };
        let ready = match self.write_formula(work, wanted) {
            Ok(ready) => ready,
            Err(found) => return trouble(found),
        };
        let whence = self.whence(work);
        let before = self.lab.solved(&whence, KIND, &ready.hash);
        let is_same = |parameters: &Value| {
            parameters["seed"] == json!(wanted.seed) && parameters["meaning"] == json!(wanted.meaning)
        };
        let note = ready.note(wanted);
        // Whoever asks for the same again gets the same files, but only if the formula is still this one. The checker says about
        // them what it has said.
        let done = before.iter().filter(|(job, _)| is_same(&job.parameters)).find_map(|(job, made)| {
            let find = |name: &str| made.iter().find(|one| one.name == name && one.gone.is_none());
            // If it was given in exactly this form, nothing else was kept of it.
            let formula = find(FORMULA).filter(|one| one.hash == ready.hash).map(|one| one.id.clone());
            let formula = formula.or(ready.same.clone())?;
            let one =
                find(SOLUTION).map(|one| (one, Claim::Solution)).or(find(PROOF).map(|one| (one, Claim::NoSolution)));
            one.map(|(one, claim)| (claim, [formula, one.id.clone()], job.ms))
        });
        if let Some((claim, files, ms)) = done {
            let time = Duration::from_millis(ms.unwrap_or_default());
            let solved = Solved { claim, files, note: note.clone(), time, kept: None, is_known: false };
            let looked = self.look(work, &solved);
            // If somebody has removed or changed one of them since, the solver makes it again.
            let is_lost =
                |trouble: &Trouble| matches!(trouble.code, "artifact_unknown" | "artifact_gone" | "artifact_damaged");
            if !looked.as_ref().is_err_and(is_lost) {
                return Some(self.confirm(work, solved, looked));
            }
            self.tell(Step::Running(CADICAL));
        }
        let earlier = |is_it: &dyn Fn(&Job) -> bool| {
            before.iter().any(|(job, _)| job.run == whence.run && job.revision == whence.revision && is_it(job))
        };
        // Whoever has an answer about this formula learns nothing from another one, and whoever has looked for one with as much of
        // everything learns nothing from finding none.
        let is_answered = earlier(&|job| job.outcome == "completed");
        let is_tried = earlier(&|job| job.outcome != "cancelled" && wanted.is_within(&job.parameters));
        let same = ready.same.clone();
        let (time, found, kept, missing) = match self.run_solver(work, wanted, ready) {
            Ok(done) => done,
            Err(found) => return trouble(found),
        };
        self.count(work, &kept);
        let id = |name: &str| kept.iter().find(|one| one.name == name).map(|one| one.id.clone());
        let formula = id(FORMULA).or(same);
        let witness = match found {
            Ok(Claim::Solution) => id(SOLUTION),
            Ok(Claim::NoSolution) => id(PROOF),
            Err(_) => None,
        };
        if let (Ok(claim), Some(formula), Some(witness)) = (&found, &formula, witness) {
            let (claim, files) = (*claim, [formula.clone(), witness]);
            let solved = Solved { claim, files, note, time, kept: Some(kept), is_known: is_answered };
            let looked = self.look(work, &solved);
            return Some(self.confirm(work, solved, looked));
        }
        let answer = match found {
            Err(answer) => answer,
            Ok(Claim::NoSolution) if missing.iter().any(|(_, why)| *why == "too_large") => {
                unknown("proof_limit", large(wanted))
            }
            Ok(claim) => {
                let says = words(claim);
                let about = format!(
                    "The solver says that the formula is {says}, but what shows it could not be kept. So nobody can confirm that, and \
                        it is no evidence."
                );
                Answer { says: Some(says), ..Answer::new("unconfirmed", "unconfirmed", about) }
            }
        };
        let is_known = is_answered || is_tried;
        let about = answer.about + if formula.is_some() { &note } else { "" };
        let files = formula.map(|id| ("formula", id)).into_iter().collect();
        Some(Answer { about, time, kept, files, is_known, ..answer }.served())
    }

    /// Reads the formula and writes the one text of it that the solver and the checkers get.
    fn write_formula(&self, work: &Work<'_>, wanted: &Wanted) -> Result<Ready, Trouble> {
        let halt = &work.halt;
        if let Some(why) = self.install.missing() {
            return Err(Trouble::new(why));
        }
        let given = wanted.given();
        let (formula, dropped, before) = match &*given {
            [id] => {
                let (file, hash) = self.lab.open(id, halt)?;
                let (formula, dropped) = sat::read(&file, halt)?;
                (formula, dropped, Some(hash))
            }
            _ => match Formula::from_lists(&wanted.clauses, MOST) {
                Ok((formula, dropped)) => (formula, dropped, None),
                Err(Fault::Form(why)) => return Err(Trouble::new("formula_unfit").with(why)),
                Err(Fault::Storage) => return Err(Trouble::new("storage")),
            },
        };
        let (variables, clauses) = (formula.variables(), formula.count());
        let numbers = formula.clauses().map(<[i32]>::len).sum::<usize>() + clauses;
        let output = |name: &str, megabytes: u64| Output { name: name.into(), megabytes };
        let outputs = [
            output(FORMULA, longest(numbers as u64).div_ceil(1 << 20)),
            output(SOLUTION, longest(variables.into()).div_ceil(1 << 20) + 1),
            output(PROOF, wanted.proof_megabytes),
        ];
        let mut bench = self.lab.prepare(&given, &outputs, halt)?;
        let (place, _) = bench.exit().ok_or(Trouble::new("storage"))?;
        let [from, to] = ["in", "work"].map(|name| place.join(name));
        fs::create_dir(&from).and_then(|()| fs::create_dir(&to)).map_err(storage)?;
        let file = from.join(FORMULA);
        let written = File::create_new(&file).and_then(|to| formula.write(halt.under(to)));
        halt.check()?;
        written.map_err(storage)?;
        let hash = hex(&File::open(&file).and_then(|mut file| sum(&mut file)).map_err(storage)?);
        // What is there already in exactly this form is not kept twice.
        let same = given.into_iter().next().filter(|_| before.as_ref() == Some(&hash));
        bench.expect(if same.is_some() { &[SOLUTION, PROOF] } else { &[FORMULA, SOLUTION, PROOF] });
        bench.has_own(FORMULA);
        Ok(Ready { bench, hash, same, dropped, variables, clauses })
    }

    /// Runs the solver and keeps what it has left. That can be a claim with a solution or a proof, or why there is none.
    #[expect(clippy::type_complexity, reason = "one caller, which takes it apart")]
    fn run_solver(
        &self,
        work: &Work<'_>,
        wanted: &Wanted,
        ready: Ready,
    ) -> Result<(Duration, Result<Claim, Answer>, Vec<Kept>, Vec<(String, &'static str)>), Trouble> {
        let programs = self.install.solver().map_err(Trouble::new)?;
        let Ready { mut bench, hash, dropped, variables, clauses, .. } = ready;
        let (place, _) = bench.exit().ok_or(Trouble::new("storage"))?;
        let place = place.to_owned();
        let limits = wanted.limits(work.wall_ms(wanted.seconds));
        let given = wanted.given().pop();
        let record = Record {
            kind: KIND,
            program: None,
            parameters: json!({"formula": hash, "given": given, "meaning": wanted.meaning, "seed": wanted.seed,
                "asked": {"seconds": wanted.seconds, "memory_gb": wanted.memory_gb,
                    "proof_megabytes": wanted.proof_megabytes},
                "options": programs::options(wanted.seed), "variables": variables,
                "clauses": clauses, "left_out": {"literals": dropped.literals, "clauses": dropped.clauses}}),
            environment: json!({"solver": SOLVER, "cadical": programs.solver_hash}),
        };
        self.lab.begin(&mut bench, &self.whence(work), record, &limits)?;
        let [from, to] = ["in", "work"].map(|name| place.join(name));
        let id = place.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        let bytes = (wanted.proof_megabytes << 20) + longest(variables.into());
        let task = Task { id, seed: wanted.seed, limits, bytes };
        let ran = programs.solve(&self.install, &from, &to, task, &work.halt).map_err(storage)?;
        ran.trouble().into_iter().for_each(|code| self.heed(code));
        let by = match work.left() {
            _ if self.is_withdrawn() => By::Permission,
            _ if work.halt.cancel.tripped() => By::User,
            Some(left) if left.is_zero() => By::Time,
            _ => By::Nobody,
        };
        let found = programs::claimed(&ran, &to).ok_or_else(|| unanswered(wanted, &ran, by));
        let witness = match found {
            Ok(Claim::Solution) => Some(SOLUTION),
            Ok(Claim::NoSolution) => Some(PROOF),
            Err(_) => None,
        };
        // A part of a proof is nothing. The formula is something also if nobody knows an answer.
        let names: Vec<_> =
            Some(FORMULA).filter(|_| ran.status != Status::Refused).into_iter().chain(witness).collect();
        for (folder, name) in [(&from, FORMULA)].into_iter().chain(witness.map(|name| (&to, name))) {
            // Whatever is not there afterwards was not kept, and that is said.
            let _ = fs::rename(folder.join(name), place.join(name));
        }
        bench.expect(&names);
        let outcome = found.as_ref().map_or_else(|answer| answer.outcome, |_| "completed");
        let said = String::from_utf8_lossy(&ran.stderr[..ran.stderr.len().min(500)]).into_owned();
        let printed = json!({"says": found.as_ref().ok().map(|claim| words(*claim)), "stderr": said});
        let code = ran.code.map(|code| code.to_string());
        let (kept, missing) = self.lab.end(bench, &ran, outcome, code, printed);
        Ok((ran.time, found, kept, missing))
    }

    /// Has a checker look at what the solver claims.
    fn look(&self, work: &Work<'_>, solved: &Solved) -> Result<(Verdict, bool), Trouble> {
        self.tell(Step::Checking);
        let adapter = adapter(checker(solved.claim).0).ok_or(Trouble::new("solver_missing"))?;
        self.lab.check(adapter, &solved.files, &self.whence(work), false, &work.halt)
    }

    /// Says what has come of that.
    fn confirm(&self, work: &Work<'_>, solved: Solved, looked: Result<(Verdict, bool), Trouble>) -> Done {
        let (name, role) = checker(solved.claim);
        let says = words(solved.claim);
        let unconfirmed = |why: &str| {
            format!(
                "The solver says that the formula is {says}, and nobody has confirmed that, so it is no evidence. {why} `verify` \
                    with `{name}` can check these files again.{}",
                solved.note
            )
        };
        let why = match looked {
            Ok((verdict, is_new)) if verdict.verdict == "accepted" => {
                return self.confirmed(work, solved, verdict, is_new);
            }
            // This counts like any other check that has failed, whoever has asked for it.
            Ok((verdict, is_new)) if verdict.verdict == "rejected" => {
                let why = verdict.why.unwrap_or_default();
                let about = unconfirmed(&format!("The checker has refused its {role}: {why}."));
                let summary = format!("{CADICAL} says that the formula is {says}. {} Not so: {why}.", verdict.claim);
                let event = solved.event();
                let Solved { files: [formula, witness], is_known, .. } = solved;
                let mut output =
                    json!({"status": "unconfirmed", "about": about, "solver_says": says, "formula": formula});
                output[role] = witness.into();
                let (output, is_known) = (output.to_string(), is_known || !is_new);
                let (accepted, evidence) = (false, None);
                return Done::Checked(event, Checked { accepted, evidence, summary, output, failed: false, is_known });
            }
            Ok((verdict, _)) => {
                let why = verdict.why.unwrap_or_default();
                self.heed_checker(&why);
                undecided(&why)
            }
            Err(trouble) => {
                self.heed(trouble.code);
                match trouble.code {
                    "stopped" => "The check was stopped before it could end.".into(),
                    code => {
                        let why = unavailable(code).trim_start_matches("Not run. ");
                        format!("{why} {}", trouble.more).trim_end().to_owned()
                    }
                }
            }
        };
        let about = unconfirmed(&why);
        let Solved { files: [formula, witness], time, kept, is_known, .. } = solved;
        // Nobody learns anything from the same files again if nobody confirms them this time either.
        let is_known = is_known || kept.is_none();
        let (kept, files) = (kept.unwrap_or_default(), vec![("formula", formula), (role, witness)]);
        Answer { says: Some(says), time, kept, files, is_known, ..Answer::new("unconfirmed", "unconfirmed", about) }
            .served()
    }

    fn confirmed(&self, work: &Work<'_>, solved: Solved, verdict: Verdict, is_new: bool) -> Done {
        let event = solved.event();
        let Solved { claim, files: [formula, witness], note, time, kept, is_known } = solved;
        let mut about =
            "Cite this evidence only for this claim. What `meaning` says is on record as nobody's finding.".to_owned();
        if kept.is_none() {
            about += " This is from an earlier call that asked for the same, so the solver has not run again.";
        }
        about += &note;
        let mut output = json!({"status": words(claim), "evidence": verdict.id, "claim": verdict.claim,
            "not_checked": verdict.assumes, "formula": formula, "solver_seconds": time.as_millis() as f64 / 1e3,
            "about": about});
        match claim {
            Claim::NoSolution => output["proof"] = witness.into(),
            Claim::Solution => {
                if let Some(all) = self.true_variables(work, &witness) {
                    output["true_variables"] = all[..all.len().min(TOLD)].into();
                    if all.len() > TOLD {
                        output["more_true_variables"] = (all.len() - TOLD).into();
                    }
                }
                output["solution"] = witness.into();
            }
        }
        let (evidence, summary, output) = (Some(verdict.id), verdict.claim, output.to_string());
        let is_known = is_known || !is_new;
        Done::Checked(event, Checked { accepted: true, evidence, summary, output, failed: false, is_known })
    }

    /// Those that a solution names as true, if it is not long.
    fn true_variables(&self, work: &Work<'_>, id: &str) -> Option<Vec<u32>> {
        let (file, _) = self.lab.open(id, &work.halt).ok()?;
        if file.metadata().ok()?.len() > SMALL {
            return None;
        }
        let mut text = String::new();
        (&file).read_to_string(&mut text).ok()?;
        Some(named(&text))
    }

    /// What somebody has to know who decides about this.
    pub(super) fn show_solver(&self, about: About, wanted: &Wanted) -> Waiting {
        let what = match &*wanted.given() {
            [] => {
                let lines: Vec<_> = wanted.clauses.iter().map(|clause| json!(clause).to_string()).collect();
                format!("Its clauses:\n{}", lines.join("\n"))
            }
            given => format!("Its formula: {}", self.lab.describe(given).join(", ")),
        };
        let mut notes = vec![format!(
            "Lemma keeps the formula and what comes of it for good, until you remove it: a solution, or a proof of up to {} MB.",
            wanted.proof_megabytes
        )];
        notes.extend(self.unasked());
        Waiting {
            who: None,
            about,
            language: CADICAL,
            code: format!("{}\n\n{what}", wanted.meaning.trim()),
            seconds: wanted.seconds,
            memory: wanted.memory_gb << 30,
            has_inputs: !wanted.formula.is_empty(),
            is_own: true,
            notes,
            getting: super::Getting::default(),
        }
    }

    /// Nobody knows any more what has come of it.
    pub(super) fn lost_solver(kept: Vec<Kept>) -> Done {
        let about = "This search was interrupted before anybody had confirmed a result. It was not run again. A new call with the same \
            arguments goes on with what was kept, or else searches once more.";
        let role = |name: &str| match name {
            FORMULA => Some("formula"),
            SOLUTION => Some("solution"),
            PROOF => Some("proof"),
            _ => None,
        };
        let files = kept.iter().filter_map(|one| Some((role(&one.name)?, one.id.clone()))).collect();
        Answer { files, ..unknown("lost", about) }.served()
    }
}

impl Solved {
    /// What people read about the search itself, if there was one just now.
    fn event(&self) -> Option<String> {
        self.kept.as_ref().map(|kept| event("completed", self.time, kept).to_string())
    }
}

/// The variables that a solution names as true, once the checker has accepted it. That does not read comments either.
fn named(solution: &str) -> Vec<u32> {
    let lines = solution.lines().filter(|line| !line.starts_with('c'));
    lines
        .flat_map(str::split_whitespace)
        .filter_map(|word| word.parse().ok())
        .filter(|variable| *variable > 0)
        .collect()
}

/// Which checker looks at what the solver claims, and what it calls the file that has to show it.
fn checker(claim: Claim) -> (&'static str, &'static str) {
    match claim {
        Claim::Solution => ("assignment", "solution"),
        Claim::NoSolution => ("refutation", "proof"),
    }
}

/// Why there is no answer. Nothing follows from any of these about the formula.
fn unanswered(wanted: &Wanted, ran: &Ran, by: By) -> Answer {
    let is_question = by == By::Time && ran.time.as_secs() < wanted.seconds;
    let stopped = || match by {
        By::Permission => {
            unknown("permission_withdrawn", "The user has taken back the permission while the solver was running.")
        }
        _ => unknown("cancelled", "The user has stopped this."),
    };
    let late = || {
        let about = match is_question {
            true => "The solver was ended because the time for the question is over.".into(),
            false => format!("The solver was ended after {} seconds without an answer.", wanted.seconds),
        };
        unknown("time_limit", about)
    };
    match halted(ran) {
        // Nothing of it has run. In every other case something has, whatever has become of it.
        Some(code) if ran.status == Status::Refused => Answer::unavailable(&Trouble::new(code)),
        Some("cancelled") => stopped(),
        Some("time_limit" | "cpu_limit") => late(),
        Some("disk_limit") if ran.why == Some("disk_low") => Answer {
            why: Some("disk_low"),
            ..unknown("disk_limit", "The solver was ended because this disk is nearly full.")
        },
        Some("disk_limit") => unknown("proof_limit", large(wanted)),
        // It takes more and more until it gets no more, and then Windows ends it with a code of its own.
        None if ran.peak_memory >= wanted.limits(1).memory / 100 * 95 => unknown(
            "memory_limit",
            format!("The solver needed more than the {} GiB of memory that it may use.", wanted.memory_gb),
        ),
        None | Some("output_limit") => Answer {
            status: "failed",
            ..unknown(
                "failed",
                "The solver has ended in a way that it has no answer for. That is a mistake of it or of Lemma.",
            )
        },
        // It was done, and somebody has ended it before all that it had said was here.
        Some(_) if ran.is_short() && matches!(by, By::User | By::Permission) => stopped(),
        Some(_) if ran.is_short() && is_question => late(),
        Some(_) if ran.status == Status::Exited => {
            unknown("lost", "The solver has ended, but nobody knows whether everything that it has said is here.")
        }
        Some(_) => unknown("lost", "Nobody knows how the solver has ended. It was not run again."),
    }
}

fn unknown(outcome: &'static str, about: impl Into<String>) -> Answer {
    let about = format!("{} Nothing follows from this about the formula, in either direction.", about.into());
    Answer::new("unknown", outcome, about)
}

fn large(wanted: &Wanted) -> String {
    format!(
        "What the solver has written became larger than the {} MB that its proof may have, so there is no result.",
        wanted.proof_megabytes
    )
}

fn words(claim: Claim) -> &'static str {
    match claim {
        Claim::Solution => "satisfiable",
        Claim::NoSolution => "unsatisfiable",
    }
}

#[cfg(test)]
mod tests {
    use super::super::ended::tests::ran;
    use super::*;

    fn good() -> Value {
        json!({"formula": "", "clauses": [[1, 2], [-1]], "meaning": "x1: the light is on", "seconds": 60,
            "memory_gb": 2, "proof_megabytes": 100, "seed": 0})
    }

    /// Whoever had looked for its numbers in a comment as well would name a variable that no checker has seen.
    #[test]
    fn what_a_solution_names_is_what_the_checker_reads() {
        assert_eq!(named("c 2 the light is on\ns SATISFIABLE\nv 1 -2 3\nv -4 0\nc 4\n"), [1, 3]);
        assert_eq!(named("s SATISFIABLE\r\nv 10 0\r\n"), [10]);
        assert!(named("s SATISFIABLE\nv 0\n").is_empty());
    }

    /// "Not run" is only for a solver that has not begun, and "stopped" only for what somebody has stopped.
    #[test]
    fn an_end_without_an_answer_is_told_as_it_was() {
        use By::{Nobody, Permission, Time, User};
        use Status::{Cancelled, CpuLimit, DiskLimit, Exited, Lost, OutputLimit, Refused, WallLimit};
        let wanted = Wanted::read(&good().to_string()).unwrap();
        let forced = Some("cleanup_forced");
        for (status, code, why, by, outcome, says) in [
            (Refused, None, Some("elevated"), Nobody, "unavailable", "Not run. Lemma runs nothing while it has"),
            (Refused, None, None, User, "unavailable", "Not run. The isolation"),
            (Cancelled, None, None, User, "cancelled", "The user has stopped this."),
            (Cancelled, None, None, Permission, "permission_withdrawn", "taken back the permission"),
            (WallLimit, None, None, Nobody, "time_limit", "after 60 seconds"),
            (WallLimit, None, None, Time, "time_limit", "the time for the question is over"),
            (CpuLimit, None, None, Nobody, "time_limit", "after 60 seconds"),
            (DiskLimit, None, None, Nobody, "proof_limit", "larger than the 100 MB that its proof may have"),
            (DiskLimit, None, Some("disk_low"), Nobody, "disk_limit", "this disk is nearly full"),
            (OutputLimit, None, None, Nobody, "failed", "a mistake of it or of Lemma"),
            (Exited, Some(3), None, Nobody, "failed", "a mistake of it or of Lemma"),
            // It was done, and the rest of it had to be ended.
            (Exited, Some(20), forced, Nobody, "lost", "whether everything that it has said is here"),
            (Exited, Some(20), forced, User, "cancelled", "The user has stopped this."),
            (Exited, Some(20), forced, Permission, "permission_withdrawn", "taken back the permission"),
            (Exited, Some(20), forced, Time, "time_limit", "the time for the question is over"),
            (Lost, None, None, Nobody, "lost", "Nobody knows how the solver has ended"),
        ] {
            let ended = ran(status, code, why);
            assert_eq!(programs::claimed(&ended, std::path::Path::new("")), None);
            let answer = unanswered(&wanted, &ended, by);
            let is_told = answer.outcome == outcome && answer.about.contains(says);
            assert!(is_told, "{status:?} {why:?} {by:?}: {} {}", answer.outcome, answer.about);
            assert_eq!(answer.about.contains("Not run"), status == Refused, "{}", answer.about);
            assert_eq!(answer.about.contains("Nothing follows from this"), status != Refused, "{}", answer.about);
            let Done::Served(reply) = answer.served() else { unreachable!() };
            let line = super::super::line(&reply.event).unwrap();
            let line = line.strip_prefix(CADICAL).map_or(&*line, str::trim_start);
            let people = match outcome {
                "unavailable" => "did not run. ",
                "cancelled" => "stopped",
                "permission_withdrawn" => "stopped · no longer allowed",
                "time_limit" => "stopped · time limit reached",
                "proof_limit" => "stopped · its proof became too large",
                "disk_limit" => "stopped · this disk is nearly full",
                "failed" => "failed · it gave no answer",
                _ => "The search with CaDiCaL was interrupted before its result was confirmed. It was not run again.",
            };
            assert!(line.starts_with(people), "{outcome}: {line}");
        }
        let unclean = Ran { is_clean: false, ..ran(Exited, Some(20), None) };
        assert_eq!(unanswered(&wanted, &unclean, Nobody).outcome, "lost");
        let full = Ran { peak_memory: 2 << 30, ..ran(Exited, Some(3), None) };
        assert_eq!(unanswered(&wanted, &full, Nobody).outcome, "memory_limit");
    }

    #[test]
    fn a_model_says_exactly_what_the_solver_gets() {
        let good = good();
        let read = |changes: &[(&str, Value)]| {
            let mut arguments = good.clone();
            for (name, value) in changes {
                arguments[*name] = value.clone();
            }
            Wanted::read(&arguments.to_string())
        };
        assert!(read(&[]).is_ok());
        assert!(read(&[("clauses", json!([[]]))]).is_ok());
        let id = ("formula", json!("art-0123456789ab"));
        assert!(read(&[id.clone(), ("clauses", json!([]))]).is_ok());
        for changes in [
            &[id][..],
            &[("clauses", json!([]))],
            &[("formula", json!("C:\\x.cnf")), ("clauses", json!([]))],
            &[("clauses", json!([["1"]]))],
            &[("clauses", json!([[1.5]]))],
            &[("clauses", json!([1]))],
            &[("meaning", json!("x".repeat(2_001)))],
            &[("seconds", json!(0))],
            &[("seconds", json!(3_601))],
            &[("memory_gb", json!(0))],
            &[("memory_gb", json!(9))],
            &[("proof_megabytes", json!(0))],
            &[("proof_megabytes", json!(4_097))],
            &[("seed", json!(-1))],
            &[("seed", json!(2_000_000_001_u64))],
            &[("options", json!("--unsat"))],
        ] {
            assert_eq!(read(changes).err(), Some(UNREADABLE), "{changes:?}");
        }
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove("seed");
        assert!(Wanted::read(&missing.to_string()).is_err());
        // Another try is a new one only if it has more of something, or another seed.
        let earlier = json!({"seed": 0, "asked": {"seconds": 60, "memory_gb": 2, "proof_megabytes": 100}});
        assert!(read(&[("seconds", json!(9))]).unwrap().is_within(&earlier));
        for (name, more) in [("seconds", 61), ("memory_gb", 3), ("proof_megabytes", 101), ("seed", 1)] {
            assert!(!read(&[(name, json!(more))]).unwrap().is_within(&earlier), "{name}");
        }
        // Two short clauses are not what makes this large.
        assert_eq!(read(&[]).unwrap().leaves(), (100 << 20) + 9 * 5 + 64);
    }
}
