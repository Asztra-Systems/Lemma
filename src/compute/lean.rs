//! Theorems in Lean: what a model asks for, how far that has come, and what is kept of it.
//!
//! Lean accepts a file if everything in it fits together. Whether the theorem in it says what somebody has asked is another
//! matter, and so is whether the file has told Lean the truth. So the statement comes on its own, and everything that is said
//! here about a proof names how far it has come and what is still open. Only the last stage is something to rest an answer on.

#[path = "lean/library.rs"]
pub mod library;
#[path = "lean/proof.rs"]
mod proof;
#[path = "lean/same.rs"]
mod same;
#[path = "lean/source.rs"]
mod source;

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use lemma_exec::place::{real, sum};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use self::library::{COMMIT, LEAN, Library, VERSION};
use self::proof::{AGAIN, Bench, EXPORT, Found, STATEMENT, Stage, Task, at_most};
pub use self::proof::{DEFINITIONS, exported};
use self::source::{Source, is_module_name, is_theorem_name, odd, told};
use super::depot::{Depot, storage};
use super::ended::{End, Printed};
use super::evidence::{Archive, Artifact, Begin, Ended, FLOOR, Judged, Verdict, Whence};
use super::lab::Lab;
use super::local::{Compute, Install, WITHDRAWN, Work};
use super::sandbox::hex;
use super::{About, CHECK_LEAN, CODE_BYTES, Ceiling, Halt, SAID, Shown, Step, Trouble, Waiting, words};
use crate::cancel::lock;
use crate::engine::{Checked, Done, Reply};

const UNREADABLE: &str = "Not run. This takes the full name of a `theorem` other than lemma_check, its `statement` as a type of at most 8,000 bytes, its \
    `meaning` in words, `definitions` or an empty text, the names of the modules in `imports`, the whole `source`, `seconds`, and \
    `memory_gb` from 2 to 8.";
const NO_TOP: &str = "Not run. What stands at the top of `source` is no list of imports.";
/// Why the tool is not there for a call that was allowed before.
pub const OFF: &str = "Not run. Lean is not switched on here, or not on this computer. Only the user can change that. Go on without it, \
    and do not say that anything was formally checked.";

/// The most seconds that Lean gets for a source.
const LONGEST: u64 = 300;

/// What the records call the two halves: Lean reads a source, and others check what it proves.
const READ: &str = "lean";
pub const CHECK: &str = "lean-check";
/// What a check is. Another one of these makes nothing out of what an earlier one has said.
const CHECK_VERSION: u32 = 2;
/// The two that check what Lean has made of it.
const CHECKERS: &str = "con-ron 45af676e734c and nanoda 0.4.31";
/// What runs for one check, each in a sandbox of its own, with the names of the files that Lemma writes.
const READING: [&str; 4] = [
    "lean --setup own.json --run Statement.lean setup.json Main.lean definitions, if there are any",
    "lean --setup own.json --run Statement.lean setup.json Answer.lean statement",
    "lean --setup setup.json --json -o Main.olean -i Main.ilean Main.lean, for the source",
    "lean --setup setup.json --json -o Answer.olean -i Answer.ilean Answer.lean, for the statement with the theorem of the source",
];
const CHECKING: [&str; 4] = [
    "lean --setup own.json --run Export.lean setup.json needed.txt lemma_check > statement.ndjson, twice",
    "lean --setup own.json --run Export.lean setup.json needed.txt lemma_check > answer.ndjson, twice",
    "nanoda_bin nanoda.json, with the axioms propext, Classical.choice and Quot.sound, and with every other one that the proof has",
    "con-ron --jobs=4 --compare statement.ndjson answer.ndjson, unless the proof has other axioms",
];
/// So much room has to be there for what lies around meanwhile.
const ROOM: u64 = 1 << 30;

/// A theorem as a model has written it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    theorem: String,
    statement: String,
    meaning: String,
    definitions: String,
    imports: Vec<String>,
    source: String,
    seconds: u64,
    memory_gb: u64,
}

/// What is to be proven, apart from every proof. It is a file of its own, and whoever changes any of it has another one.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Statement {
    format: String,
    theorem: String,
    statement: String,
    definitions: String,
    imports: Vec<String>,
    meaning: String,
}

const FORMAT: &str = "lemma-lean-1";

impl Statement {
    fn text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// Everything that decides what it says, for whoever has to look at it. The statement comes first, because a comment in the
    /// definitions can look like any line of Lemma's own that comes after it.
    fn shown(&self) -> String {
        let mut shown = format!("-- The statement:\ntheorem {} : {}\n", self.theorem, self.statement);
        if !self.imports.is_empty() {
            let _ = writeln!(shown, "\n-- The words mean what they mean in:\n{}", self.imports.join("\n"));
        }
        if !self.definitions.is_empty() {
            let _ = writeln!(shown, "\n-- What the statement needs:\n{}", self.definitions);
        }
        shown
    }

    /// Whether Lemma can put it into a file of its own without anything else getting in there with it.
    fn is_sound(&self) -> bool {
        self.format == FORMAT
            && is_theorem_name(&self.theorem)
            && !self.statement.trim().is_empty()
            && self.statement.len() <= 8_000
            && self.imports.len() <= 200
            && self.imports.iter().all(|name| is_module_name(name))
            && odd(&self.statement, true).is_none()
            && odd(&self.definitions, false).is_none()
    }
}

/// What a kept statement says with everything that it needs, if the file is still what it was.
pub fn read_statement(path: &Path, is: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok().filter(|text| hash(text).is_ok_and(|hash| hash == is))?;
    serde_json::from_str::<Statement>(&text).ok().map(|statement| statement.shown())
}

impl Wanted {
    pub fn read(arguments: &str) -> Result<Self, &'static str> {
        let wanted: Self = serde_json::from_str(arguments).map_err(|_| UNREADABLE)?;
        let is_readable = is_theorem_name(&wanted.theorem)
            && !wanted.statement.trim().is_empty()
            && wanted.statement.len() <= 8_000
            && (1..=2_000).contains(&wanted.meaning.trim().len())
            && wanted.definitions.len() + wanted.source.len() <= CODE_BYTES
            && wanted.imports.len() <= 100
            && wanted.imports.iter().all(|name| is_module_name(name))
            && (2..=8).contains(&wanted.memory_gb)
            && wanted.seconds > 0;
        if !is_readable {
            return Err(UNREADABLE);
        }
        if let Some(why) = odd(&wanted.statement, true).or_else(|| odd(&wanted.definitions, false)) {
            return Err(why);
        }
        if Source::read(&wanted.source).is_none_or(|source| source.imports.len() > 100) {
            return Err(NO_TOP);
        }
        Ok(Self { seconds: wanted.seconds.min(LONGEST), ..wanted })
    }

    pub fn within(self, ceiling: Ceiling) -> Self {
        let (seconds, memory_gb) = (self.seconds.min(ceiling.seconds), self.memory_gb.min(ceiling.cpp_gb()));
        Self { seconds, memory_gb, ..self }
    }

    /// Both read the same modules, so that every word means the same in both.
    fn statement(&self) -> Statement {
        let mut imports = Vec::new();
        for name in
            self.imports.iter().cloned().chain(Source::read(&self.source).into_iter().flat_map(|one| one.imports))
        {
            if !imports.contains(&name) {
                imports.push(name);
            }
        }
        Statement {
            format: FORMAT.into(),
            theorem: self.theorem.clone(),
            statement: self.statement.trim().to_owned(),
            definitions: self.definitions.trim().to_owned(),
            imports,
            meaning: self.meaning.trim().to_owned(),
        }
    }

    /// All of it as one text, for whoever has to look at it.
    pub fn code(&self) -> String {
        self.statement().shown() + "\n-- The source:\n" + self.source.trim()
    }

    /// The same words in the same order. Whoever only moves them around has changed nothing.
    fn key(&self, is_limited: bool) -> String {
        let mut key: Vec<_> = [&self.theorem, &self.statement, &self.definitions, &self.source]
            .into_iter()
            .flat_map(|text| text.split_whitespace())
            .collect();
        let limits = format!("{} {}", self.seconds, self.memory_gb);
        if is_limited {
            // With more of it this can come further.
            key.push(&limits);
        }
        key.join(" ")
    }
}

/// The modules that Lean gets for these, or those that are not here. Whoever has only a part of Mathlib gets all of that part for
/// its name.
fn resolved(library: &Library, imports: &[String]) -> Result<Vec<String>, Vec<String>> {
    let (mut found, mut missing) = (Vec::new(), Vec::new());
    for name in imports {
        if library.modules.contains_key(name) {
            found.push(name.clone());
        } else if name == "Mathlib" && library.mathlib().next().is_some() {
            found.extend(library.mathlib().map(str::to_owned));
        } else {
            missing.push(name.clone());
        }
    }
    if missing.is_empty() { Ok(found) } else { Err(missing) }
}

/// What somebody has to know who asks for all of Mathlib where only some of it is.
fn part_of(library: &Library, imports: &[String]) -> Option<String> {
    let is_part = !library.modules.contains_key("Mathlib") && imports.iter().any(|name| name == "Mathlib");
    is_part.then(|| {
        format!(
            "Only {} of the {} modules of Mathlib are on this computer, and `import Mathlib` stands for these. Something that Lean \
                does not know can be in another one, and only the user can get that: `lemma tools add mathlib` and its name.",
            library.mathlib().count(),
            library::ALL.modules
        )
    })
}

/// What it says if one of the modules is not here.
fn without(depot: &Depot, install: &Install, missing: &[String]) -> String {
    let (known, unknown): (Vec<_>, Vec<_>) =
        missing.iter().partition(|name| library::missing(depot, install, &[(*name).clone()]).is_some());
    let mut why = String::new();
    if !unknown.is_empty() {
        let names = unknown.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(", ");
        let _ = write!(why, "Neither Lean {VERSION} nor its Mathlib has a module {names}. ");
    }
    if !known.is_empty() {
        let names = known.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(" ");
        let _ = write!(
            why,
            "Mathlib has this, but it is not on this computer, and only the user can get it: `lemma tools add mathlib {names}`. "
        );
    }
    why.trim_end().to_owned()
}

/// What each stage means, and what it does not.
fn meaning_of(stage: Stage) -> &'static str {
    match stage {
        Stage::Written => {
            "Lean has not come to an end with this, so nothing is known about it, not even whether it is right as a source."
        }
        Stage::Failed => {
            "Lean does not accept this source, see messages. Their lines are those of your source. Nothing follows from that for \
                the statement, in either direction."
        }
        Stage::Open => {
            "Something is still open here, a goal or a sorry, so nothing is proven, however much of it is fine."
        }
        Stage::Elaborated => {
            "Lean has found no error in the source, and that is all. The statement is not proven by it, or nobody knows that it is."
        }
        Stage::Assumed => {
            "Lean accepts this as a proof of the statement, nanoda has gone through it down to the axioms, and Lemma has compared what is \
                proven with the statement. But it also rests on those in `assumptions`, which nobody has checked, and native_decide adds \
                one like that. So this is no evidence. If you mention it, name the axioms."
        }
        Stage::Rechecked => {
            "Two other checkers have gone through the whole proof, down to the axioms that everybody uses. One of them and Lemma itself \
                have compared what is proven with this formal statement. Whether the statement says what was meant, only a person can decide. So show \
                the user both, the statement and its meaning in words, and cite this evidence only for the formal statement."
        }
    }
}

/// How far something has come, with what was kept of it.
struct Proven {
    found: Found,
    verdict: Option<Verdict>,
    kept: Vec<Artifact>,
    time: Duration,
}

/// One source and one statement, on their way.
struct Paper<'a> {
    statement: &'a Statement,
    source: &'a str,
    /// What was read from the source by now.
    parts: &'a Source,
    modules: &'a [String],
    wall_ms: u64,
    memory: u64,
    /// The two files, if somebody wants to have them checked once more.
    kept: Option<[Artifact; 2]>,
    /// What the records call it if somebody ends it.
    stopped: &'a dyn Fn() -> &'static str,
}

fn hash(text: &str) -> Result<String, Trouble> {
    sum(&mut text.as_bytes()).map(|hash| hex(&hash)).map_err(storage)
}

/// Which words of the statement mean what the model says and nothing else. All that stand in the statement are named, and they come
/// first. Otherwise a `Nat.Prime` of its own could hide behind sixty others. So are those that only Lean sees in it, all of which are
/// `used`: `two` can have a type of its own with another sum, and `Nat.Prime` can be a part of something else that is open there.
fn with(definitions: &str, defined: &[String], used: &[String], statement: &str) -> String {
    let stands_there = |name: &&String| {
        let last = name.strip_suffix('»').map_or_else(|| name.rsplit('.').next(), |name| name.rsplit('«').next());
        statement.contains(last.unwrap_or(name))
    };
    let is_used = |name: &&String| {
        used.iter().any(|one| one.strip_prefix(&***name).is_some_and(|part| part.is_empty() || part.starts_with('.')))
    };
    let (mut all, others): (Vec<&String>, Vec<_>) =
        defined.iter().partition(|name| stands_there(name) || is_used(name));
    all.extend(used.iter().filter(|name| stands_there(name) && !defined.contains(name)));
    let (mut length, mut left) = (all.iter().map(|name| name.len() + 2).sum::<usize>(), 0);
    for name in others {
        length += name.len() + 2;
        if left > 0 || length > 1_000 { left += 1 } else { all.push(name) }
    }
    let mut names = all.into_iter().map(String::as_str).collect::<Vec<_>>().join(", ");
    if left > 0 {
        names += &format!(" and {left} more");
    }
    match (definitions, &*names) {
        ("", _) => String::new(),
        (_, "") => " with the definitions that are written there".into(),
        _ => format!(", where these words mean what is defined there: {names}. It is"),
    }
}

impl Lab {
    /// Everything that the verdict depends on.
    fn about(&self, statement: &str, source: &str, modules: &[String]) -> Result<String, Trouble> {
        let [runtime, helper] = [&self.install.listing, &self.install.helper.hash].map(|hash| hex(hash));
        let about = json!({"checker": "lean", "version": CHECK_VERSION, "script": hash(&format!("{STATEMENT}{EXPORT}"))?, "runtime": runtime, "helper": helper,
            "lean": LEAN.version, "mathlib": VERSION, "checkers": CHECKERS, "modules": hash(&modules.join("\n"))?, "statement": hash(statement)?, "source": hash(source)?});
        Ok(about.to_string())
    }

    /// Goes as far as it gets with this and writes that down.
    fn prove(
        &self,
        library: &Library,
        paper: &Paper<'_>,
        whence: &Whence,
        halt: &Halt,
        tell: &dyn Fn(Step),
    ) -> Result<Proven, Trouble> {
        let Paper { statement, source, parts, modules, wall_ms, memory, .. } = *paper;
        let room = self.with(|archive| archive.reserve(ROOM, FLOOR)).map_err(Trouble::new)?;
        let folder = real(room.directory()).map_err(storage)?;
        let id = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let mut bench =
            Bench { install: &self.install, library, folder: &folder, id, halt, tell, spent: Vec::new(), cpu_ms: 0 };
        let task = Task {
            theorem: &statement.theorem,
            statement: &statement.statement,
            definitions: &statement.definitions,
            imports: modules,
            is_meta: parts.is_meta,
            body: &parts.body,
            wall_ms,
            memory,
        };
        let mut environment = self.environment();
        let (lean, mathlib) = library.lists();
        (environment["lean"], environment["lean_files"]) = (LEAN.version.into(), json!(lean));
        (environment["mathlib"], environment["mathlib_files"]) =
            (json!(format!("{VERSION} ({COMMIT})")), json!(mathlib));
        environment["checkers"] = CHECKERS.into();
        // `import Mathlib` stands for as many of its modules as there are here.
        let parameters = |kind| {
            let commands = match (kind, &paper.kept) {
                (READ, _) => READING.to_vec(),
                (_, None) => CHECKING.to_vec(),
                _ => [READING, CHECKING].concat(),
            };
            json!({"theorem": statement.theorem, "seconds": wall_ms.div_ceil(1_000), "memory": memory,
                "modules": modules.len(), "commands": commands})
        };
        let checked = task.texts();
        let begin = |kind, program: &str, uses: &[(&Artifact, &str)]| {
            let (parameters, environment) = (parameters(kind), environment.clone());
            let begin = Begin { kind, whence, program: Some(program), parameters, environment, uses };
            self.with(|archive| archive.begin(&begin)).map(|(job, _)| job).map_err(Trouble::new)
        };
        let begin_check =
            |kept: &[Artifact; 2]| begin(CHECK, &checked, &[(&kept[0], "statement"), (&kept[1], "source")]);
        // Somebody has ended it, or it cannot go on. Nothing stays open.
        let given_up = |job: i64, trouble: Trouble| {
            let outcome = if trouble.code == "stopped" { (paper.stopped)() } else { trouble.code };
            let _ = self.with(|archive| archive.end(job, &Ended { outcome: outcome.into(), ..Ended::default() }, &[]));
            trouble
        };
        let mut job = match &paper.kept {
            Some(kept) => begin_check(kept)?,
            None => begin(READ, source, &[])?,
        };
        let (mut found, ready) = bench.read(&task).map_err(|trouble| given_up(job, trouble))?;
        let mut before = Duration::ZERO;
        let mut kept = paper.kept.clone();
        if kept.is_none() {
            let mut made = Vec::new();
            if found.stage >= Stage::Elaborated {
                for (name, text) in [("statement.json", &*statement.text()), ("source.lean", source)] {
                    let path = folder.join(name);
                    fs::write(&path, text).map_err(storage).map_err(|trouble| given_up(job, trouble))?;
                    let taken = self.with(|archive| archive.take(&path, text.len() as u64).map_err(|_| "storage"));
                    let (hash, bytes) = taken.map_err(|code| given_up(job, Trouble::new(code)))?;
                    made.push((name.to_owned(), hash, bytes));
                }
            }
            let ended = bench.ended(found.stage.word(), &found);
            let all = self.with(|archive| archive.end(job, &ended, &made)).map_err(Trouble::new)?;
            kept = all.try_into().ok();
            if let (Some(kept), true) = (&kept, ready.is_some()) {
                job = begin_check(kept)?;
                before = bench.time();
                (bench.spent, bench.cpu_ms) = (Vec::new(), 0);
            }
        }
        let is_again = paper.kept.is_some();
        let has_ended = ready.is_none();
        if let Some(ready) = ready {
            found = bench.check(ready, found).map_err(|trouble| given_up(job, trouble))?;
        }
        let verdict = match &kept {
            Some(kept) if is_again || !has_ended => Some(self.judge(job, &bench, paper, kept, &found)?),
            _ => None,
        };
        let time = before + bench.time();
        Ok(Proven { found, verdict, kept: kept.into_iter().flatten().collect(), time })
    }

    /// Writes down what has come of a check.
    fn judge(
        &self,
        job: i64,
        bench: &Bench<'_>,
        paper: &Paper<'_>,
        kept: &[Artifact; 2],
        found: &Found,
    ) -> Result<Verdict, Trouble> {
        let Statement { theorem, statement, definitions, meaning, .. } = paper.statement;
        let claim = format!(
            "The theorem {theorem}, with {} as the source, proves the formal statement in {}{}: {statement}",
            kept[1].id,
            kept[0].id,
            with(definitions, &found.defined, &found.used, statement)
        );
        let open = format!(
            "Whether this statement says what was meant. Only a person can decide that. It is supposed to say: {meaning}"
        );
        let assumes = [
            &*open,
            "That Lean writes a statement out as it stands there, and that the definitions in Lean and Mathlib, con-ron and nanoda, \
            which come with Lean, and this computer are right.",
        ];
        let (verdict, why) = match found.stage {
            Stage::Rechecked => ("accepted", None),
            _ if found.is_rejected => ("rejected", Some(found.why.clone())),
            _ => ("inconclusive", Some(format!("{SAID}{}", found.reason()))),
        };
        let about = self.about(&paper.statement.text(), paper.source, paper.modules)?;
        let judged =
            Judged { stage: "formal", about: &about, claim: &claim, assumes: &assumes, verdict, why: why.as_deref() };
        let ended = bench.ended(found.stage.word(), found);
        self.with(|archive| archive.judge(job, &ended, &judged)).map_err(Trouble::new)
    }

    /// What Lean says about definitions and a statement without Lemma's quick look at their words. Nothing may rest on that look, and
    /// this is how the tests see that nothing does.
    #[doc(hidden)]
    pub fn read_alone(&self, home: &Path, texts: [&str; 2], imports: &[String]) -> Result<Option<String>, Trouble> {
        let (halt, [definitions, statement]) = (&Halt::default(), texts);
        let library = Library::open(&Depot::new(Arc::clone(&self.install), home), halt)?;
        let imports = resolved(&library, imports).map_err(|_| Trouble::new("module_missing"))?;
        let room = self.with(|archive| archive.reserve(ROOM, FLOOR)).map_err(Trouble::new)?;
        let folder = real(room.directory()).map_err(storage)?;
        let mut bench = Bench {
            install: &self.install,
            library: &library,
            folder: &folder,
            id: "alone".into(),
            halt,
            tell: &|_| {},
            spent: Vec::new(),
            cpu_ms: 0,
        };
        let (theorem, body, is_meta) = ("alone", "", false);
        let (imports, wall_ms, memory) = (&*imports, 60_000, 4 << 30);
        bench.trouble(&Task { theorem, statement, definitions, imports, is_meta, body, wall_ms, memory })
    }

    /// Checks a kept source against a kept statement once more, as if nobody had ever done that.
    pub fn prove_again(
        &self,
        home: &Path,
        ids: &[String; 2],
        whence: &Whence,
        halt: &Halt,
        tell: &dyn Fn(Step),
    ) -> Result<Verdict, Trouble> {
        let found = self.bring(ids, halt)?;
        let read = |at: usize| fs::read_to_string(&found[at].path).map_err(storage);
        let odd = || Trouble::new("artifact_damaged").with("It is no statement that Lemma has written.");
        let statement: Statement = serde_json::from_str(&read(0)?).map_err(|_| odd())?;
        let source = read(1)?;
        let parts = Source::read(&source).filter(|_| statement.is_sound()).ok_or_else(odd)?;
        let depot = Depot::new(Arc::clone(&self.install), home);
        let library = Library::open(&depot, halt)?;
        let modules = resolved(&library, &statement.imports)
            .map_err(|missing| Trouble::new("module_missing").with(without(&depot, &self.install, &missing)))?;
        let kept = Some([&found[0], &found[1]].map(|one| one.artifact.clone()));
        let (wall_ms, memory) = (LONGEST * 1_000, 8 << 30);
        let paper = Paper {
            statement: &statement,
            source: &source,
            parts: &parts,
            modules: &modules,
            wall_ms,
            memory,
            kept,
            stopped: &|| "cancelled",
        };
        let proven = self.prove(&library, &paper, whence, halt, tell)?;
        proven.verdict.ok_or_else(|| Trouble::new("evidence_damaged"))
    }
}

impl Bench<'_> {
    /// How long everything since the last time has taken.
    fn time(&self) -> Duration {
        self.spent.iter().map(|(_, time, _)| *time).sum()
    }

    /// The same for the record. What comes after this counts anew.
    fn ended(&self, outcome: &str, found: &Found) -> Ended {
        let steps: Vec<_> =
            self.spent.iter().map(|(name, time, memory)| json!([name, time.as_millis() as u64, memory])).collect();
        let mut said = String::new();
        for one in &found.messages {
            let _ = writeln!(said, "{}:{}: {}: {}", one.line, one.column, one.severity, one.text);
        }
        for more in [&found.why, &found.statement_trouble, &found.printed] {
            if !more.is_empty() {
                let _ = writeln!(said, "{more}");
            }
        }
        let reads: Vec<_> = [&*found.reads, &*found.assumed].into_iter().filter(|text| !text.is_empty()).collect();
        let printed = json!({"stdout": super::ended::clip(said.as_bytes()).0, "steps": steps, "axioms": found.axioms,
            "read_by_nanoda": reads.join("\n\n")});
        Ended {
            outcome: outcome.to_owned(),
            code: None,
            ms: self.time().as_millis() as u64,
            cpu_ms: self.cpu_ms,
            memory: self.spent.iter().map(|(_, _, memory)| *memory).max().unwrap_or_default(),
            printed,
        }
    }
}

impl Compute {
    /// Lets a model use Lean from here on, or not. Nothing gets here because of that.
    pub fn use_lean(&self, is_on: bool) {
        lock(&self.common).lean = is_on;
    }

    pub fn wants_lean(&self) -> bool {
        lock(&self.common).lean
    }

    pub fn has_lean(&self) -> bool {
        self.depot.has(&LEAN)
    }

    /// What to say to somebody who wants it and does not have it.
    pub fn missing_lean(&self) -> Option<String> {
        const MISSING: &str = "Lean is on, but it is not on this computer, so everything goes on without it.";
        (self.wants_lean() && !self.has_lean()).then(|| format!("{MISSING}\n{}", self.about_lean()))
    }

    /// What there is of it and what somebody can get, for people.
    pub fn about_lean(&self) -> String {
        library::state(&self.depot, &self.install)
    }

    /// Returns nothing if it has not begun and somebody has to look at it again.
    pub(super) fn lean(&self, work: &Work<'_>, wanted: &Wanted) -> Option<Done> {
        let (halt, code) = (&work.halt, wanted.code());
        let served = |end| Some(Done::Served(self.served(CHECK_LEAN.name, &code, end, Printed::default())));
        let library = match Library::open(&self.depot, halt) {
            Ok(library) => library,
            Err(trouble) if trouble.code == "stopped" && work.is_put_off() => return None,
            Err(trouble) => return served(End::before(&trouble, self.is_withdrawn(), work.control.cancel().tripped())),
        };
        let (statement, whence) = (wanted.statement(), self.whence(work));
        // It was read before.
        let parts = Source::read(&wanted.source)?;
        let modules = match resolved(&library, &statement.imports) {
            Ok(modules) => modules,
            Err(missing) => {
                let found = Found::new(Stage::Written, without(&self.depot, &self.install, &missing));
                let proven = Proven { found, verdict: None, kept: Vec::new(), time: Duration::ZERO };
                return Some(self.told(work, wanted, proven, None));
            }
        };
        self.begun();
        if self.is_withdrawn() {
            return served(End::before(&Trouble::new("stopped"), true, false));
        }
        if !work.is_wanted() {
            return None;
        }
        // Somebody may have had it checked, and nothing is different.
        let before = self.lab.about(&statement.text(), &wanted.source, &modules).and_then(|about| {
            let before = |archive: &mut Archive| {
                for verdict in archive.judged(&about, whence.conversation.as_deref())? {
                    // What people cannot look at any more is nothing to rest on.
                    let uses = archive.uses(verdict.job)?;
                    if uses.iter().all(|(one, _)| one.gone.is_none() && archive.is_intact(one).unwrap_or(false)) {
                        return Ok(Some(verdict));
                    }
                }
                Ok(None)
            };
            self.lab.with(before).map_err(Trouble::new)
        });
        let stopped = || match () {
            () if self.is_withdrawn() => "permission_withdrawn",
            () if work.control.cancel().tripped() => "cancelled",
            () => "time_limit",
        };
        let proven = match before {
            Ok(Some(verdict)) => {
                let stage = if verdict.verdict == "accepted" { Stage::Rechecked } else { Stage::Elaborated };
                let found = Found {
                    is_rejected: stage < Stage::Rechecked,
                    ..Found::new(stage, verdict.why.clone().unwrap_or_default())
                };
                Ok(Proven { found, verdict: Some(verdict), kept: Vec::new(), time: Duration::ZERO })
            }
            Ok(None) => {
                let (wall_ms, memory) = (work.wall_ms(wanted.seconds), wanted.memory_gb << 30);
                let paper = Paper {
                    statement: &statement,
                    source: &wanted.source,
                    parts: &parts,
                    modules: &modules,
                    wall_ms,
                    memory,
                    kept: None,
                    stopped: &stopped,
                };
                self.lab.prove(&library, &paper, &whence, halt, &|step| self.tell(step))
            }
            Err(trouble) => Err(trouble),
        };
        let part = part_of(&library, &statement.imports);
        drop(library);
        match proven {
            Ok(proven) => Some(self.told(work, wanted, proven, part)),
            Err(trouble) if trouble.code == "stopped" => {
                let outcome = stopped();
                let about = match outcome {
                    "permission_withdrawn" => WITHDRAWN,
                    "cancelled" => "The user has stopped this.",
                    _ => "The time for the question was over before this was done.",
                };
                // Lean may have been through with the source by then.
                let kept = whence.run.as_deref().map(|run| self.lab.lose(run, whence.operation)).unwrap_or_default();
                let there =
                    if kept.is_empty() { "" } else { " What is in `kept` is there, and nobody has checked it." };
                let end = End::new(outcome, format!("{about} Nothing follows from it.{there}"), Duration::ZERO);
                Some(Done::Served(self.served(CHECK_LEAN.name, &code, end, Printed { kept, ..Printed::default() })))
            }
            Err(trouble) => {
                self.heed(trouble.code);
                served(End::before(&trouble, false, false))
            }
        }
    }

    /// What has come of it, for the model and for people.
    fn told(&self, work: &Work<'_>, wanted: &Wanted, proven: Proven, part: Option<String>) -> Done {
        let Proven { found, verdict, kept, time } = proven;
        let stage = found.stage;
        let mut output = Map::new();
        output.insert("status".into(), stage.word().into());
        output.insert("about".into(), meaning_of(stage).into());
        let (messages, left) = told(&found.messages);
        let texts =
            [("why", &found.why), ("statement_trouble", &found.statement_trouble), ("read_by_nanoda", &found.reads)];
        for (name, text) in texts.into_iter().filter(|(_, text)| !text.is_empty()) {
            output.insert(name.into(), text.clone().into());
        }
        if messages.as_array().is_some_and(|all| !all.is_empty()) {
            output.insert("messages".into(), messages);
        }
        if left > 0 {
            output.insert("messages_left_out".into(), left.into());
        }
        if let Some(part) = part.filter(|_| stage < Stage::Assumed) {
            output.insert("mathlib".into(), part.into());
        }
        if stage == Stage::Assumed {
            output.insert("assumptions".into(), json!(found.others().collect::<Vec<_>>()));
            output.insert("assumptions_read_by_nanoda".into(), found.assumed.clone().into());
        }
        if !kept.is_empty() {
            let kept = kept.iter().map(|one| json!({"name": one.name, "id": one.id}));
            output.insert("kept".into(), kept.collect());
        }
        let errors = found.messages.iter().filter(|one| one.is_error()).count();
        let ms = time.as_millis() as u64;
        let event =
            json!({"event": "tool", "tool": CHECK_LEAN.name, "outcome": stage.word(), "ms": ms, "errors": errors});
        let said: Vec<_> =
            found.messages.iter().map(|one| format!("{}:{}: {}", one.line, one.column, one.text)).collect();
        let printed = [said.join("\n"), found.statement_trouble.clone(), found.why.clone(), found.reads.clone()];
        let printed = printed.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n");
        let line = words(&serde_json::from_value(event.clone()).unwrap_or_default());
        lock(&self.common).last = Some(Shown { language: "lean", code: wanted.code(), words: line, printed });
        let key = wanted.key(found.is_limited);
        let is_new = self.at_place(&work.run(), |place| place.tried.insert(key)).unwrap_or(true);
        let whence = self.whence(work);
        match verdict {
            Some(verdict) if verdict.verdict != "inconclusive" => {
                let accepted = verdict.verdict == "accepted";
                // The same proof with other spaces is another file, and still nothing new.
                let is_first = whence.run.as_deref().is_none_or(|run| {
                    self.lab.with(|archive| archive.apply(&verdict, run, whence.revision)).unwrap_or(is_new)
                });
                let is_new = is_new && is_first;
                output.insert("claim".into(), verdict.claim.clone().into());
                let why = verdict.why.unwrap_or_default();
                let summary = if accepted { verdict.claim } else { format!("{} Not so: {why}", verdict.claim) };
                if accepted {
                    output.insert("evidence".into(), verdict.id.clone().into());
                    output.insert("not_checked".into(), json!(verdict.assumes));
                }
                let (evidence, output) = (accepted.then_some(verdict.id), Value::Object(output).to_string());
                Done::Checked(None, Checked { accepted, evidence, summary, output, failed: false, is_known: !is_new })
            }
            _ => {
                let output = Value::Object(output).to_string();
                // A source that Lean does not accept is work, and so is every next one that is different.
                let is_work = stage > Stage::Written || time > Duration::ZERO;
                Done::Served(Reply {
                    event: event.to_string(),
                    output,
                    failed: false,
                    is_work,
                    is_known: !is_new,
                    picture: None,
                })
            }
        }
    }

    /// What somebody has to know who decides about this.
    pub(super) fn show_lean(&self, about: About, wanted: &Wanted) -> Waiting {
        let notes = vec![format!(
            "The model says that the statement means: {}\n\nLean runs what is in the source while it reads it. That has {} seconds, and {} \
                more when Lean compares it with the statement. The rest of the time is for the statement and for two other checkers, and \
                mostly all of it takes far less.",
            wanted.meaning.trim(),
            wanted.seconds,
            wanted.seconds + AGAIN
        )];
        // All of the steps together, and the one that needs the most.
        let (seconds, memory) = (at_most(wanted.seconds), 8 << 30);
        Waiting {
            who: None,
            about,
            language: "Lean",
            code: wanted.code(),
            seconds,
            memory,
            has_inputs: false,
            is_own: false,
            notes,
            getting: super::Getting::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(change: impl FnOnce(&mut Value)) -> Result<Wanted, &'static str> {
        let mut arguments = json!({"theorem": "A.one", "statement": " 1 = 1 ", "meaning": "One is one.", "definitions": "",
            "imports": ["Init.Core"], "source": "import Mathlib.Tactic.Ring\nimport Init.Core\ntheorem A.one : 1 = 1 := rfl\n",
            "seconds": 60, "memory_gb": 3});
        change(&mut arguments);
        Wanted::read(&arguments.to_string())
    }

    #[test]
    fn a_call_says_all_of_it_and_nothing_else() {
        assert_eq!(asked(|_| ()).unwrap().seconds, 60);
        assert_eq!(asked(|all| all["seconds"] = 100_000.into()).unwrap().seconds, LONGEST);
        for (name, value) in [
            ("theorem", json!("one two")),
            ("theorem", json!("")),
            ("theorem", json!("lemma_check")),
            ("statement", json!(" ")),
            ("statement", json!("x".repeat(8_001))),
            ("meaning", json!("")),
            ("imports", json!(["Mathlib\nimport Lean"])),
            ("seconds", json!(0)),
            ("memory_gb", json!(1)),
            ("memory_gb", json!(9)),
            ("options", json!(["-Dweak.x=1"])),
            ("source", json!("x".repeat(CODE_BYTES + 1))),
            ("meaning", Value::Null),
        ] {
            assert_eq!(asked(|all| all[name] = value.clone()).unwrap_err(), UNREADABLE, "{name} {value}");
        }
        assert!(asked(|all| all["statement"] = "True -- so".into()).unwrap_err().contains("has no comments"));
        assert!(asked(|all| all["definitions"] = "axiom h : False".into()).unwrap_err().contains("no place there"));
        assert_eq!(asked(|all| all["source"] = "import ../x\n".into()).unwrap_err(), NO_TOP);
    }

    #[test]
    fn the_statement_is_a_file_of_its_own_that_nobody_changes_unseen() {
        let statement = asked(|_| ()).unwrap().statement();
        assert_eq!(statement.imports, ["Init.Core", "Mathlib.Tactic.Ring"]);
        assert_eq!(statement.statement, "1 = 1");
        assert!(statement.is_sound() && serde_json::from_str::<Statement>(&statement.text()).unwrap() == statement);
        let with = |change: fn(&mut Statement)| {
            let mut other = asked(|_| ()).unwrap().statement();
            change(&mut other);
            (other.text() != statement.text(), other.is_sound())
        };
        assert_eq!(with(|one| one.meaning.push('!')), (true, true));
        assert_eq!(with(|one| one.statement = "sorry".into()), (true, false));
        assert_eq!(with(|one| one.definitions = "notation \"1\" => 2".into()), (true, false));
        assert_eq!(with(|one| one.format = "lemma-lean-2".into()), (true, false));
        assert_eq!(with(|one| one.imports.push("A B".into())), (true, false));
    }

    #[test]
    fn only_other_words_are_another_try() {
        let key = |is_limited, change: fn(&mut Value)| asked(change).unwrap().key(is_limited);
        let same = |is_limited, change| key(is_limited, |_| ()) == key(is_limited, change);
        let spread: fn(&mut Value) = |all| {
            all["source"] = "import Mathlib.Tactic.Ring\nimport Init.Core\n\ntheorem A.one :\n  1 = 1 := rfl\n".into();
        };
        let longer: fn(&mut Value) = |all| all["seconds"] = 90.into();
        let larger: fn(&mut Value) = |all| all["memory_gb"] = 8.into();
        assert!(same(false, spread) && same(false, longer) && same(false, larger));
        // With more time or more memory it can come further, if that was what was missing.
        assert!(same(true, spread) && !same(true, longer) && !same(true, larger));
        assert!(!same(false, |all| all["statement"] = "1 = 1 ∧ True".into()));
    }

    #[test]
    fn no_word_of_the_statement_hides_behind_others() {
        let mut defined: Vec<_> = (0..200).map(|number| format!("filler_{number}")).collect();
        defined.extend(["Nat.Prime".into(), "A.«is odd»".into()]);
        let said = with("def …", &defined, &[], "∀ n : Nat, n.Prime ∧ «is odd» n");
        assert!(
            said.starts_with(", where these words mean what is defined there: Nat.Prime, A.«is odd», filler_0, "),
            "{said}"
        );
        assert!(said.len() < 1_200 && said.ends_with(" more. It is"), "{said}");
        // All of those are named, however many there are.
        let statement = defined.join(" ");
        assert!(defined.iter().all(|name| with("def …", &defined, &[], &statement).contains(name)));
        let [names, used] = [&["a", "b", "ab", "c"][..], &["ab.mk", "b.x", "b.y"]]
            .map(|names| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>());
        assert_eq!(
            with("def …", &names, &used, "x + c"),
            ", where these words mean what is defined there: b, ab, c, b.x, a. It is"
        );
        assert_eq!(with("", &[], &[], "b"), "");
    }

    #[test]
    fn whoever_is_asked_sees_every_part_of_it() {
        let wanted = asked(|all| all["definitions"] = "def two := 2".into()).unwrap();
        assert_eq!(
            wanted.code(),
            "-- The statement:\ntheorem A.one : 1 = 1\n\n-- The words mean what they mean in:\nInit.Core\nMathlib.Tactic.Ring\n\n-- What the statement needs:\ndef two := 2\n\n-- The source:\n\
                import Mathlib.Tactic.Ring\nimport Init.Core\ntheorem A.one : 1 = 1 := rfl"
        );
        assert!(!asked(|_| ()).unwrap().code().contains("What the statement needs"));
    }
}
