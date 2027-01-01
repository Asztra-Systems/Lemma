//! Where programs work, and the Python and the helper that belong to this Lemma.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use lemma_exec::place::{Checked, Lock, read, real, remove, sum, sweep};
use lemma_exec::supervise::{self, Exits, Helper};
pub use lemma_exec::supervise::{Desk, Stop};
pub use lemma_exec::{Limits, Status};
use lemma_exec::{Outcome, Plan};
use serde::Deserialize;
use serde_json::Value;

use super::packages::Index;
use super::sat::programs::{Opened, Programs};
use super::{Halt, local};

/// Starts every program, see there.
const RUN: &str = include_str!("run.py");
/// The names, sizes and hashes of all files of the runtime.
const LISTING: &str = "runtime.txt";
/// The names that Lemma looks up at the index without a question.
const KNOWN: &str = "known-packages.txt";
/// What Mathlib consists of.
const MODULES: &str = "known-mathlib.txt";
/// A program can import what lies beside it, so these have names that nobody else uses. `run.py` knows the second one.
const RUNNER: &str = "lemma_run.py";
const PROGRAM: &str = "lemma_program.py";

/// What is in a folder: each file with its SHA-256 and its size.
pub type Files = BTreeMap<String, ([u8; 32], u64)>;

/// So many files are read at the same time. After a while a scanner for viruses looks at each of them again before anybody can
/// read it, which takes much longer than reading it.
const READERS: usize = 4;

/// Everything below a folder but `besides`. A link belongs to no folder that Lemma has made. With many files this takes a
/// while, so somebody can end it.
pub fn list(root: &Path, besides: &str, is_over: &(dyn Fn() -> bool + Sync)) -> io::Result<Files> {
    listed(root, besides, &|_, _| true, is_over)
}

/// The same for a folder with so many files that reading them all would take too long, such as the headers of Boost. Only what
/// a program consists of or what says how to use it has its SHA-256 then, and everything else has zeros.
pub fn measured(root: &Path, is_over: &(dyn Fn() -> bool + Sync)) -> io::Result<Files> {
    const MANY: usize = 5_000;
    const READ: [&str; 5] = [".exe", ".dll", ".a", ".pc", ".json"];
    let is_read = |name: &str| READ.iter().any(|end| name.to_ascii_lowercase().ends_with(end));
    listed(root, "", &|name, count| count <= MANY || is_read(name), is_over)
}

fn listed(
    root: &Path,
    besides: &str,
    has_sum: &(dyn Fn(&str, usize) -> bool + Sync),
    is_over: &(dyn Fn() -> bool + Sync),
) -> io::Result<Files> {
    let odd = || io::Error::from(io::ErrorKind::InvalidData);
    let (mut found, mut left) = (Vec::new(), vec![root.to_owned()]);
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            let about = fs::symlink_metadata(&path)?;
            if about.is_dir() {
                left.push(path);
                continue;
            }
            let name = path.strip_prefix(root).ok().and_then(Path::to_str).ok_or_else(odd)?.replace('\\', "/");
            if !about.is_file() || name.contains('\n') {
                return Err(odd());
            }
            if name != besides {
                found.push((name, path, about.len()));
            }
        }
    }
    let count = found.len();
    let read = |(name, path, size): &(String, PathBuf, u64)| match is_over() {
        true => Err(io::ErrorKind::Interrupted.into()),
        false if !has_sum(name, count) => Ok((name.clone(), ([0; 32], *size))),
        false => Ok((name.clone(), (sum(&mut fs::File::open(path)?)?, *size))),
    };
    std::thread::scope(|scope| {
        let part = |first| found.iter().skip(first).step_by(READERS).map(read).collect::<io::Result<Vec<_>>>();
        let readers: Vec<_> = (0..READERS.min(found.len())).map(|first| scope.spawn(move || part(first))).collect();
        let parts = readers.into_iter().map(|reader| reader.join().unwrap_or_else(|_| Err(odd())));
        Ok(parts.collect::<io::Result<Vec<_>>>()?.into_iter().flatten().collect())
    })
}

pub fn read_list(text: &str) -> Option<Files> {
    let line = |line: &str| {
        let mut parts = line.splitn(3, ' ');
        let (hash, size) = (digest(parts.next()?)?, parts.next()?.parse::<u64>().ok()?);
        Some((parts.next()?.to_owned(), (hash, size)))
    };
    text.lines().map(line).collect()
}

pub fn write_list(files: &Files) -> String {
    files.iter().map(|(name, (hash, size))| format!("{} {size} {name}\n", hex(hash))).collect()
}

/// The helper and the Python that were built and tested together with this Lemma.
#[derive(Debug)]
pub struct Install {
    pub helper: Helper,
    pub runtime: PathBuf,
    /// SHA-256 of the [`LISTING`] in there.
    pub listing: [u8; 32],
    /// Where packages come from.
    pub index: Index,
    /// Where all tools come from instead of their own places. Only a test has one.
    pub mirror: Option<String>,
    /// Which of them are so widely used that their names tell nobody anything, one in each line.
    pub known: PathBuf,
    /// The solver for formulas and the checker for its proofs. Missing if this Lemma came without them.
    pub sat: Option<Programs>,
    /// The modules of Mathlib, see `compute/lean/library.rs`.
    pub modules: PathBuf,
    /// Whether all of the runtime is what it should be. That takes a moment, so it happens before the first program.
    is_whole: OnceLock<Result<(), &'static str>>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn digest(text: &str) -> Option<[u8; 32]> {
    let mut hash = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (byte, at) in hash.iter_mut().zip((0..).step_by(2)) {
        *byte = u8::from_str_radix(&text[at..at + 2], 16).ok()?;
    }
    Some(hash)
}

impl Install {
    pub fn new(helper: Helper, runtime: PathBuf, listing: [u8; 32]) -> Self {
        let (known, modules) = (runtime.join(KNOWN), runtime.join(MODULES));
        let (index, is_whole) = (Index::public(), OnceLock::new());
        Self { helper, runtime, listing, index, mirror: None, known, sat: None, modules, is_whole }
    }

    /// What `exec/package.ps1` has put beside this executable. The hashes are a part of the executable, so nobody can replace
    /// a file together with its hash. A build without them has no computation.
    pub fn own() -> Option<Self> {
        let helper = digest(option_env!("LEMMA_EXEC_SHA256")?)?;
        let listing = digest(option_env!("LEMMA_RUNTIME_SHA256")?)?;
        // Not the search path, not the working directory and nothing that anybody can set.
        let own = std::env::current_exe().and_then(fs::canonicalize).ok()?;
        let beside = own.parent()?;
        let helper = Helper { path: beside.join("exec").join("lemma-exec.exe"), hash: helper };
        let sat = option_env!("LEMMA_SAT_SHA256").and_then(digest);
        let sat = sat.map(|listing| Programs { folder: beside.join("sat"), listing });
        Some(Self { sat, ..Self::new(helper, beside.join("python"), listing) })
    }

    /// The solver for formulas and the checker for its proofs, if they are what this Lemma was built with.
    pub fn solver(&self) -> Result<Opened, &'static str> {
        self.sat.as_ref().ok_or("solver_absent")?.open()
    }

    /// What anybody can see at once. What is there gets checked before it is used.
    pub fn missing(&self) -> Option<&'static str> {
        if lemma_exec::is_elevated() {
            return Some("elevated");
        }
        if !self.helper.path.is_file() {
            return Some("helper_missing");
        }
        // Python would look there for where its modules are, whatever it is started with.
        if self.runtime.parent().is_some_and(|above| above.join("pyvenv.cfg").exists()) {
            return Some("runtime_misled");
        }
        (!self.runtime.join(LISTING).is_file()).then_some("runtime_missing")
    }

    /// Whether it is all what it should be.
    pub fn whole(&self) -> Result<(), &'static str> {
        if let Some(why) = self.missing() {
            return Err(why);
        }
        if let Some(known) = self.is_whole.get() {
            return *known;
        }
        match self.compare() {
            // Somebody has one of the files to themselves, such as a program that runs just now. That says nothing about it.
            Err("runtime_busy") => Err("runtime_busy"),
            found => *self.is_whole.get_or_init(|| found),
        }
    }

    /// The same with the helper, for somebody who wants to know before anything runs.
    pub fn verified(&self) -> Result<(), &'static str> {
        self.whole()?;
        let found = fs::File::open(&self.helper.path).and_then(|mut file| lemma_exec::place::sum(&mut file));
        if found.is_ok_and(|found| found == self.helper.hash) { Ok(()) } else { Err("helper_modified") }
    }

    /// Whether the runtime has exactly the files that it was delivered with. Python imports whatever is there.
    fn compare(&self) -> Result<(), &'static str> {
        let modified = |error: io::Error| match error.raw_os_error() {
            Some(32 | 33) => "runtime_busy",
            _ => "runtime_modified",
        };
        let mut listing = Checked::open(&self.runtime.join(LISTING), &self.listing).map_err(modified)?;
        let listed = read_list(&listing.text().map_err(modified)?).ok_or("runtime_modified")?;
        let found = list(&self.runtime, LISTING, &|| false).map_err(modified)?;
        match found == listed {
            true => Ok(()),
            false if found.iter().all(|(name, file)| listed.get(name) == Some(file)) => Err("runtime_missing"),
            false => Err("runtime_modified"),
        }
    }
}

/// Where the programs of one question work, for as long as it goes on. What they may write is in `work`. Everything else is
/// for one program only.
pub struct Place {
    run: String,
    directory: PathBuf,
    /// Nothing has worked here before.
    is_new: bool,
    /// It holds more than it may, and somebody has kept Lemma from removing that.
    is_full: bool,
    /// The records of the programs that have worked here. A later one can read whatever they have left. Nothing if an earlier
    /// Lemma knew.
    past: Option<Vec<String>>,
    /// The programs that were compiled for this question, the oldest first. Whoever comes later compiles them again.
    pub built: Vec<Built>,
    /// What Lean has read for this question, as words. Whoever comes with the same again has done nothing.
    pub tried: HashSet<String>,
    /// Another Lemma leaves this alone for as long as it is there.
    lock: Option<Lock>,
}

/// A program that was compiled.
#[derive(Clone)]
pub struct Built {
    /// Everything that has gone into it.
    pub key: String,
    /// Its own file and then those beside it, each with its SHA-256.
    pub files: Vec<(String, String)>,
    /// What the compiler has said about it.
    pub warnings: String,
    /// What the compiler and the linker were told, for the record.
    pub told: Value,
    pub bytes: u64,
}

impl Place {
    /// Also takes away what is left of questions that nobody works on any more.
    pub fn new(root: &Path, run: &str) -> io::Result<Self> {
        if run.is_empty() || run.len() > 40 || !run.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Without a saved question there is nothing that this could belong to later.
        let name = if run == "once" { format!("once{}", std::process::id()) } else { run.to_owned() };
        let (runs, locks) = (root.join("runs"), root.join("locks"));
        let lock = Lock::new(&locks, &name)?;
        fs::create_dir_all(&runs)?;
        sweep(&runs, &locks);
        // Windows has to know the same names as the sandbox, not a short or linked one.
        let directory = real(&runs)?.join(&name);
        if run == "once" {
            // Somebody else had this number before.
            remove(&directory);
        }
        let is_new = !directory.join("work").is_dir();
        fs::create_dir_all(directory.join("work"))?;
        let past = is_new.then(Vec::new);
        let (run, built, tried) = (run.to_owned(), Vec::new(), HashSet::new());
        Ok(Self { run, directory, is_new, is_full: false, past, built, tried, lock: Some(lock) })
    }

    /// The records of all that can have left something for the next program. `earlier` finds those that nobody here has seen.
    pub fn past(&mut self, earlier: impl FnOnce() -> Vec<String>) -> Vec<String> {
        let is_empty = fs::read_dir(self.directory.join("work")).is_ok_and(|mut all| all.next().is_none());
        if is_empty {
            self.past = Some(Vec::new());
        }
        self.past.get_or_insert_with(earlier).clone()
    }

    pub fn remember(&mut self, record: &str) {
        self.past.iter_mut().for_each(|past| past.push(record.to_owned()));
    }

    pub fn is_for(&self, run: &str) -> bool {
        self.run == run
    }

    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// What a program is called for whoever looks at what runs.
    pub fn id(&self, operation: u32) -> String {
        format!("{}-{operation}", self.run)
    }

    pub fn within(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    /// An empty folder with this name. What a crash has left there is no part of it.
    pub fn fresh(&self, name: &str) -> io::Result<PathBuf> {
        let folder = self.within(name);
        remove(&folder);
        fs::create_dir(&folder)?;
        Ok(folder)
    }

    /// Takes away what programs have written.
    fn empty(&mut self) -> io::Result<()> {
        let work = self.directory.join("work");
        remove(&work);
        let made = fs::create_dir(&work);
        self.is_full = made.is_err();
        made
    }
}

/// Removes what belongs to questions that nobody works on any more.
pub fn sweep_all(root: &Path) {
    let runs = root.join("runs");
    if runs.is_dir() {
        sweep(&runs, &root.join("locks"));
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        remove(&self.directory);
        self.lock = None;
    }
}

/// What has become of a program.
pub struct Ran {
    pub status: Status,
    pub code: Option<i32>,
    pub why: Option<&'static str>,
    /// The kind of exception that has ended it, as [`RUN`] says. The program could say so itself, and nothing depends on it.
    pub exception: Option<Raised>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub peak_memory: u64,
    pub cpu_ms: u64,
    pub time: Duration,
    /// What it has written could not be removed, and until it is, nothing else can work there.
    pub is_full: bool,
    pub(super) is_clean: bool,
    /// Something that it has started was still running when it ended. It was ended as well, whatever it was doing.
    pub has_left_others: bool,
}

/// What has ended a program.
#[derive(Deserialize)]
pub struct Raised {
    #[serde(rename = "exception")]
    pub name: String,
    /// Python asked for memory and got none. It has other errors with the same name.
    pub is_memory: bool,
    /// What it wanted to import belongs to Python and is not in this one.
    pub is_own: bool,
}

impl Ran {
    /// It has not begun.
    fn refused(why: &'static str) -> Self {
        Self {
            status: Status::Refused,
            code: None,
            why: Some(why),
            exception: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            peak_memory: 0,
            cpu_ms: 0,
            time: Duration::ZERO,
            is_full: false,
            is_clean: true,
            has_left_others: false,
        }
    }

    /// The program has ended by itself, but what carried its output had to be ended before it was done.
    pub fn is_short(&self) -> bool {
        self.status == Status::Exited && self.why == Some("cleanup_forced")
    }

    /// Why nothing else can run either.
    pub fn trouble(&self) -> Option<&'static str> {
        if self.is_clean { self.why.filter(|why| local::lasts(why)) } else { Some("cleanup") }
    }
}

/// Something that runs in a sandbox: a program that Lemma has checked or that nobody trusts, and all that it gets.
pub struct Errand<'a> {
    pub id: &'a str,
    pub program: &'a Path,
    pub words: Vec<String>,
    pub readable: Vec<&'a Path>,
    /// It works in the first one.
    pub writable: Vec<&'a Path>,
    pub limits: Limits,
}

/// Runs this and nothing else. Whoever needs the Python of this Lemma for it has to look at that first.
pub fn carry(install: &Install, errand: Errand<'_>, halt: &Halt, exits: Exits<'_>) -> io::Result<Ran> {
    let text = |path: &&Path| path.to_str().map(str::to_owned).ok_or(io::ErrorKind::InvalidInput);
    let writable = errand.writable.iter().map(text).collect::<Result<Vec<_>, _>>()?;
    let plan = Plan {
        id: errand.id.to_owned(),
        program: text(&errand.program)?,
        arguments: errand.words,
        readable: errand.readable.iter().map(text).collect::<Result<_, _>>()?,
        directory: writable.first().cloned().ok_or(io::ErrorKind::InvalidInput)?,
        writable,
        limits: errand.limits,
    };
    let (desk, _wake) = halt.desk();
    let Outcome { status, code, why, is_clean, stdout, stderr, peak_memory, cpu_ms, time, has_left_others, .. } =
        supervise::run_with(&plan, &install.helper, desk, exits);
    let (exception, is_full) = (None, false);
    Ok(Ran {
        status,
        code,
        why,
        exception,
        stdout,
        stderr,
        peak_memory,
        cpu_ms,
        time,
        is_full,
        is_clean,
        has_left_others,
    })
}

/// One program of a model, in Python.
pub struct Task<'a> {
    pub operation: u32,
    pub code: &'a str,
    pub packages: &'a [PathBuf],
    /// Kept files that it reads, and how the model calls them.
    pub inputs: &'a [(PathBuf, String)],
    /// Where it leaves what shall be kept, and how much of it, and the names.
    pub exit: Option<(&'a Path, u64)>,
    pub outputs: Vec<&'a str>,
    /// For a program that is a file of somebody's folder: where the copies lie, which of them it is, and what it gets to read as its
    /// command line.
    pub room: Option<(&'a Path, &'a str, &'a [String])>,
    pub limits: Limits,
}

/// So many files may be there at once where a program leaves something. It can need others until it is done.
const LEFT: u64 = 100;

pub fn run(install: &Install, place: &mut Place, task: Task<'_>, halt: &Halt) -> io::Result<Ran> {
    let Task { operation, code, packages, inputs, exit, outputs, room, limits } = task;
    if let Err(why) = install.whole() {
        return Ok(Ran::refused(why));
    }
    if place.is_full {
        place.empty()?;
    }
    // Both belong to this program alone.
    let (input, end) = (place.fresh(&format!("in{operation}"))?, place.fresh(&format!("end{operation}"))?);
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(io::ErrorKind::InvalidInput);
    let packages = packages.iter().map(|path| text(path)).collect::<Result<Vec<_>, _>>()?;
    for (name, text) in [(RUNNER, RUN), (PROGRAM, code), ("packages.txt", &packages.join("\n"))] {
        fs::File::create_new(input.join(name))?.write_all(text.as_bytes())?;
    }
    let runtime = real(&install.runtime)?;
    let home = text(&place.directory.join("work"))?;
    let name = room.map_or("program.py", |(_, name, _)| name);
    // What leaves something for a folder writes it where that belongs, and Lemma takes it from there.
    let (work, exit) = match room {
        Some((folder, ..)) => (text(folder)?, None),
        None => (home.clone(), exit),
    };
    let library = text(&runtime.join("Lib"))?;
    let record = end.join("end.json");
    // Nothing of the user's: no variables, no packages, no startup files, nothing written beside the program.
    // It may use twice its time on processors, so more of them than two would only end it earlier.
    let words = ["-I", "-B", "-u", "-X", "utf8", "-X", "int_max_str_digits=0", "-X", "cpu_count=2"].map(str::to_owned);
    let files = [&input.join(RUNNER), &input.join(PROGRAM)];
    let mut files = files.into_iter().map(|path| text(path)).collect::<Result<Vec<_>, _>>()?;
    files.extend([name.to_owned(), home.clone(), text(&record)?, text(&input.join("packages.txt"))?]);
    let brought = inputs.iter().map(|(path, id)| Ok((text(path)?, &**id))).collect::<io::Result<Vec<_>>>()?;
    files.extend(brought.iter().map(|(path, _)| path.clone()));
    let left = exit.map(|(folder, _)| text(folder)).transpose()?;
    files.extend(left.iter().flat_map(|folder| outputs.iter().map(move |name| format!("{folder}\\{name}"))));
    files.extend(room.iter().flat_map(|(_, _, arguments)| arguments.iter().cloned()));
    // The model is told which file it was, and not where that is on this computer.
    let folders = [text(&input)?, library, text(&runtime)?, work.clone(), home.clone()]
        .into_iter()
        .chain(packages.iter().cloned());
    let above = |(path, _): &(String, &str)| Some(Path::new(path).parent()?.to_str()?.to_owned());
    let folders: Vec<_> = folders.chain(left.clone()).chain(brought.iter().filter_map(above)).collect();
    let names: Vec<_> = [(files[1].clone(), name)].into_iter().chain(brought.iter().cloned()).collect();
    let mut readable = vec![&*runtime, &*input];
    readable.extend(packages.iter().map(Path::new));
    readable.extend(folders_of(inputs.iter().map(|(path, _)| &**path)));
    let errand = Errand {
        id: &place.id(operation),
        program: &runtime.join("python.exe"),
        words: words.into_iter().chain(files).collect(),
        readable,
        writable: [Path::new(&work), &end]
            .into_iter()
            .chain(room.map(|_| Path::new(&home)))
            .chain(exit.map(|(folder, _)| folder))
            .collect(),
        limits,
    };
    let exits = Exits { place: exit.map(|(folder, bytes)| (folder, bytes, LEFT)), stream: None };
    let mut ran = carry(install, errand, halt, exits)?;
    place.is_new = false;
    let exception = read(&record, 1_000).ok().and_then(|text| serde_json::from_slice::<Raised>(&text).ok());
    let is_name = |name: &String| {
        (1..=80).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    };
    let exception = exception
        .map(|raised| if is_name(&raised.name) { raised } else { Raised { name: "Exception".into(), ..raised } });
    remove(&input);
    remove(&end);
    // Otherwise the next program would be ended for this as well, before it could tidy up.
    ran.is_full = ran.status == Status::DiskLimit && place.empty().is_err();
    [ran.stdout, ran.stderr] = [ran.stdout, ran.stderr].map(|said| without(said, &names, &folders));
    Ok(Ran { exception, ..ran })
}

/// The folders of these files, each once.
pub fn folders_of<'a>(files: impl Iterator<Item = &'a Path>) -> Vec<&'a Path> {
    let mut folders = Vec::new();
    for folder in files.filter_map(Path::parent) {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// Lets a script of Lemma look at two files, in a sandbox that has nothing else: no packages, nothing of the question, and none of
/// what a program has written besides these files, which it cannot change. `place` is an empty folder for this alone.
pub fn check(
    install: &Install,
    place: &Path,
    script: &str,
    files: [&Path; 2],
    limits: Limits,
    halt: &Halt,
) -> io::Result<Ran> {
    if let Err(why) = install.whole() {
        return Ok(Ran::refused(why));
    }
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(io::ErrorKind::InvalidInput);
    let (input, work) = (place.join("in"), place.join("work"));
    fs::create_dir(&input)?;
    fs::create_dir(&work)?;
    let script_at = input.join("lemma_check.py");
    fs::File::create_new(&script_at)?.write_all(script.as_bytes())?;
    let runtime = real(&install.runtime)?;
    let words = ["-I", "-S", "-B", "-X", "utf8"].map(str::to_owned);
    let [first, second] = files;
    let mut readable = vec![&*runtime, &*input];
    readable.extend(folders_of(files.into_iter()));
    let errand = Errand {
        id: place.file_name().and_then(|name| name.to_str()).unwrap_or_default(),
        program: &runtime.join("python.exe"),
        words: words.into_iter().chain([text(&script_at)?, text(first)?, text(second)?]).collect(),
        readable,
        writable: vec![&work],
        limits,
    };
    carry(install, errand, halt, Exits::default())
}

/// What was said, without where anything is on this computer: these files have other names, and what is in one of these folders is
/// called as it is from there. Whatever else is in the folder of the user begins with `~`, because its name often is that of
/// a person. Paths can stand there in several ways. Whoever wants to can still hide one from this.
pub fn without(said: Vec<u8>, names: &[(String, &str)], folders: &[String]) -> Vec<u8> {
    if !said.windows(2).any(|two| matches!(two, b":\\" | b":/")) {
        return said;
    }
    let mut text = Text::new(String::from_utf8_lossy(&said).into_owned());
    for (path, name) in names {
        ways(path).iter().for_each(|(way, _)| text.replace(way, name, false));
    }
    for folder in folders {
        for (way, slash) in ways(folder) {
            text.replace(&(way.clone() + slash), "", false);
            text.replace(&way, ".", true);
        }
    }
    if let Some(home) = std::env::home_dir().as_deref().and_then(Path::to_str).filter(|home| home.len() > 3) {
        ways(home).iter().for_each(|(way, _)| text.replace(way, "~", true));
    }
    text.shown.into_bytes()
}

/// How a path can be written, and what then stands between its parts: for Windows, in quotes, for everybody else and as an
/// address.
fn ways(path: &str) -> [(String, &'static str); 4] {
    let slashes = path.replace('\\', "/");
    let mut address = String::new();
    for byte in slashes.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'_' | b'-' | b'~' => {
                address.push(char::from(byte));
            }
            _ => address += &format!("%{byte:02X}"),
        }
    }
    [(path.replace('\\', "\\\\"), "\\\\"), (path.to_owned(), "\\"), (slashes, "/"), (address, "/")]
}

/// A text, and the same in small letters. For Windows both name the same path.
struct Text {
    shown: String,
    small: String,
}

impl Text {
    fn new(shown: String) -> Self {
        Self { small: shown.to_ascii_lowercase(), shown }
    }

    /// `is_whole`: nothing that goes on with a letter or a digit, because that is another name.
    fn replace(&mut self, what: &str, with: &str, is_whole: bool) {
        let what = what.to_ascii_lowercase();
        let (mut shown, mut at) = (String::new(), 0);
        for (start, _) in self.small.match_indices(&what) {
            let end = start + what.len();
            let goes_on = |next: char| next.is_alphanumeric() || matches!(next, '_' | '-');
            if !(is_whole && self.small[end..].starts_with(goes_on)) {
                shown.push_str(&self.shown[at..start]);
                shown.push_str(with);
                at = end;
            }
        }
        if at > 0 {
            shown.push_str(&self.shown[at..]);
            *self = Self::new(shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn nobody_learns_from_the_output_where_anything_is() {
        let folders = [r"C:\Data\Müller x\runs\q1\work".to_owned(), r"C:\Data\Müller x\py".to_owned()];
        let names = [(r"C:\Data\Müller x\objects\ab\content".to_owned(), "art-1")];
        let home = std::env::home_dir().unwrap().to_str().unwrap().to_owned();
        for (said, shown) in [
            (
                r"C:\Data\Müller x\runs\q1\work\a.txt and c:\data\Müller x\PY\Lib\re.py",
                r"a.txt and Lib\re.py".to_owned(),
            ),
            (r"C:\Data\Müller x\runs\q1\work", ".".into()),
            (r"'C:\\Data\\Müller x\\runs\\q1\\work\\b'", "'b'".into()),
            ("C:/Data/Müller x/runs/q1/work/c", "c".into()),
            ("file:///C:/Data/M%C3%BCller%20x/objects/ab/content", "file:///art-1".into()),
            (r"C:\Data\Müller x\objects\ab\content", "art-1".into()),
            // Another folder that only begins like that.
            (r"C:\Data\Müller x\runs\q1\work2\a", r"C:\Data\Müller x\runs\q1\work2\a".into()),
            (&format!(r"{home}\x"), r"~\x".into()),
            (&format!("{}/x", home.replace('\\', "/")), "~/x".into()),
            (&format!("{home}2"), format!("{home}2")),
            ("no path: 1/2", "no path: 1/2".into()),
        ] {
            let found = without(said.as_bytes().to_vec(), &names, &folders);
            assert_eq!(String::from_utf8(found).unwrap(), shown);
        }
    }

    /// The files of some packages take many seconds.
    #[test]
    fn whoever_stops_does_not_wait_until_every_file_was_read() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let root = std::env::temp_dir().join(format!("lemma-list-{}", std::process::id()));
        fs::create_dir_all(root.join("more")).unwrap();
        let names: Vec<_> = (0..40).map(|at| format!("{}{at}", if at % 3 == 0 { "more/" } else { "" })).collect();
        names.iter().for_each(|name| fs::write(root.join(name), name).unwrap());
        for most in [0, 7, 40] {
            let asked = AtomicUsize::new(0);
            match list(&root, "1", &|| asked.fetch_add(1, SeqCst) >= most) {
                Ok(files) => {
                    let right = names.iter().filter(|name| *name != "1").map(|name| {
                        let hash = sum(&mut name.as_bytes()).unwrap();
                        (name.clone(), (hash, name.len() as u64))
                    });
                    assert!(most == 40 && files == right.collect());
                }
                Err(error) => {
                    assert!(most < 40 && error.kind() == io::ErrorKind::Interrupted);
                    assert!(asked.load(SeqCst) <= most + READERS, "{asked:?}");
                }
            }
        }
        remove(&root);
    }

    #[test]
    fn a_file_that_somebody_has_to_themselves_is_not_a_changed_one() {
        let root = std::env::temp_dir().join(format!("lemma-busy-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        for (name, text) in [("python.exe", "1"), ("helper.exe", "2")] {
            fs::write(root.join(name), text).unwrap();
        }
        let runtime = root.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("a.py"), "a").unwrap();
        let text = write_list(&list(&runtime, LISTING, &|| false).unwrap());
        fs::write(runtime.join(LISTING), &text).unwrap();
        let helper = Helper { path: root.join("helper.exe"), hash: [0; 32] };
        let install = Install::new(helper, runtime.clone(), sum(&mut text.as_bytes()).unwrap());
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(runtime.join("a.py")).unwrap();
        assert_eq!(install.whole(), Err("runtime_busy"));
        drop(held);
        assert_eq!(install.whole(), Ok(()));
        // What was seen once stays so for this Lemma.
        fs::write(runtime.join("b.py"), "b").unwrap();
        assert_eq!(install.whole(), Ok(()));
        remove(&root);
    }

    #[test]
    fn a_folder_that_cannot_be_emptied_is_tried_again() {
        let root = std::env::temp_dir().join(format!("lemma-place-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let mut place = Place::new(&root, "q1").unwrap();
        let file = place.directory.join("work").join("big");
        let held = fs::OpenOptions::new().write(true).create_new(true).share_mode(0).open(&file).unwrap();
        assert!(place.empty().is_err() && place.is_full);
        drop(held);
        place.empty().unwrap();
        assert!(!place.is_full && !file.exists() && place.directory.join("work").is_dir());
        drop(place);
        assert_eq!(fs::read_dir(root.join("runs")).unwrap().count(), 0);
        remove(&root);
    }
}
