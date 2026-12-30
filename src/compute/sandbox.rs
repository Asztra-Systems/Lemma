//! Where programs work, and the Python and the helper that belong to this Lemma.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use lemma_exec::place::{Checked, Lock, read, real, remove, sum, sweep};
use lemma_exec::supervise::{self, Helper};
pub use lemma_exec::supervise::{Desk, Stop};
pub use lemma_exec::{Limits, Status};
use lemma_exec::{Outcome, Plan};
use serde::Deserialize;

/// Starts every program, see there.
const RUN: &str = include_str!("run.py");
/// The names, sizes and hashes of all files of the runtime.
const LISTING: &str = "runtime.txt";

/// The helper and the Python that were built and tested together with this Lemma.
#[derive(Debug)]
pub struct Install {
    pub helper: Helper,
    pub runtime: PathBuf,
    /// SHA-256 of the [`LISTING`] in there.
    pub listing: [u8; 32],
    /// Whether all of the runtime is what it should be. That takes a moment, so it happens before the first program.
    is_whole: OnceLock<Result<(), &'static str>>,
}

fn digest(text: &str) -> Option<[u8; 32]> {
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
        Self { helper, runtime, listing, is_whole: OnceLock::new() }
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
        Some(Self::new(helper, beside.join("python"), listing))
    }

    /// The part that is not even there. What is there gets checked before it is used.
    pub fn missing(&self) -> Option<&'static str> {
        if lemma_exec::is_elevated() {
            return Some("elevated");
        }
        if !self.helper.path.is_file() {
            return Some("helper_missing");
        }
        (!self.runtime.join(LISTING).is_file()).then_some("runtime_missing")
    }

    fn check(&self) -> Result<(), &'static str> {
        *self.is_whole.get_or_init(|| self.compare())
    }

    /// Whether the runtime has exactly the files that it was delivered with. Python imports whatever is there.
    fn compare(&self) -> Result<(), &'static str> {
        let modified = |_| "runtime_modified";
        let mut listing = Checked::open(&self.runtime.join(LISTING), &self.listing).map_err(modified)?;
        let text = listing.text().map_err(modified)?;
        let line = |line: &str| {
            let mut parts = line.splitn(3, ' ');
            let (hash, size) = (digest(parts.next()?)?, parts.next()?.parse::<u64>().ok()?);
            Some((parts.next()?.to_owned(), (hash, size)))
        };
        let mut files: BTreeMap<_, _> = text.lines().map(line).collect::<Option<_>>().ok_or("runtime_modified")?;
        let mut left = vec![self.runtime.clone()];
        while let Some(directory) = left.pop() {
            for entry in fs::read_dir(directory).map_err(modified)? {
                let path = entry.map_err(modified)?.path();
                let found = fs::symlink_metadata(&path).map_err(modified)?;
                if found.is_dir() {
                    left.push(path);
                    continue;
                }
                let name = path.strip_prefix(&self.runtime).ok().and_then(Path::to_str).unwrap_or_default();
                if name == LISTING {
                    continue;
                }
                let (hash, size) = files.remove(&name.replace('\\', "/")).ok_or("runtime_modified")?;
                let is_same = found.is_file()
                    && found.len() == size
                    && fs::File::open(&path).and_then(|mut file| sum(&mut file)).is_ok_and(|sum| sum == hash);
                if !is_same {
                    return Err("runtime_modified");
                }
            }
        }
        if files.is_empty() { Ok(()) } else { Err("runtime_missing") }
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
    /// Another Lemma leaves this alone for as long as it is there.
    lock: Option<Lock>,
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
        Ok(Self { run: run.to_owned(), directory, is_new, is_full: false, lock: Some(lock) })
    }

    pub fn is_for(&self, run: &str) -> bool {
        self.run == run
    }

    pub fn is_new(&self) -> bool {
        self.is_new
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
    pub time: Duration,
    /// What it has written could not be removed, and until it is, nothing else can work there.
    pub is_full: bool,
    pub(super) is_clean: bool,
}

/// What has ended a program.
#[derive(Deserialize)]
pub struct Raised {
    #[serde(rename = "exception")]
    pub name: String,
    /// Python asked for memory and got none. It has other errors with the same name.
    pub is_memory: bool,
}

impl Ran {
    /// The program has ended by itself, but what carried its output had to be ended before it was done.
    pub fn is_short(&self) -> bool {
        self.status == Status::Exited && self.why == Some("cleanup_forced")
    }

    /// Why nothing else can run either.
    pub fn trouble(&self) -> Option<&'static str> {
        let lasts = |why: &&str| {
            matches!(
                *why,
                "elevated"
                    | "helper_missing"
                    | "helper_modified"
                    | "helper_incompatible"
                    | "runtime_missing"
                    | "runtime_modified"
                    | "sandbox_unavailable"
                    | "policy_unsupported"
            )
        };
        if self.is_clean { self.why.filter(lasts) } else { Some("cleanup") }
    }
}

pub fn run(
    install: &Install,
    place: &mut Place,
    operation: u32,
    code: &str,
    limits: Limits,
    desk: Desk,
) -> io::Result<Ran> {
    if let Err(why) = install.missing().map_or_else(|| install.check(), Err) {
        return Ok(Ran {
            status: Status::Refused,
            code: None,
            why: Some(why),
            exception: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            peak_memory: 0,
            time: Duration::ZERO,
            is_full: false,
            is_clean: true,
        });
    }
    if place.is_full {
        place.empty()?;
    }
    let (input, end) =
        (place.directory.join(format!("in{operation}")), place.directory.join(format!("end{operation}")));
    // Both belong to this program alone. What a crash has left there is no part of it.
    for directory in [&input, &end] {
        remove(directory);
        fs::create_dir(directory)?;
    }
    for (name, text) in [("run.py", RUN), ("program.py", code)] {
        fs::File::create_new(input.join(name))?.write_all(text.as_bytes())?;
    }
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(io::ErrorKind::InvalidInput);
    let runtime = real(&install.runtime)?;
    let work = text(&place.directory.join("work"))?;
    let record = end.join("end.json");
    // Nothing of the user's: no variables, no packages, no startup files, nothing written beside the program.
    let words = ["-I", "-B", "-u", "-X", "utf8", "-X", "int_max_str_digits=0"].map(str::to_owned);
    let files = [text(&input.join("run.py"))?, text(&input.join("program.py"))?, text(&record)?];
    let plan = Plan {
        id: format!("{}-{operation}", place.run),
        program: text(&runtime.join("python.exe"))?,
        arguments: words.into_iter().chain(files).collect(),
        readable: vec![text(&runtime)?, text(&input)?],
        writable: vec![work.clone(), text(&end)?],
        directory: work,
        limits,
    };
    let outcome = supervise::run(&plan, &install.helper, desk);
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
    let is_full = outcome.status == Status::DiskLimit && place.empty().is_err();
    let Outcome { status, code, why, is_clean, stdout, stderr, peak_memory, time, .. } = outcome;
    Ok(Ran { status, code, why, exception, stdout, stderr, peak_memory, time, is_full, is_clean })
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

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
