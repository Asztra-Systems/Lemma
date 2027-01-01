//! The way of a proof from its source to two checkers that know nothing of Lean.
//!
//! Lean runs programs while it reads a source, so whatever it says about one, and every file that it leaves, can be the work of
//! that source. Nothing counts because Lean has said so. The statement and the definitions that it needs are read on their own, in
//! folders that the source never gets into. They come from the model as well, so a program of Lemma looks at everything that Lean
//! has found in there before Lean goes on with it. In the end there are two texts with everything down to the axioms: one of this
//! statement, and one of what the model has proven. Two other programs check the second. One of them compares it with the first,
//! and so does Lemma itself.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lemma_exec::Status;
use lemma_exec::supervise::Exits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::library::{Files, Library};
use super::same::{Compared, compare};
use super::source::{CHECKED, Message, answer, header, messages, written};
use crate::compute::depot::storage;
use crate::compute::sandbox::{self, Errand, Install, Limits, Ran, without};
use crate::compute::{Halt, Step, Trouble};

/// Reads the definitions and the statement, and refuses what has no place in them.
pub const STATEMENT: &str = include_str!("Statement.lean");
/// Writes out what one theorem needs, down to the axioms.
pub const EXPORT: &str = include_str!("Export.lean");
/// Whoever proves something in Lean may use these. Everything else is an assumption of its own.
pub const USUAL: [&str; 3] = ["propext", "Classical.choice", "Quot.sound"];
/// The definitions are this module, and so is the source, each in its own world. Lean puts the name into some of the names that it
/// makes, and those have to be the same in both.
const MODULE: &str = "Main";
/// The same for the statement, once as it is asked and once with the proof.
const ANSWER: &str = "Answer";
/// So large may such a text get. That of a theorem of Mathlib has a few hundred megabytes at most.
const EXPORTED: u64 = 2 << 30;
/// So many seconds more than the source have the definitions and the statement, because Windows can have to read all of Mathlib for
/// the first time then.
const FIRST: u64 = 120;
/// So many more has the theorem that uses the source. Everything was read by then, and the source can still act in there.
pub const AGAIN: u64 = 30;
/// Lean numbers what it makes by itself, such as the proofs inside of a definition. If it works on several things at once, the same
/// definition can get other numbers, and then it would not be the same for con-ron. This option is for that.
const AT_ONCE: &str = "Elab.async";
/// So many seconds have an export and a checker.
const PATIENCE: u64 = 300;

/// All of it takes no longer than this, if the source has so many seconds.
pub fn at_most(seconds: u64) -> u64 {
    3 * seconds + FIRST + AGAIN + 4 * PATIENCE
}

/// What somebody has written for Lean.
pub struct Task<'a> {
    pub theorem: &'a str,
    pub statement: &'a str,
    pub definitions: &'a str,
    pub imports: &'a [String],
    pub is_meta: bool,
    /// The source without what it imports.
    pub body: &'a str,
    pub wall_ms: u64,
    pub memory: u64,
}

impl Task<'_> {
    /// What Lemma writes: the definitions, the statement, and the same statement with the theorem of the source as its proof.
    fn own(&self) -> [String; 3] {
        let with = |more: Option<&str>| {
            let imports: Vec<_> = self.imports.iter().cloned().chain(more.map(str::to_owned)).collect();
            header(&imports, false)
        };
        let definitions = Some(MODULE).filter(|_| self.has_definitions());
        [
            format!("{}{}\n", with(None), self.definitions),
            format!("{}{}\n", with(definitions), self.statement),
            answer(&with(Some(MODULE)), self.statement, &format!("@{}", self.theorem)),
        ]
    }

    /// The source as Lean gets it.
    fn source(&self) -> String {
        header(self.imports, self.is_meta) + self.body
    }

    fn has_definitions(&self) -> bool {
        !self.definitions.is_empty()
    }

    /// The same for the record, so that somebody can check it who has only Lean.
    pub fn texts(&self) -> String {
        let [definitions, statement, proven] = self.own();
        let top = statement.lines().next().unwrap_or_default().to_owned() + "\n";
        let mut texts = vec![
            Text { name: OPEN.into(), text: answer(&top, self.statement, "sorry") },
            Text { name: SOURCE.into(), text: self.source() },
            Text { name: PROVEN.into(), text: proven },
        ];
        if self.has_definitions() {
            texts.insert(0, Text { name: DEFINITIONS.into(), text: definitions });
        }
        json!(texts).to_string()
    }
}

/// What these files are called in an export. The two folders are the two worlds.
pub const DEFINITIONS: &str = "statement/Main.lean";
const OPEN: &str = "statement/Answer.lean";
const SOURCE: &str = "proof/Main.lean";
const PROVEN: &str = "proof/Answer.lean";

#[derive(Serialize, Deserialize)]
struct Text {
    name: String,
    text: String,
}

/// How Lean has to read each of them. A source without definitions that have to be the same can have several proofs at once.
fn options(name: &str, has_definitions: bool) -> Value {
    match name {
        SOURCE => {
            json!({"backward.privateInPublic": true, "backward.privateInPublic.warn": false, AT_ONCE: !has_definitions})
        }
        PROVEN => json!({"autoImplicit": false, AT_ONCE: false}),
        _ => {
            json!({"autoImplicit": false, "backward.privateInPublic": true, "backward.privateInPublic.warn": false, AT_ONCE: false})
        }
    }
}

/// These texts as files, with what Lean and nanoda have to know about each. An editor that knows Lean runs what is in a source as
/// soon as somebody opens it, so none of them has a name that it would know.
pub fn exported(texts: &str, axioms: &[String]) -> Option<Vec<(String, String)>> {
    let texts: Vec<Text> = serde_json::from_str(texts).ok()?;
    let others: Vec<_> = axioms.iter().filter(|name| !USUAL.contains(&&***name)).cloned().collect();
    let has_definitions = texts.iter().any(|text| text.name == DEFINITIONS);
    let mut files = vec![("nanoda.json".to_owned(), config("answer.ndjson", &others))];
    for Text { name, text } in texts {
        let name = [DEFINITIONS, OPEN, SOURCE, PROVEN].into_iter().find(|known| *known == name)?;
        let module = if [OPEN, PROVEN].contains(&name) { ANSWER } else { MODULE };
        let setup = json!({"name": module, "isModule": true, "importArts": {}, "dynlibs": [], "plugins": [],
            "options": options(name, has_definitions)});
        files.push((name.replace(".lean", ".json"), setup.to_string()));
        files.push((format!("{name}.data"), text));
    }
    Some(files)
}

/// How far something has come. Each of these says less than the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Written,
    Failed,
    Open,
    Elaborated,
    Assumed,
    Rechecked,
}

impl Stage {
    pub fn word(self) -> &'static str {
        match self {
            Self::Written => "source_written",
            Self::Failed => "elaboration_failed",
            Self::Open => "goals_remain",
            Self::Elaborated => "elaborated",
            Self::Assumed => "accepted_with_assumptions",
            Self::Rechecked => "independently_rechecked",
        }
    }
}

/// What has come of it.
pub struct Found {
    pub stage: Stage,
    /// Why it has come no further.
    pub why: String,
    /// One of the checkers has said no, and not only nothing.
    pub is_rejected: bool,
    /// What Lean says about the source.
    pub messages: Vec<Message>,
    /// What is wrong with the statement or its definitions, if they are not as they have to be.
    pub statement_trouble: String,
    /// With more time or more memory it could come further.
    pub is_limited: bool,
    /// What the definitions of the model name, as Lean has read them.
    pub defined: Vec<String>,
    /// What the statement consists of that comes from there.
    pub used: Vec<String>,
    /// The axioms that the proof needs, as the exported text has them.
    pub axioms: Vec<String>,
    /// How nanoda writes those that not everybody uses.
    pub assumed: String,
    /// How one of the checkers writes the statement, from what it has checked and not from the source.
    pub reads: String,
    /// What the checkers have printed.
    pub printed: String,
}

impl Found {
    pub fn new(stage: Stage, why: impl Into<String>) -> Self {
        let [statement_trouble, assumed, reads, printed] = [const { String::new() }; 4];
        let [defined, used, axioms] = [const { Vec::new() }; 3];
        let (messages, is_rejected, is_limited, why) = (Vec::new(), false, false, why.into());
        Self {
            stage,
            why,
            is_rejected,
            messages,
            statement_trouble,
            is_limited,
            defined,
            used,
            axioms,
            assumed,
            reads,
            printed,
        }
    }

    /// The axioms that not everybody uses.
    pub fn others(&self) -> impl Iterator<Item = &str> {
        self.axioms.iter().map(String::as_str).filter(|name| !USUAL.contains(name))
    }

    /// Why it is no accepted check, in a sentence.
    pub fn reason(&self) -> String {
        match self.stage {
            Stage::Assumed => format!(
                "The proof also rests on these axioms, which nobody has checked: {}.",
                self.others().collect::<Vec<_>>().join(", ")
            ),
            Stage::Written | Stage::Elaborated if !self.why.is_empty() => self.why.clone(),
            Stage::Failed => "Lean does not accept the source.".into(),
            _ => "The proof is not complete.".into(),
        }
    }
}

/// What one step has taken: its name, the time and the memory.
pub type Spent = (&'static str, Duration, u64);

/// Where all of this happens.
pub struct Bench<'a> {
    pub install: &'a Install,
    pub library: &'a Library,
    /// For this alone, and empty.
    pub folder: &'a Path,
    pub id: String,
    pub halt: &'a Halt,
    pub tell: &'a dyn Fn(Step),
    pub spent: Vec<Spent>,
    pub cpu_ms: u64,
}

/// What a program of Lean or a checker gets.
struct Run<'a> {
    name: &'static str,
    program: &'a str,
    words: Vec<String>,
    readable: Vec<&'a Path>,
    writable: &'a Path,
    wall_ms: u64,
    memory: u64,
    /// Takes what it prints.
    to: Option<&'a Path>,
}

/// What Lean has made of a source.
pub struct Read {
    folder: PathBuf,
    said: Vec<Message>,
    /// What Lemma's own program has found in there.
    defined: Vec<String>,
    files: Files,
}

/// How Lean has ended with a source.
enum Outcome {
    Read(Read),
    Refused(Vec<Message>),
    /// It has not come to its end, for this reason.
    Ended(String),
    /// The same, and with more time or more memory it could.
    Limited(String),
}

/// Who reads a file: Lean by itself, or the program of Lemma that looks at every part of it before, with a word for what it is.
#[derive(Clone, Copy)]
enum Reader {
    Lean,
    Own(&'static str),
}

/// What one of the checkers says.
enum Word {
    Yes(String),
    No(String),
    Nothing(String),
}

impl Bench<'_> {
    fn run(&mut self, run: Run<'_>) -> Result<Ran, Trouble> {
        let Run { name, program, words, readable, writable, wall_ms, memory, to } = run;
        let limits = Limits {
            wall_ms,
            cpu_ms: (wall_ms * 4).min(3_600_000),
            memory,
            processes: 4,
            output: 8 << 20,
            disk: 1 << 30,
            files: 1_000,
        };
        let programs = self.library.programs();
        let mut all: Vec<_> = self.library.folders().collect();
        all.extend(readable);
        let errand = Errand {
            id: &self.id,
            program: &programs.join(program),
            words,
            readable: all,
            writable: vec![writable],
            limits,
        };
        let mut sink = to.map(File::create_new).transpose().map_err(storage)?.map(BufWriter::new);
        let exits = Exits { place: None, stream: sink.as_mut().map(|sink| (sink as _, EXPORTED)) };
        let mut ran = sandbox::carry(self.install, errand, self.halt, exits).map_err(storage)?;
        if let Some(sink) = sink {
            sink.into_inner().map_err(|_| Trouble::new("storage"))?.sync_data().map_err(storage)?;
        }
        self.spent.push((name, ran.time, ran.peak_memory));
        self.cpu_ms += ran.cpu_ms;
        if !ran.is_clean {
            return Err(Trouble::new("cleanup"));
        }
        self.halt.check()?;
        match ran.status {
            Status::Refused => return Err(Trouble::new(ran.why.unwrap_or("sandbox_failed"))),
            Status::DiskLimit if ran.why == Some("disk_low") => return Err(Trouble::new("disk_low")),
            Status::Cancelled | Status::Lost => return Err(Trouble::new("sandbox_failed")),
            _ => {}
        }
        // Nobody has to learn where on this computer all of this is.
        let hidden = [self.folder].into_iter().chain(self.library.folders());
        let hidden: Vec<_> = hidden.map(|folder| folder.to_string_lossy().into_owned()).collect();
        [ran.stdout, ran.stderr] = [ran.stdout, ran.stderr].map(|said| without(said, &[], &hidden));
        Ok(ran)
    }

    /// Two new folders for one step: what it reads, and what it writes.
    fn folders(&self, name: &str) -> Result<[PathBuf; 2], Trouble> {
        let both = [self.folder.join(name).join("in"), self.folder.join(name).join("out")];
        for folder in &both {
            fs::create_dir_all(folder).map_err(storage)?;
        }
        Ok(both)
    }

    /// Has Lean read one file. What such files are called says nothing about whose they are, so each has a folder of its own.
    fn compile(
        &mut self,
        (name, reader): (&'static str, Reader),
        module: &str,
        text: &str,
        others: &[(&str, &Read)],
        options: Value,
        (wall_ms, memory): (u64, u64),
    ) -> Result<Outcome, Trouble> {
        let [input, output] = self.folders(name)?;
        let own: Vec<_> = others.iter().map(|(name, read)| (*name, &read.files)).collect();
        fs::write(input.join("setup.json"), self.library.setup(module, &own, false, options)).map_err(storage)?;
        let source = input.join(format!("{module}.lean"));
        fs::write(&source, text).map_err(storage)?;
        let [setup, source] = [&input.join("setup.json"), &source].map(|path| way(path));
        let words = match reader {
            Reader::Lean => {
                let [olean, ilean] = ["olean", "ilean"].map(|end| format!("{module}.{end}"));
                ["--setup", &setup, "--json", "-o", &olean, "-i", &ilean, &source].map(str::to_owned).into()
            }
            Reader::Own(what) => {
                let [own, program] = self.program(&input, "Statement", STATEMENT)?;
                ["--setup", &own, "--run", &program, &setup, &source, what].map(str::to_owned).into()
            }
        };
        let readable = [&*input].into_iter().chain(others.iter().map(|(_, read)| &*read.folder)).collect();
        let ran =
            self.run(Run { name, program: "lean.exe", words, readable, writable: &output, wall_ms, memory, to: None })?;
        let said = messages(&ran.stdout, 1);
        // A source could print this as well.
        let defined = if let Reader::Own(_) = reader { defined(&ran.stdout) } else { Vec::new() };
        let files = Files::at(output.join(module));
        let gib = memory >> 30;
        // Without the memory for a file of Mathlib it says that as if something was wrong with the source.
        let is_short_of_memory = ran.peak_memory >= memory / 100 * 95
            || said.iter().any(|one| one.is_error() && one.text.contains("failed to allocate"));
        Ok(match ran.status {
            Status::Exited if ran.code == Some(0) && files.is_whole() => {
                Outcome::Read(Read { folder: output, said, defined, files })
            }
            Status::Exited if ran.code == Some(0) => {
                Outcome::Ended("Lean was ended by the source itself before it was done.".into())
            }
            Status::Exited if is_short_of_memory => {
                Outcome::Limited(format!("Lean needs more than the {gib} GiB of memory that it may use."))
            }
            Status::Exited if said.iter().any(Message::is_error) => Outcome::Refused(said),
            Status::Exited => {
                let last = String::from_utf8_lossy(&ran.stderr);
                let last = last.trim_end().lines().last().unwrap_or("It has not said why.");
                Outcome::Ended(format!("Lean has ended before it was done. {}", cut(last, 500)))
            }
            Status::WallLimit | Status::CpuLimit => {
                Outcome::Limited(format!("Lean was not done after {} seconds.", wall_ms.div_ceil(1_000)))
            }
            _ => Outcome::Ended("Lean has printed or written far too much.".into()),
        })
    }

    /// Puts one of Lemma's own programs into this folder, with what Lean has to know to run it.
    fn program(&self, input: &Path, name: &str, text: &str) -> Result<[String; 2], Trouble> {
        let (own, program) = (input.join("own.json"), input.join(format!("{name}.lean")));
        fs::write(&own, self.library.setup(name, &[], false, json!({}))).map_err(storage)?;
        fs::write(&program, text).map_err(storage)?;
        Ok([way(&own), way(&program)])
    }

    /// Writes out what the theorem needs, down to the axioms. The first run finds out which proofs that takes, because to load all
    /// of those in Mathlib would take more memory than a program can have here. Nothing, or why there is no such text.
    fn export(
        &mut self,
        name: &'static str,
        module: &str,
        own: &[(&str, &Read)],
        to: &Path,
    ) -> Result<Option<String>, Trouble> {
        let [input, output] = self.folders(name)?;
        let files: Vec<_> = own.iter().map(|(name, read)| (*name, &read.files)).collect();
        let [own_setup, program] = self.program(&input, "Export", EXPORT)?;
        let setup = input.join("setup.json");
        fs::write(&setup, self.library.setup(module, &files, true, json!({}))).map_err(storage)?;
        let setup = way(&setup);
        let mut left = PATIENCE * 1_000;
        for to in [None, Some(to)] {
            let words = ["--setup", &own_setup, "--run", &program, &setup, "needed.txt", CHECKED].map(str::to_owned);
            let ran = self.run(Run {
                name,
                program: "lean.exe",
                words: words.into(),
                readable: [&*input].into_iter().chain(own.iter().map(|(_, read)| &*read.folder)).collect(),
                writable: &output,
                wall_ms: left,
                memory: 8 << 30,
                to,
            })?;
            left = left.saturating_sub(ran.time.as_millis() as u64).max(1);
            if ran.status == Status::WallLimit {
                return Ok(Some(format!("Lean was not done after {PATIENCE} seconds.")));
            }
            if ran.status != Status::Exited || ran.code != Some(0) {
                let last = String::from_utf8_lossy(&ran.stderr);
                return Ok(Some(cut(last.trim_end().lines().last().unwrap_or("Lean was not done."), 500)));
            }
        }
        Ok(None)
    }

    /// Whether one of the checkers accepts this. It says no with one of `refusals`, and `right` says whether what it has printed is
    /// what somebody prints who accepts it.
    fn ask(
        &mut self,
        name: &'static str,
        program: &str,
        words: Vec<String>,
        texts: &Path,
        refusals: &[i32],
        right: impl FnOnce(&str) -> bool,
    ) -> Result<Word, Trouble> {
        let [_, output] = self.folders(name)?;
        let (wall_ms, memory) = (PATIENCE * 1_000, 4 << 30);
        let ran = self.run(Run {
            name,
            program,
            words,
            readable: vec![texts],
            writable: &output,
            wall_ms,
            memory,
            to: None,
        })?;
        let [said, wrong] = [&ran.stdout, &ran.stderr].map(|said| String::from_utf8_lossy(said).replace("\r\n", "\n"));
        let wrong = cut(wrong.split("note: run with").next().unwrap_or_default().trim(), 800);
        Ok(match (ran.status, ran.code) {
            (Status::Exited, Some(0)) if right(&said) => Word::Yes(said),
            (Status::Exited, Some(code)) if refusals.contains(&code) => Word::No(wrong),
            (Status::Exited, Some(code)) if code > 0 && !wrong.is_empty() => Word::Nothing(wrong),
            (Status::WallLimit | Status::CpuLimit, _) => Word::Nothing("It was not done in time.".into()),
            _ => Word::Nothing("It has not ended as it should.".into()),
        })
    }

    /// Has the definitions read and then the statement, and says what is wrong with them if they are not as they have to be.
    fn read_statement(&mut self, task: &Task<'_>, texts: [&str; 2]) -> Result<Asked, Trouble> {
        let mut left = task.wall_ms + FIRST * 1_000;
        let mut definitions = None;
        let [definition, statement] = texts;
        for (name, module, text, of) in
            [("definitions", MODULE, definition, DEFINITIONS), ("statement", ANSWER, statement, OPEN)]
        {
            if module == MODULE && !task.has_definitions() {
                continue;
            }
            let before: Vec<_> = definitions.iter().map(|read| (MODULE, read)).collect();
            let limits = (left, task.memory);
            let start = self.spent.len();
            let read = self.compile(
                (name, Reader::Own(name)),
                module,
                text,
                &before,
                options(of, task.has_definitions()),
                limits,
            )?;
            left = left.saturating_sub(self.spent[start].1.as_millis() as u64).max(1);
            match read {
                Outcome::Read(read) if module == MODULE => definitions = Some(read),
                Outcome::Read(statement) => {
                    return Ok(Asked::Read { definitions, statement: Box::new(statement) });
                }
                Outcome::Refused(said) => return Ok(Asked::Wrong(format!("In the {name}: {}", joined(&said)), false)),
                Outcome::Ended(why) => return Ok(Asked::Wrong(format!("In the {name}: {why}"), false)),
                Outcome::Limited(why) => return Ok(Asked::Wrong(format!("In the {name}: {why}"), true)),
            }
        }
        Err(Trouble::new("sandbox_failed"))
    }

    /// What is wrong with the definitions and the statement, if anything is.
    pub fn trouble(&mut self, task: &Task<'_>) -> Result<Option<String>, Trouble> {
        let [definitions, statement, _] = task.own();
        Ok(match self.read_statement(task, [&definitions, &statement])? {
            Asked::Read { .. } => None,
            Asked::Wrong(why, _) => Some(why),
        })
    }

    /// Has Lean read the statement and the source, each on its own, and then whether the theorem has this statement. If that is so,
    /// it is worth a [`check`](Self::check).
    pub fn read(&mut self, task: &Task<'_>) -> Result<(Found, Option<Ready>), Trouble> {
        let [definitions, statement, answer] = task.own();
        (self.tell)(Step::Compiling("a proof in Lean"));
        // This comes first. So the time for the source is not spent on what Windows needs to read Mathlib for the first time.
        let asked = self.read_statement(task, [&definitions, &statement])?;
        let limits = (task.wall_ms, task.memory);
        let work = match self.compile(
            ("source", Reader::Lean),
            MODULE,
            &task.source(),
            &[],
            options(SOURCE, task.has_definitions()),
            limits,
        )? {
            Outcome::Read(read) => Ok(read),
            Outcome::Ended(why) => Err(Found::new(Stage::Written, why)),
            Outcome::Limited(why) => Err(Found { is_limited: true, ..Found::new(Stage::Written, why) }),
            Outcome::Refused(messages) => {
                let is_open = messages.iter().filter(|one| one.is_error()).all(Message::is_open_goal);
                Err(Found { messages, ..Found::new(if is_open { Stage::Open } else { Stage::Failed }, "") })
            }
        };
        let (asked, statement_trouble, is_limited) = match asked {
            Asked::Read { definitions, statement } => (Some((definitions, *statement)), String::new(), false),
            Asked::Wrong(why, is_limited) => (None, why, is_limited),
        };
        let work = match work {
            Ok(work) => work,
            Err(found) => {
                let is_limited = is_limited || found.is_limited;
                return Ok((Found { statement_trouble, is_limited, ..found }, None));
            }
        };
        let messages = work.said.clone();
        let defined =
            asked.iter().flat_map(|(definitions, _)| definitions).flat_map(|read| read.defined.clone()).collect();
        let used = asked.iter().flat_map(|(_, statement)| statement.defined.clone()).collect();
        let found =
            Found { messages, statement_trouble, is_limited, defined, used, ..Found::new(Stage::Elaborated, "") };
        if work.said.iter().any(Message::is_sorry) {
            return Ok((Found { stage: Stage::Open, why: "The source uses sorry.".into(), ..found }, None));
        }
        let Some((definitions, statement)) = asked else {
            let why = "The statement cannot be used as it is, see statement_trouble.".into();
            return Ok((Found { why, ..found }, None));
        };
        let theorem = task.theorem;
        let limits = (task.wall_ms + AGAIN * 1_000, task.memory);
        let own = &[(MODULE, &work)];
        let answer = self.compile(
            ("answer", Reader::Lean),
            ANSWER,
            &answer,
            own,
            options(PROVEN, task.has_definitions()),
            limits,
        )?;
        let (why, is_limited) = match answer {
            Outcome::Read(answer) => return Ok((found, Some(Ready { definitions, statement, work, answer }))),
            Outcome::Refused(said) => {
                (format!("{theorem} is no proof of the statement as given. {}", joined(&said)), false)
            }
            Outcome::Ended(why) => (why, false),
            Outcome::Limited(why) => (format!("With {theorem} as the proof of the statement: {why}"), true),
        };
        Ok((Found { why, is_limited, ..found }, None))
    }

    /// Lean has read all of it. Now others look at what it has made of that.
    pub fn check(&mut self, ready: Ready, mut found: Found) -> Result<Found, Trouble> {
        (self.tell)(Step::Checking);
        let Ready { definitions, statement, work, answer } = ready;
        let texts = self.folder.join("texts");
        fs::create_dir(&texts).map_err(storage)?;
        let [asked, given] = ["statement.ndjson", "answer.ndjson"].map(|name| texts.join(name));
        // Whoever writes out the statement cannot see anything that the source has made.
        let own: Vec<_> = definitions.iter().map(|read| (MODULE, read)).chain([(ANSWER, &statement)]).collect();
        let mut trouble = self.export("statement-text", ANSWER, &own, &asked)?;
        if trouble.is_none() {
            trouble = self.export("answer-text", ANSWER, &[(MODULE, &work), (ANSWER, &answer)], &given)?;
        }
        if let Some(why) = trouble {
            found.why = format!("What the proof rests on could not be written out for other checkers. {why}");
            return Ok(found);
        }
        let (Some(believed), Some(axioms)) = (read_axioms(&asked), read_axioms(&given)) else {
            found.why = "What was written out for other checkers lacks the theorem.".into();
            return Ok(found);
        };
        found.axioms = axioms;
        let others: Vec<_> = found.others().map(str::to_owned).collect();
        if others.iter().any(|name| name == "sorryAx") {
            (found.stage, found.why) = (Stage::Open, "The proof rests on sorry, although Lean has not said so.".into());
            return Ok(found);
        }
        // Lemma has seen to that before. The one that it has itself is the proof that is missing.
        if let Some(one) = believed.iter().find(|one| !USUAL.contains(&&***one) && *one != "sorryAx") {
            found.why = format!("The statement itself rests on the axiom {one}.");
            return Ok(found);
        }
        // nanoda does not tell such a name from others that read the same.
        if let Some(name) = others.iter().find(|name| name.contains('«')) {
            found.why = format!(
                "The proof rests on the axiom {name}, and not every checker can tell that name from others. Give the axiom a name of \
                    Latin letters and digits."
            );
            return Ok(found);
        }
        let start = Instant::now();
        let compared = compare(&asked, &given, CHECKED, &|| self.halt.check().is_err());
        self.spent.push(("comparison", start.elapsed(), 0));
        self.halt.check()?;
        fs::write(texts.join("nanoda.json"), config(&way(&given), &others)).map_err(storage)?;
        // This one ends as if it had crashed when it does not accept something.
        let words = vec![way(&texts.join("nanoda.json"))];
        let nanoda = self.ask("nanoda", "nanoda_bin.exe", words, &texts, &[1, 101], is_checked)?;
        // The other one knows no more than the usual axioms.
        let con_ron = match others.is_empty() {
            false => Word::Nothing(String::new()),
            true => {
                let words = vec!["--jobs=4".into(), "--compare".into(), way(&asked), way(&given)];
                self.ask("con-ron", "con-ron.exe", words, &texts, &[1], is_compared)?
            }
        };
        for (name, word) in [("nanoda", &nanoda), ("con-ron", &con_ron)] {
            if let Word::Yes(said) = word {
                found.printed += &format!("{name}:\n{}\n", cut(said, 6_000).trim_end());
            }
        }
        if let Word::Yes(said) = &nanoda {
            let mut printed = said.split("\n\n");
            found.reads = cut(printed.find(|one| one.starts_with("theorem ")).unwrap_or_default().trim_end(), 2_000);
            // It can print the same one more than once.
            let assumed: BTreeSet<_> =
                said.split("\n\n").map(str::trim).filter(|one| one.starts_with("axiom ")).collect();
            let assumed: Vec<_> = assumed.into_iter().collect();
            found.assumed = cut(&assumed.join("\n\n"), 6_000);
        }
        (found.stage, found.why, found.is_rejected) = judge(compared, con_ron, nanoda, others.is_empty());
        Ok(found)
    }
}

/// How far a proof has got by what everybody says who has looked at it, why no further, and whether it was turned down. It gets
/// all the way only if nobody is missing. `is_usual` says that it needs no axiom besides the usual ones.
fn judge(compared: Compared, con_ron: Word, nanoda: Word, is_usual: bool) -> (Stage, String, bool) {
    let (stage, why) = match (compared, con_ron, nanoda) {
        (Compared::Same, Word::Yes(_), Word::Yes(_)) => (Stage::Rechecked, String::new()),
        (_, Word::No(why), _) => {
            return (Stage::Elaborated, format!("The checker con-ron says no. {why}"), true);
        }
        (Compared::Other(name), Word::Yes(_), _) => (
            Stage::Elaborated,
            format!(
                "For con-ron this is a proof of the statement, and for Lemma it is not: {name} is not the same in both."
            ),
        ),
        (Compared::Other(name), Word::Nothing(_), _) => {
            let what = if name == CHECKED {
                "Another statement was proven".to_owned()
            } else {
                format!("{name} means something else there")
            };
            let why = format!("What was proven is not the statement as given. {what}, see read_by_nanoda.");
            return (Stage::Elaborated, why, true);
        }
        (Compared::Unreadable | Compared::Stopped, ..) => {
            (Stage::Elaborated, "Lemma could not compare what was proven with the statement.".into())
        }
        (_, _, Word::No(why)) => (Stage::Elaborated, format!("The checker nanoda does not accept it. {why}")),
        (_, Word::Nothing(_), Word::Yes(_)) if !is_usual => (Stage::Assumed, String::new()),
        (_, Word::Nothing(why), _) if is_usual => {
            (Stage::Elaborated, format!("The checker con-ron has no result. {why}"))
        }
        (_, _, Word::Nothing(why)) => (Stage::Elaborated, format!("The checker nanoda has no result. {why}")),
        (_, Word::Nothing(why), _) => (Stage::Elaborated, why),
    };
    (stage, why, false)
}

/// How it is with the statement.
enum Asked {
    Read {
        definitions: Option<Read>,
        statement: Box<Read>,
    },
    /// Why it cannot be used, and whether more time or more memory could change that.
    Wrong(String, bool),
}

/// What Lean has made of the definitions, if there are any, of the statement, of the source, and of source and statement together.
pub struct Ready {
    definitions: Option<Read>,
    statement: Read,
    work: Read,
    answer: Read,
}

/// What Lean has to say about something that Lemma has written. Where that is in there tells nobody anything.
fn joined(said: &[Message]) -> String {
    let wrong = said.iter().filter(|one| one.is_error()).map(|one| &*one.text).collect::<Vec<_>>().join("\n");
    cut(&wrong, 3_000)
}

/// What Lemma's own program says that the definitions name, or that the statement consists of.
fn defined(printed: &[u8]) -> Vec<String> {
    #[derive(Deserialize)]
    struct Said {
        defined: Vec<String>,
    }
    let said = String::from_utf8_lossy(printed);
    said.lines().filter_map(|line| serde_json::from_str::<Said>(line).ok()).flat_map(|said| said.defined).collect()
}

/// What nanoda has to know. Without all of the axioms in there it would only say that one is missing. It prints the others, because
/// whoever believes them has to know what they say.
fn config(text: &str, others: &[String]) -> String {
    let permitted: Vec<_> = USUAL.into_iter().chain(others.iter().map(String::as_str)).collect();
    let shown: Vec<_> = [CHECKED].into_iter().chain(others.iter().map(String::as_str)).collect();
    let printing = json!({"all": false, "explicit": false, "universes": false, "notation": true, "proofs": false, "indent": 2,
        "width": 100, "declar_sep": "\n\n"});
    json!({"export_file_path": text, "use_stdin": false, "num_threads": 4, "stack_size_bytes": 256 << 20,
        "permitted_axioms": permitted, "unpermitted_axiom_hard_error": true, "nat_extension": true, "string_extension": true,
        "pp_declars": shown, "pp_to_stdout": true, "print_success_message": true, "pp_options": printing})
    .to_string()
}

/// Whether this is what con-ron prints about a theorem that is there and proves the statement. An empty text would be fine with it
/// as well, and so would a statement that leaves something else open that only the model has filled in.
fn is_compared(said: &str) -> bool {
    let filled: Vec<_> = said.lines().filter(|line| line.ends_with(" justified by the solution")).collect();
    filled == [format!("con-ron: theorem {CHECKED} justified by the solution")]
}

fn is_checked(said: &str) -> bool {
    said.contains(&format!("theorem {CHECKED}")) && said.trim_end().ends_with("declarations with no errors")
}

/// The axioms in an exported text, or nothing if it does not have the theorem. Each name there is a part with the number of the
/// name before it. A part that is no plain word stands in « », so no name looks like another one.
fn read_axioms(text: &Path) -> Option<Vec<String>> {
    #[derive(Deserialize)]
    struct Text {
        pre: usize,
        str: String,
    }
    #[derive(Deserialize)]
    struct Number {
        pre: usize,
        i: u64,
    }
    #[derive(Deserialize)]
    struct Named {
        name: usize,
    }
    #[derive(Deserialize)]
    struct Line {
        r#in: Option<usize>,
        str: Option<Text>,
        num: Option<Number>,
        axiom: Option<Named>,
        thm: Option<Named>,
    }
    let mut names = vec![String::new()];
    let (mut axioms, mut has_theorem) = (Vec::new(), false);
    let mut lines = BufReader::with_capacity(1 << 20, File::open(text).ok()?);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        // Nearly everything else is about terms.
        if [&b"{\"in\""[..], b"{\"axiom\"", b"{\"thm\""].iter().any(|start| line.starts_with(start)) {
            let read: Line = serde_json::from_slice(&line).ok()?;
            let named = |named: Named| names.get(named.name).cloned();
            let own = |pre: usize, own: String| {
                let before = names.get(pre)?;
                // The first of the names has nothing in it.
                Some(if pre == 0 { own } else { format!("{before}.{own}") })
            };
            if let Some(name) = read.axiom {
                axioms.push(named(name)?);
            } else if let Some(name) = read.thm {
                has_theorem |= named(name)? == CHECKED;
            } else {
                let name = match (read.str, read.num) {
                    (Some(part), _) => own(part.pre, written(&part.str))?,
                    (_, Some(part)) => own(part.pre, part.i.to_string())?,
                    _ => return None,
                };
                // They come one after the other.
                if read.r#in != Some(names.len()) {
                    return None;
                }
                names.push(name);
            }
        }
        line.clear();
    }
    has_theorem.then_some(axioms)
}

fn way(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Not more than so many bytes of it.
pub fn cut(text: &str, most: usize) -> String {
    let end = text.floor_char_boundary(most);
    if end < text.len() { format!("{} [...]", &text[..end]) } else { text.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const YES: &str = "con-ron: accepted 281 declarations, 1 axioms justified by the solution texts\\answer.ndjson (24 declarations \
        accepted) (--verified)\ncon-ron: theorem lemma_check justified by the solution\n";

    #[test]
    fn only_the_words_of_somebody_who_has_seen_the_theorem_count() {
        assert!(is_compared(YES));
        // This is what it says about two empty texts.
        assert!(!is_compared("con-ron: accepted 0 declarations, 0 axioms justified by the solution (--verified)\n"));
        let other = YES.to_owned() + "con-ron: def Good justified by the solution\n";
        assert!(!is_compared(&other), "something else was left open, and only the model has filled that in");
        assert!(!is_compared(&YES.replace("lemma_check", "lemma_check2")));
        assert!(is_checked("theorem lemma_check : True := _\n\nChecked 39 declarations with no errors\n"));
        assert!(!is_checked("Checked 39 declarations with no errors\n"));
        assert!(!is_checked("theorem lemma_check : True := _\n\nChecked 39 declarations with 1 error\n"));
    }

    #[test]
    fn the_axioms_are_those_of_the_text_and_not_what_anybody_says_about_them() {
        let folder = std::env::temp_dir().join(format!("lemma-axioms-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let read = |lines: &[&str]| {
            let path = folder.join("text.ndjson");
            fs::write(&path, lines.join("\n") + "\n").unwrap();
            read_axioms(&path)
        };
        let names = [
            r#"{"meta":{"exporter":{"name":"lean4export"}}}"#,
            r#"{"in":1,"str":{"pre":0,"str":"lemma_check"}}"#,
            r#"{"in":2,"str":{"pre":0,"str":"Nat"}}"#,
            r#"{"in":3,"str":{"pre":2,"str":"harmless"}}"#,
            r#"{"in":4,"num":{"pre":3,"i":7}}"#,
        ];
        let axiom = r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":4,"type":1}}"#;
        let theorem = r#"{"thm":{"levelParams":[],"name":1,"type":1,"value":2}}"#;
        assert_eq!(read(&[&names[..], &[axiom, theorem]].concat()), Some(vec!["Nat.harmless.7".into()]));
        assert_eq!(read(&[&names[..], &[theorem]].concat()), Some(Vec::new()));
        // Without the theorem, with a name that nobody has given, or cut off, it says nothing.
        assert_eq!(read(&[&names[..], &[axiom]].concat()), None);
        assert_eq!(read(&[&names[..4], &[axiom, theorem]].concat()), None);
        assert_eq!(read(&[&names[..], &[theorem, r#"{"axiom":{"na"#]].concat()), None);
        assert_eq!(read(&[]), None);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn two_different_names_never_look_alike() {
        let folder = std::env::temp_dir().join(format!("lemma-names-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("text.ndjson");
        let name = |parts: &[Value]| {
            let mut lines = Vec::new();
            for (at, part) in parts.iter().enumerate() {
                let part = if part.is_u64() { ("num", "i", part) } else { ("str", "str", part) };
                lines.push(json!({"in": at + 1, part.0: {"pre": at, part.1: part.2}}).to_string());
            }
            let theorem = parts.len() + 1;
            lines.push(json!({"in": theorem, "str": {"pre": 0, "str": CHECKED}}).to_string());
            lines.push(json!({"axiom": {"name": parts.len()}}).to_string());
            lines.push(json!({"thm": {"name": theorem}}).to_string());
            fs::write(&path, lines.join("\n") + "\n").unwrap();
            read_axioms(&path).unwrap().remove(0)
        };
        let names = [
            (name(&[json!("Classical"), json!("choice")]), "Classical.choice"),
            (name(&[json!("Classical.choice")]), "«Classical.choice»"),
            // This one begins with a letter of another alphabet.
            (name(&[json!("\u{421}lassical"), json!("choice")]), "«\u{421}lassical».choice"),
            (name(&[json!("a"), json!(7)]), "a.7"),
            (name(&[json!("a"), json!("7")]), "a.«7»"),
            (name(&[json!("a\u{200b}")]), "«a\\u{200b}»"),
            (name(&[json!("")]), "«»"),
        ];
        for (read, expected) in names {
            assert_eq!(read, expected);
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn whatever_is_less_than_a_whole_check_says_why() {
        let with = |stage, why: &str, axioms: &[&str]| {
            let axioms = axioms.iter().map(|name| (*name).to_owned()).collect();
            Found { axioms, ..Found::new(stage, why) }.reason()
        };
        let said = with(Stage::Assumed, "", &["propext", "h", "k"]);
        assert_eq!(said, "The proof also rests on these axioms, which nobody has checked: h, k.");
        assert_eq!(with(Stage::Elaborated, "Lean needs more.", &[]), "Lean needs more.");
        assert_eq!(with(Stage::Failed, "", &[]), "Lean does not accept the source.");
        assert_eq!(with(Stage::Open, "", &[]), "The proof is not complete.");
        assert!(
            Stage::Written < Stage::Failed && Stage::Elaborated < Stage::Assumed && Stage::Assumed < Stage::Rechecked
        );
    }

    #[test]
    fn a_proof_is_rechecked_only_if_everybody_says_so() {
        use Compared::{Other, Same, Stopped, Unreadable};
        let word = |kind: char| match kind {
            'y' => Word::Yes("fine".into()),
            'n' => Word::No("wrong".into()),
            _ => Word::Nothing("too slow".into()),
        };
        let compared = |kind: char| match kind {
            's' => Same,
            'o' => Other("own".into()),
            'u' => Unreadable,
            _ => Stopped,
        };
        for (compared_, con_ron, nanoda) in
            "soux".chars().flat_map(|a| "yn-".chars().flat_map(move |b| "yn-".chars().map(move |c| (a, b, c))))
        {
            for is_usual in [true, false] {
                let (stage, why, is_rejected) = judge(compared(compared_), word(con_ron), word(nanoda), is_usual);
                let case = format!("{compared_}{con_ron}{nanoda} {is_usual}");
                assert_eq!(stage == Stage::Rechecked, (compared_, con_ron, nanoda) == ('s', 'y', 'y'), "{case}");
                // Other axioms leave con-ron out, and then this is as far as it goes.
                let is_assumed = !is_usual && con_ron == '-' && nanoda == 'y' && compared_ == 's';
                assert_eq!(stage == Stage::Assumed, is_assumed, "{case}");
                assert_eq!(why.is_empty(), stage != Stage::Elaborated, "{case}");
                assert_eq!(is_rejected, con_ron == 'n' || compared_ == 'o' && con_ron == '-', "{case}");
            }
        }
    }
}
