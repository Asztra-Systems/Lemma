//! Between programs and what is kept of them: what a program reads, what it leaves, and what one of Lemma's own checkers says
//! about it. A model can name a checker and files. It never says what runs, and nothing that it writes counts as a check.

use std::fs::File;
use std::io::Seek as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lemma_exec::place::sum;
use serde::Deserialize;
use serde_json::{Value, json};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use super::evidence::{Archive, Artifact, Begin, Ended, FLOOR, Job, Judged, Room, Verdict, Whence};
use super::sandbox::{self, Install, Limits, Ran, Status, hex};
use super::sat::programs::{self, Opened};
use super::sat::refutation;
use super::{Compute, Halt, LEAN_CHECK, MEMORY, Output, Step, Trouble, UNCLEAR, unconfirmed};
use crate::cancel::lock;
use crate::engine::{Cited, Control};
use crate::store::{self, Refusal};
use crate::workspace::Permission;

/// The version of Python that `exec/package.ps1` puts beside Lemma. Its files are known by their hashes.
const PYTHON: &str = "3.14.11";
/// Where the command line keeps what belongs to its conversations.
pub const SCOPE: &str = "cli";

pub struct Lab {
    pub(super) install: Arc<Install>,
    /// Where the tools are that everybody here shares.
    tools: PathBuf,
    /// Where the kept files are, and whose.
    home: PathBuf,
    scope: String,
    archive: Mutex<Option<Archive>>,
}

/// What one program gets from here and leaves here.
#[derive(Default)]
pub struct Bench {
    inputs: Vec<Held>,
    outputs: Vec<Output>,
    /// Which of these Lemma has written itself. They are whole, whatever becomes of the program.
    own: Vec<&'static str>,
    room: Option<Room>,
    paths: Vec<(PathBuf, String)>,
    /// Its key and its ID in the records.
    job: Option<(i64, String)>,
    /// Why nobody will find this in the records.
    pub unrecorded: Option<Refusal>,
}

/// A kept file that is what it was when somebody has kept it. Nobody can change or remove it for as long as this is there.
pub(super) struct Held {
    pub artifact: Artifact,
    pub path: PathBuf,
    file: File,
}

/// What runs, for the record of it. What every program has in common comes from here.
pub struct Record<'a> {
    pub kind: &'static str,
    /// What the model has written, if that is what runs.
    pub program: Option<&'a str>,
    /// What it has asked for.
    pub parameters: Value,
    /// What it has got.
    pub environment: Value,
}

impl Bench {
    pub fn inputs(&self) -> &[(PathBuf, String)] {
        &self.paths
    }

    /// Where it may put what shall be kept, and how much of that.
    pub fn exit(&self) -> Option<(&Path, u64)> {
        self.room.as_ref().map(|room| (room.directory(), room.bytes))
    }

    /// Says that Lemma has written this one itself.
    pub fn has_own(&mut self, name: &'static str) {
        self.own.push(name);
    }

    /// From here on only these are waited for.
    pub fn expect(&mut self, names: &[&str]) {
        self.outputs.retain(|output| names.contains(&&*output.name));
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.outputs.iter().map(|output| &*output.name)
    }

    pub fn record(&self) -> Option<&str> {
        self.job.as_ref().map(|(_, id)| &**id)
    }
}

/// Something that was kept of a program.
pub struct Kept {
    pub name: String,
    pub id: String,
    pub bytes: u64,
    pub hash: String,
}

impl From<Artifact> for Kept {
    fn from(one: Artifact) -> Self {
        Self { name: one.name, id: one.id, bytes: one.bytes, hash: one.hash }
    }
}

/// What was kept of a program, and what it had announced and was not, each with the reason.
type Left = (Vec<Kept>, Vec<(String, &'static str)>);

impl Lab {
    pub fn new(install: Arc<Install>, home: &Path) -> Self {
        Self::at(install, home, home, SCOPE)
    }

    /// For somebody who shares the tools and nothing else.
    pub fn at(install: Arc<Install>, tools: &Path, home: &Path, scope: &str) -> Self {
        let (tools, home, scope) = (tools.to_owned(), home.to_owned(), scope.to_owned());
        Self { install, tools, home, scope, archive: Mutex::default() }
    }

    pub(super) fn with<T>(&self, work: impl FnOnce(&mut Archive) -> Result<T, Refusal>) -> Result<T, Refusal> {
        let mut held = lock(&self.archive);
        if held.is_none() {
            *held = Some(Archive::open(&self.home, &self.scope, store::wall())?);
        }
        let Some(archive) = held.as_mut() else { return Err("evidence_unavailable") };
        let done = work(archive);
        // Somebody else can have it for hours. Whoever has waited once has done enough for that.
        archive.hurry(matches!(done, Err("evidence_busy")));
        done
    }

    /// The programs in this language that have run for this question so far.
    pub fn earlier(&self, run: &str, kind: &str) -> Vec<String> {
        self.with(|archive| archive.earlier(run, kind)).unwrap_or_default()
    }

    /// Whether this is what a program has left at some time, and there is an exact copy of it.
    pub fn has_made(&self, hash: &str) -> bool {
        self.with(|archive| archive.has_made(hash)).unwrap_or_default()
    }

    /// What somebody has to know about these files who decides whether a program may read them.
    pub fn describe(&self, ids: &[String]) -> Vec<String> {
        let one = |id: &String| match self.with(|archive| archive.find(id)) {
            Ok(Some(one)) => {
                let whose = if one.job.is_none() { ", a copy of a file of yours" } else { "" };
                format!("{} ({id}, {}{whose})", one.name, super::size(one.bytes))
            }
            _ => id.clone(),
        };
        ids.iter().map(one).collect()
    }

    /// Whether a file is still what was kept. This reads all of it.
    pub fn intact(archive: &Archive, artifact: &Artifact, halt: &Halt) -> Result<bool, Trouble> {
        hold(&archive.content(&artifact.hash), artifact, halt).map(|file| file.is_some())
    }

    /// Finds these files as they were kept. Reading them again takes a while if they are large.
    pub(super) fn bring(&self, ids: &[String], halt: &Halt) -> Result<Vec<Held>, Trouble> {
        let mut found = Vec::new();
        for id in ids {
            let unknown = || Trouble::new("artifact_unknown").with(format!("There is no {}.", shown(id)));
            let find = |archive: &mut Archive| Ok(archive.find(id)?.map(|one| (archive.content(&one.hash), one)));
            let (path, artifact) = self.with(find).map_err(Trouble::new)?.ok_or_else(unknown)?;
            if artifact.gone.is_some() {
                return Err(Trouble::new("artifact_gone").with(format!("Somebody has removed {id}.")));
            }
            match hold(&path, &artifact, halt)? {
                Some(file) => found.push(Held { artifact, path, file }),
                None => {
                    return Err(Trouble::new("artifact_damaged").with(format!("{id} is not what was kept.")));
                }
            }
        }
        Ok(found)
    }

    /// Opens a kept file to read it here. Also says what its hash is.
    pub fn open(&self, id: &str, halt: &Halt) -> Result<(File, String), Trouble> {
        let held = self.bring(&[id.to_owned()], halt)?.pop();
        held.map(|one| (one.file, one.artifact.hash)).ok_or(Trouble::new("artifact_unknown"))
    }

    /// What was asked about this formula in the same conversation before, or for a question that is saved nowhere, with what
    /// has come of each. The latest first.
    pub fn solved(&self, whence: &Whence, kind: &str, formula: &str) -> Vec<(Job, Vec<Artifact>)> {
        let all = self.with(|archive| {
            let jobs = archive.about_formula(whence, kind, formula)?;
            jobs.into_iter().map(|job| archive.made_by(job.key).map(|made| (job, made))).collect()
        });
        all.unwrap_or_default()
    }

    /// Finds what a program wants to read, and makes room for what it wants to keep.
    pub fn prepare(&self, inputs: &[String], outputs: &[Output], halt: &Halt) -> Result<Bench, Trouble> {
        let inputs = self.bring(inputs, halt)?;
        let bytes = outputs.iter().map(Output::bytes).sum();
        let room = match outputs.is_empty() {
            true => None,
            false => Some(self.with(|archive| archive.reserve(bytes, FLOOR)).map_err(Trouble::new)?),
        };
        let paths = inputs.iter().map(|one| (one.path.clone(), one.artifact.id.clone())).collect();
        Ok(Bench { inputs, outputs: outputs.to_vec(), room, paths, ..Bench::default() })
    }

    /// Writes down that a program begins. Without that it can still run, unless it reads or leaves something.
    pub fn begin(
        &self,
        bench: &mut Bench,
        whence: &Whence,
        record: Record<'_>,
        limits: &Limits,
    ) -> Result<(), Trouble> {
        let Record { kind, program, mut parameters, environment: own } = record;
        let outputs: Vec<_> = bench.outputs.iter().map(|one| json!([one.name, one.megabytes])).collect();
        (parameters["outputs"], parameters["limits"]) = (outputs.into(), numbers(limits));
        let mut environment = self.environment();
        // A program of a model needs it, also one in C++. One of Lemma's own does not.
        if program.is_some() {
            environment["python"] = PYTHON.into();
            environment["runtime"] = hex(&self.install.listing).into();
        }
        for (name, value) in own.as_object().into_iter().flatten() {
            environment[name] = value.clone();
        }
        let roles: Vec<_> = (1..=bench.inputs.len()).map(|at| at.to_string()).collect();
        let inputs = bench.inputs.iter().map(|one| &one.artifact);
        let uses: Vec<_> = inputs.zip(roles.iter().map(|role| &**role)).collect();
        let begin = Begin { kind, whence, program, parameters, environment, uses: &uses };
        match self.with(|archive| archive.begin(&begin)) {
            Ok(job) => bench.job = Some(job),
            Err(code) if !bench.inputs.is_empty() || !bench.outputs.is_empty() => return Err(Trouble::new(code)),
            Err(code) => bench.unrecorded = Some(code),
        }
        Ok(())
    }

    pub(super) fn environment(&self) -> Value {
        json!({"lemma": env!("CARGO_PKG_VERSION"), "helper": hex(&self.install.helper.hash)})
    }

    /// Takes what the program has left, if it has completed and nothing of it runs any more, and writes down how it has ended.
    pub fn end(&self, mut bench: Bench, ran: &Ran, outcome: &str, code: Option<String>, mut printed: Value) -> Left {
        if ran.has_left_others {
            printed["ended_with_it"] = "processes that it had started".into();
        }
        let (mut kept, mut missing) = Left::default();
        let mut made = Vec::new();
        if let Some(room) = &bench.room {
            for output in &bench.outputs {
                let path = room.directory().join(&output.name);
                let is_own = bench.own.contains(&&*output.name);
                let taken = match () {
                    // Whatever is there can be half of it.
                    () if !is_own && (outcome != "completed" || !ran.is_clean || ran.is_short()) => {
                        Err("not_completed")
                    }
                    () => match std::fs::symlink_metadata(&path) {
                        Err(_) => Err("not_there"),
                        Ok(about) if !about.is_file() => Err("no_plain_file"),
                        Ok(_) => self.take(&path, output),
                    },
                };
                match taken {
                    Ok(one) => made.push(one),
                    Err(why) => missing.push((output.name.clone(), why)),
                }
            }
        }
        let (time, cpu_ms, memory) = (ran.time.as_millis() as u64, ran.cpu_ms, ran.peak_memory);
        let ended = Ended { outcome: outcome.to_owned(), code, ms: time, cpu_ms, memory, printed };
        if let Some((job, _)) = bench.job.take() {
            match self.with(|archive| archive.end(job, &ended, &made)) {
                Ok(all) => kept = all.into_iter().map(Kept::from).collect(),
                // Without this nobody could say what they are.
                Err(code) => missing.extend(made.into_iter().map(|(name, ..)| (name, code))),
            }
        }
        (kept, missing)
    }

    fn take(&self, path: &Path, output: &Output) -> Result<(String, String, u64), &'static str> {
        let taken = self.with(|archive| Ok(archive.take(path, output.bytes())))?;
        match taken {
            Ok((hash, bytes)) => Ok((output.name.clone(), hash, bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => Err("too_large"),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Err("no_plain_file"),
            Err(_) => Err("storage"),
        }
    }

    /// Nobody will ever know how this one has ended.
    pub fn lose(&self, run: &str, operation: u32) -> Vec<Kept> {
        if !Archive::exists(&self.home).unwrap_or_default() {
            return Vec::new();
        }
        let kept = self.with(|archive| archive.lose(run, operation)).unwrap_or_default();
        kept.into_iter().map(Kept::from).collect()
    }

    /// See [`Archive::sweep`].
    pub fn sweep(&self) {
        Archive::sweep(&self.home);
    }

    /// Lets a checker look at these files, unless it has done so before and nothing is different. Returns its verdict, and
    /// whether this is the first time that somebody asks for it at this point.
    pub fn check(
        &self,
        adapter: &Adapter,
        ids: &[String; 2],
        whence: &Whence,
        is_again: bool,
        halt: &Halt,
    ) -> Result<(Verdict, bool), Trouble> {
        let programs = match adapter.means {
            Means::Script(_) => self.install.whole().map(|()| None),
            Means::Refutation => match self.install.missing() {
                Some(why) => Err(why),
                None => self.install.solver().map(Some),
            },
        };
        let programs = programs.map_err(Trouble::new)?;
        let found = self.bring(ids, halt)?;
        let [problem, witness] = &*found else { return Err(Trouble::new("artifact_unknown")) };
        let mut environment = self.environment();
        // Everything that the verdict depends on. The names are in its claim, and somebody else's name for the same bytes would not
        // tell anybody what was checked.
        let mut about = json!({
            "checker": adapter.name, "version": adapter.version, "helper": environment["helper"],
            adapter.roles[0]: problem.artifact.hash, adapter.roles[1]: witness.artifact.hash,
            "names": [problem.artifact.id, witness.artifact.id],
        });
        match &programs {
            None => {
                let script = adapter.script().unwrap_or_default();
                about["script"] = hex(&sum(&mut script.as_bytes()).map_err(|_| Trouble::new("storage"))?).into();
                about["runtime"] = hex(&self.install.listing).into();
                (environment["python"], environment["runtime"]) = (PYTHON.into(), about["runtime"].clone());
            }
            // One half of it is a part of this Lemma. Whoever changes what that accepts gives it another version.
            Some(programs) => {
                (about["lemma"], about["cake_lpr"]) = (environment["lemma"].clone(), (&*programs.checker_hash).into());
                environment["checker"] = programs::CHECKER.into();
                environment["cake_lpr"] = about["cake_lpr"].clone();
            }
        }
        let about = about.to_string();
        let judged = |archive: &mut Archive| archive.judged(&about, whence.conversation.as_deref());
        let before = self.with(judged).map_err(Trouble::new)?;
        let verdict = match before.into_iter().next().filter(|_| !is_again) {
            Some(verdict) => verdict,
            None => {
                let room = self.with(|archive| archive.reserve(SCRATCH, FLOOR)).map_err(Trouble::new)?;
                let limits = adapter.limits();
                let uses = [(&problem.artifact, adapter.roles[0]), (&witness.artifact, adapter.roles[1])];
                let mut parameters = json!({"checker": adapter.name, "version": adapter.version});
                parameters["limits"] = match adapter.means {
                    Means::Script(_) => numbers(&limits),
                    Means::Refutation => json!({"seconds_for_each": adapter.seconds}),
                };
                let program = adapter.script();
                let begin = Begin { kind: adapter.name, whence, program, parameters, environment, uses: &uses };
                let (job, _) = self.with(|archive| archive.begin(&begin)).map_err(Trouble::new)?;
                let place = room.directory();
                let look = match (adapter.script(), &programs) {
                    (Some(script), _) => self.ask_script(adapter, script, place, [problem, witness], limits, halt),
                    (None, Some(programs)) => self.refute(programs, adapter, place, [problem, witness], halt),
                    (None, None) => Err(std::io::ErrorKind::NotFound.into()),
                };
                let Look { ended, verdict, why, said } = look.map_err(|_| Trouble::new("storage"))?;
                let claim = (adapter.claim)(&said, [&problem.artifact.id, &witness.artifact.id]);
                let (stage, assumes) = (adapter.stage, adapter.assumes);
                let judged = Judged { stage, about: &about, claim: &claim, assumes, verdict, why: why.as_deref() };
                self.with(|archive| archive.judge(job, &ended, &judged)).map_err(Trouble::new)?
            }
        };
        let is_new = match (&whence.run, &*verdict.verdict) {
            (_, "inconclusive") => false,
            (Some(run), _) => {
                self.with(|archive| archive.apply(&verdict, run, whence.revision)).map_err(Trouble::new)?
            }
            (None, _) => true,
        };
        Ok((verdict, is_new))
    }

    /// What a checker has accepted, if this process has heard it. Otherwise the same one looks at the same files once more. Of what
    /// is on record only that counts which these are, and what their hashes were.
    fn again(&self, cited: &Cited<'_>, has_lean: bool, halt: &Halt, tell: &dyn Fn(Step)) -> Result<Verdict, Trouble> {
        let find = |archive: &mut Archive| {
            if let Some(heard) = archive.heard(cited.id) {
                return Ok((heard.clone(), None));
            }
            let before = archive.verdict(cited.id)?.ok_or("evidence_unknown")?;
            let (job, uses) = (archive.job(before.job)?, archive.uses(before.job)?);
            Ok((before, Some((job, uses))))
        };
        let (before, found) = self.with(find).map_err(Trouble::new)?;
        let Some((job, uses)) = found else { return Ok(before) };
        let files = |roles: [&str; 2]| {
            let [one, other] =
                roles.map(|role| uses.iter().find(|(_, own)| own == role).map(|(one, _)| one.id.clone()));
            one.zip(other).map(<[String; 2]>::from).ok_or(Trouble::new("evidence_unknown"))
        };
        let Cited { ref origin, question, revision, operation, .. } = *cited;
        let (conversation, run) = origin.clone().map(|origin| (origin.conversation, origin.run)).unzip();
        let whence = Whence { conversation, run, question, revision, operation };
        let now = match adapter(&job.kind) {
            Some(adapter) => {
                tell(Step::Checking);
                self.check(adapter, &files(adapter.roles)?, &whence, false, halt)?.0
            }
            // Lean carries out what a model has written while it reads that.
            None if job.kind == LEAN_CHECK && has_lean => {
                self.prove_again(&self.tools, &files(["statement", "source"])?, &whence, halt, tell)?
            }
            None if job.kind == LEAN_CHECK => return Err(Trouble::new("evidence_formal")),
            None => return Err(Trouble::new("evidence_unknown")),
        };
        if now.is_about_the_same(&before) { Ok(now) } else { Err(Trouble::new("evidence_unlike")) }
    }

    fn ask_script(
        &self,
        adapter: &Adapter,
        script: &str,
        place: &Path,
        files: [&Held; 2],
        limits: Limits,
        halt: &Halt,
    ) -> std::io::Result<Look> {
        let ran = sandbox::check(&self.install, place, script, files.map(|one| &*one.path), limits, halt)?;
        let (verdict, why, said) = adapter.read(&ran, files.map(|one| &*one.artifact.hash));
        let printed = json!({"stdout": String::from_utf8_lossy(&ran.stdout[..ran.stdout.len().min(4_000)])});
        let (ms, cpu_ms, memory) = (ran.time.as_millis() as u64, ran.cpu_ms, ran.peak_memory);
        let code = ran.code.map(|code| code.to_string());
        let outcome = format!("{:?}", ran.status).to_lowercase();
        Ok(Look { ended: Ended { outcome, code, ms, cpu_ms, memory, printed }, verdict, why, said })
    }

    fn refute(
        &self,
        programs: &Opened,
        adapter: &Adapter,
        place: &Path,
        files: [&Held; 2],
        halt: &Halt,
    ) -> std::io::Result<Look> {
        let begun = Instant::now();
        let paths = files.map(|one| (&one.file, &*one.path));
        let found = refutation::check(&self.install, programs, place, paths, adapter.seconds, halt)?;
        let refutation::Found { verdict, why, size, printed, code, cpu_ms, memory } = found;
        // One word is why it has ended early. A sentence says what the two have found.
        let outcome = match &why {
            Some(why) if verdict == "inconclusive" && !why.contains(' ') => why.clone(),
            _ => "completed".into(),
        };
        let (code, ms) = (code.map(|code| code.to_string()), begun.elapsed().as_millis() as u64);
        let ended = Ended { outcome, code, ms, cpu_ms, memory, printed };
        let (variables, clauses) = size.unzip();
        let said = Said { verdict: verdict.into(), variables, clauses, ..Said::default() };
        Ok(Look { ended, verdict, why, said })
    }
}

/// What has come of a look at two files.
struct Look {
    ended: Ended,
    verdict: &'static str,
    why: Option<String>,
    said: Said,
}

/// An ID as a model has written it, for whoever reads what is wrong with it.
fn shown(id: &str) -> String {
    match id.len() <= 40 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        true => id.to_owned(),
        false => "such file".into(),
    }
}

fn numbers(limits: &Limits) -> Value {
    let Limits { wall_ms, cpu_ms, memory, processes, output, disk, files } = limits;
    json!({"wall_ms": wall_ms, "cpu_ms": cpu_ms, "memory": memory, "processes": processes, "output": output, "disk": disk,
        "files": files})
}

/// Opens a kept file if its bytes are still the ones that were kept, unless somebody ends this. Nobody else can write to it from
/// then on, or put another one in its place.
fn hold(path: &Path, artifact: &Artifact, halt: &Halt) -> Result<Option<File>, Trouble> {
    let mut tries = 0;
    let mut file = loop {
        match File::options().read(true).share_mode(FILE_SHARE_READ).open(path) {
            Ok(file) => break file,
            // Somebody has it for himself right now. That says nothing about what is in it.
            Err(error) if matches!(error.raw_os_error(), Some(32 | 33)) => {
                if tries == 100 {
                    let text = format!("Another program keeps {} for itself right now.", artifact.id);
                    return Err(Trouble::new("artifact_in_use").with(text));
                }
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
                halt.check()?;
            }
            Err(_) => return Ok(None),
        }
    };
    if file.metadata().map_or(true, |about| about.len() != artifact.bytes) {
        return Ok(None);
    }
    let hash = sum(&mut halt.over(&file));
    match hash {
        Ok(hash) => Ok((hex(&hash) == artifact.hash && file.rewind().is_ok()).then_some(file)),
        Err(_) if halt.is_over() => Err(Trouble::new("stopped")),
        Err(_) => Ok(None),
    }
}

/// So much may a checker write that has nothing to write.
const SCRATCH: u64 = 16 << 20;

/// One of Lemma's own checkers. There is no other way to a verdict.
pub struct Adapter {
    pub name: &'static str,
    version: u32,
    means: Means,
    /// What kind of statement it is about, as the records have it.
    stage: &'static str,
    /// What the two files are.
    pub roles: [&'static str; 2],
    /// What it means if the checker accepts them.
    claim: fn(&Said, [&str; 2]) -> String,
    /// What it does not mean.
    assumes: &'static [&'static str],
    seconds: u64,
}

/// How a checker finds out.
enum Means {
    /// A script of Lemma, which runs in the sandbox and says in one line what it has found.
    Script(&'static str),
    /// Two checkers for proofs that a formula has no solution, see [`refutation`].
    Refutation,
}

const GRAPH: &str = "Nobody has checked that this graph is the one that the question is about.";
const FORMULA: &str = "Nobody has checked whether the formula says what the question is about.";
const ITSELF: &str = "The checker of Lemma, its Python and this computer work as they should.";
/// Goes with the claim to everybody who reads it. A formula that says something else than the question can have a proof that is right.
const STANDS: &str = "What the formula stands for was not checked with this.";

const ADAPTERS: &[Adapter] = &[
    Adapter {
        name: "coloring",
        version: 1,
        means: Means::Script(include_str!("evidence/coloring.py")),
        stage: "checked",
        roles: ["problem", "witness"],
        claim: |said, [problem, witness]| {
            let size =
                said.k.map(|k| format!(" with at most {k} colors ({} vertices, {} edges)", said.vertices, said.edges));
            format!("{witness} is a proper coloring of the graph {problem}{}.", size.unwrap_or_default())
        },
        assumes: &[GRAPH, ITSELF],
        seconds: 120,
    },
    Adapter {
        name: "assignment",
        version: 2,
        means: Means::Script(concat!(include_str!("evidence/dimacs.py"), include_str!("evidence/assignment.py"))),
        stage: "checked",
        roles: ["problem", "witness"],
        claim: |said, [problem, witness]| {
            let claim = format!("{witness} satisfies every clause of the formula {problem}{}.", said.size());
            if said.verdict == "accepted" { format!("{claim} {STANDS}") } else { claim }
        },
        assumes: &[FORMULA, ITSELF],
        seconds: 900,
    },
    Adapter {
        name: "refutation",
        version: 2,
        means: Means::Refutation,
        stage: "checked",
        roles: ["problem", "witness"],
        // A proof that shows nothing does not show the opposite either.
        claim: |said, [problem, witness]| match &*said.verdict {
            "accepted" => {
                format!("The formula {problem} has no solution{}. The proof is {witness}. {STANDS}", said.size())
            }
            _ => format!("{witness} is an LRAT proof that the formula {problem} has no solution{}.", said.size()),
        },
        assumes: &[
            FORMULA,
            "The two checkers for proofs, one of Lemma and cake_lpr, do not both take a wrong one for right, and this computer works \
                as it should.",
        ],
        seconds: 1_800,
    },
    Adapter {
        name: "coloring_encoding",
        version: 1,
        means: Means::Script(concat!(
            include_str!("evidence/dimacs.py"),
            include_str!("evidence/coloring_encoding.py")
        )),
        stage: "encoding",
        roles: ["problem", "witness"],
        claim: |said, [problem, witness]| {
            let k = said.k.map_or_else(|| "k".into(), |k| k.to_string());
            let variables = format!("variable (v-1)*{k}+c says that vertex number v has the color c");
            // Another formula can have a solution in the same case, by accident or because it says the same in another way.
            match &*said.verdict {
                "accepted" => format!(
                    "The formula {witness} has a solution exactly if the graph {problem} has a proper coloring with at most {k} \
                        colors: {variables}."
                ),
                _ => format!(
                    "The formula {witness} is the one for proper colorings of the graph {problem} with at most {k} colors, where \
                        {variables}."
                ),
            }
        },
        assumes: &[GRAPH, "Whether there is a solution is another question, and this does not answer it.", ITSELF],
        seconds: 900,
    },
];

pub fn checkers() -> impl Iterator<Item = &'static str> {
    ADAPTERS.iter().map(|adapter| adapter.name)
}

pub fn adapter(name: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().find(|adapter| adapter.name == name)
}

/// What a checker says at its end. It is ours, and yet it has read what nobody knows.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    problem: String,
    witness: String,
    verdict: String,
    why: String,
    #[serde(default)]
    vertices: u64,
    #[serde(default)]
    edges: u64,
    /// Missing if the graph is none.
    k: Option<u64>,
    /// Those of a formula, if there is one.
    variables: Option<u64>,
    clauses: Option<u64>,
}

impl Said {
    /// How large the formula is.
    fn size(&self) -> String {
        let size = self.variables.zip(self.clauses);
        size.map(|(variables, clauses)| format!(" ({variables} variables, {clauses} clauses)")).unwrap_or_default()
    }
}

/// Why a program has not ended as one that has done its work. That says nothing about what it was asked.
pub fn halted(ran: &Ran) -> Option<&'static str> {
    let ended = match ran.status {
        Status::Exited => None,
        Status::Cancelled => Some("cancelled"),
        Status::WallLimit => Some("time_limit"),
        Status::CpuLimit => Some("cpu_limit"),
        Status::OutputLimit => Some("output_limit"),
        Status::DiskLimit => Some("disk_limit"),
        Status::Refused => Some(ran.why.unwrap_or("sandbox_failed")),
        Status::Lost => Some("lost"),
    };
    ended.or(ran.why).or((!ran.is_clean).then_some("cleanup"))
}

impl Adapter {
    /// What runs, if it is a script.
    pub fn script(&self) -> Option<&'static str> {
        if let Means::Script(text) = self.means { Some(text) } else { None }
    }

    fn limits(&self) -> Limits {
        let (wall_ms, cpu_ms) = (self.seconds * 1_000, self.seconds * 1_000);
        Limits { wall_ms, cpu_ms, memory: MEMORY, processes: 1, output: 64 << 10, disk: SCRATCH, files: 10 }
    }

    /// What it has found. Anything that is not exactly as it should be is no result.
    fn read(&self, ran: &Ran, hashes: [&str; 2]) -> (&'static str, Option<String>, Said) {
        let nothing = |why: &str| ("inconclusive", Some(why.to_owned()), Said::default());
        if let Some(why) = halted(ran) {
            return nothing(why);
        }
        let is_expected = matches!(ran.code, Some(40..=42)) && ran.stderr.is_empty();
        let line = std::str::from_utf8(&ran.stdout).ok().and_then(|text| {
            let line = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n'))?;
            (!line.contains('\n')).then_some(line)
        });
        let Some(said) = line.filter(|_| is_expected).and_then(|line| serde_json::from_str::<Said>(line).ok()) else {
            return nothing("checker_failed");
        };
        // It has read other bytes than the ones that were kept.
        if [&*said.problem, &*said.witness] != hashes {
            return nothing("artifact_damaged");
        }
        match (&*said.verdict, ran.code) {
            ("accepted", Some(40)) if said.why.is_empty() => ("accepted", None, said),
            ("rejected", Some(41)) => ("rejected", Some(said.why.clone()), said),
            // Whatever these files are, it has not looked at the claim.
            ("malformed", Some(42)) => ("inconclusive", Some(format!("{UNCLEAR}{}", said.why)), said),
            _ => nothing("checker_failed"),
        }
    }
}

impl Compute {
    /// See [`Tools::stands`](crate::engine::Tools::stands).
    pub(super) fn stands(&self, cited: &Cited<'_>, control: &Control) -> Result<String, String> {
        let nothing = |outcome: &str, why: &str| Err(unconfirmed(cited.id, outcome, why));
        let kind = self.lab.with(|archive| match (archive.heard(cited.id), archive.verdict(cited.id)?) {
            (None, Some(before)) => Ok(Some(archive.job(before.job)?.kind)),
            _ => Ok(None),
        });
        let (halt, is_program) = (Halt::default(), matches!(&kind, Ok(Some(kind)) if kind == LEAN_CHECK));
        let own = halt.clone();
        let _wake = control.cancel().on_trip(move || own.cancel.trip());
        let left = control.grant().deadline.map(|deadline| deadline.saturating_duration_since(control.now()));
        if let Some(end) = left.and_then(|left| Instant::now().checked_add(left)) {
            halt.stop_at(end);
        }
        let is_new = matches!(kind, Ok(Some(_)));
        // Without a turn the time is over, and then nothing begins below.
        let _turn = is_new.then(|| self.after_others(&halt)).flatten();
        if is_new && !(is_program && self.permission() == Permission::Ask) && !self.begins_alone(&halt, is_program) {
            return nothing("unavailable", "evidence_read_only");
        }
        let has_lean = self.wants_lean() && self.permission() == Permission::Auto;
        let now = self.lab.again(cited, has_lean, &halt, &|step| self.tell(step));
        self.ends_alone();
        let is_withdrawn = halt.cancel.tripped() && !control.cancel().tripped();
        // As with any other check: nothing else begins if something of this one could still be there.
        match &now {
            Ok(now) => self.heed_checker(now.why.as_deref().unwrap_or_default()),
            Err(trouble) => self.heed(trouble.code),
        }
        match now {
            Ok(now) => match &*now.verdict {
                "inconclusive" if is_withdrawn => nothing("unavailable", "evidence_read_only"),
                "accepted" if cited.is_said_with(&now.claim) => Ok(now.claim),
                "inconclusive" => nothing("inconclusive", &now.why.unwrap_or_default()),
                _ => nothing("unavailable", "evidence_unlike"),
            },
            Err(trouble) if trouble.code == "stopped" && is_withdrawn => nothing("unavailable", "evidence_read_only"),
            Err(trouble) if trouble.code == "stopped" => {
                nothing("inconclusive", if control.cancel().tripped() { "cancelled" } else { "time_limit" })
            }
            Err(trouble) => nothing("unavailable", trouble.code),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn ran(code: i32, stdout: &str) -> Ran {
        Ran {
            status: Status::Exited,
            code: Some(code),
            why: None,
            exception: None,
            stdout: stdout.into(),
            stderr: Vec::new(),
            peak_memory: 0,
            cpu_ms: 0,
            time: Duration::ZERO,
            is_full: false,
            is_clean: true,
            has_left_others: false,
        }
    }

    #[test]
    fn a_checker_counts_only_if_everything_is_as_it_should_be() {
        let adapter = adapter("coloring").unwrap();
        let line = |verdict: &str, why: &str, problem: &str| {
            json!({"problem": problem, "witness": "b", "verdict": verdict, "why": why, "vertices": 3, "edges": 2, "k": 3})
                .to_string()
                + "\r\n"
        };
        let read = |ran: &Ran| {
            let (verdict, why, _) = adapter.read(ran, ["a", "b"]);
            (verdict, why.unwrap_or_default())
        };
        let good = line("accepted", "", "a");
        assert_eq!(read(&ran(40, &good)), ("accepted", String::new()));
        assert_eq!(read(&ran(41, &line("rejected", "no", "a"))), ("rejected", "no".into()));
        assert_eq!(read(&ran(42, &line("malformed", "no", "a"))), ("inconclusive", "unreadable: no".into()));
        let failed = ("inconclusive", "checker_failed".to_owned());
        for (code, text) in [
            (0, &*good),
            (41, &good),
            (40, &line("accepted", "but", "a")),
            (40, &line("rejected", "no", "a")),
            (40, ""),
            (40, good.trim_end()),
            (40, &format!("{good}{good}")),
            (40, &format!("x\n{good}")),
            (40, &good.replace("\"k\"", "\"q\"")),
        ] {
            assert_eq!(read(&ran(code, text)), failed, "{code} {text}");
        }
        assert_eq!(read(&ran(40, &line("accepted", "", "c"))), ("inconclusive", "artifact_damaged".into()));
        assert_eq!(read(&Ran { stderr: b"x".to_vec(), ..ran(40, &good) }), failed);
        for (status, why) in [
            (Status::Cancelled, "cancelled"),
            (Status::WallLimit, "time_limit"),
            (Status::CpuLimit, "cpu_limit"),
            (Status::OutputLimit, "output_limit"),
            (Status::DiskLimit, "disk_limit"),
            (Status::Refused, "sandbox_failed"),
            (Status::Lost, "lost"),
        ] {
            assert_eq!(read(&Ran { status, ..ran(40, &good) }), ("inconclusive", why.to_owned()));
        }
        assert_eq!(read(&Ran { is_clean: false, ..ran(40, &good) }).0, "inconclusive");
        assert_eq!(read(&Ran { why: Some("cleanup_forced"), ..ran(40, &good) }).0, "inconclusive");
    }
}
