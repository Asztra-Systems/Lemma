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

use super::packages::Index;

/// Starts every program, see there.
const RUN: &str = include_str!("run.py");
/// The names, sizes and hashes of all files of the runtime.
const LISTING: &str = "runtime.txt";
/// The names that Lemma looks up at the index without a question.
const KNOWN: &str = "known-packages.txt";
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
    let read = |(name, path, size): &(String, PathBuf, u64)| match is_over() {
        true => Err(io::ErrorKind::Interrupted.into()),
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
    /// Which of them are so widely used that their names tell nobody anything, one in each line.
    pub known: PathBuf,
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
        let known = runtime.join(KNOWN);
        Self { helper, runtime, listing, index: Index::public(), known, is_whole: OnceLock::new() }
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
    /// What it wanted to import belongs to Python and is not in this one.
    pub is_own: bool,
}

impl Ran {
    /// The program has ended by itself, but what carried its output had to be ended before it was done.
    pub fn is_short(&self) -> bool {
        self.status == Status::Exited && self.why == Some("cleanup_forced")
    }

    /// Why nothing else can run either.
    pub fn trouble(&self) -> Option<&'static str> {
        if self.is_clean { self.why.filter(|why| super::lasts(why)) } else { Some("cleanup") }
    }
}

pub fn run(
    install: &Install,
    place: &mut Place,
    operation: u32,
    code: &str,
    packages: &[PathBuf],
    limits: Limits,
    desk: Desk,
) -> io::Result<Ran> {
    if let Err(why) = install.whole() {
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
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(io::ErrorKind::InvalidInput);
    let packages = packages.iter().map(|path| text(path)).collect::<Result<Vec<_>, _>>()?;
    for (name, text) in [(RUNNER, RUN), (PROGRAM, code), ("packages.txt", &packages.join("\n"))] {
        fs::File::create_new(input.join(name))?.write_all(text.as_bytes())?;
    }
    let runtime = real(&install.runtime)?;
    let work = text(&place.directory.join("work"))?;
    let library = text(&runtime.join("Lib"))?;
    let record = end.join("end.json");
    // Nothing of the user's: no variables, no packages, no startup files, nothing written beside the program.
    // It may use twice its time on processors, so more of them than two would only end it earlier.
    let words = ["-I", "-B", "-u", "-X", "utf8", "-X", "int_max_str_digits=0", "-X", "cpu_count=2"].map(str::to_owned);
    let files = [&input.join(RUNNER), &input.join(PROGRAM), &record, &input.join("packages.txt")];
    let files = files.into_iter().map(|path| text(path)).collect::<Result<Vec<_>, _>>()?;
    // The model is told which file it was, and not where that is on this computer.
    let folders = [text(&input)?, library, text(&runtime)?, work.clone()].into_iter().chain(packages.iter().cloned());
    let hidden = [(files[1].clone(), "program.py")].into_iter().chain(folders.map(|folder| (folder + "\\", "")));
    let hidden: Vec<_> = hidden.collect();
    let plan = Plan {
        id: format!("{}-{operation}", place.run),
        program: text(&runtime.join("python.exe"))?,
        arguments: words.into_iter().chain(files).collect(),
        readable: [vec![text(&runtime)?, text(&input)?], packages].concat(),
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
    let [stdout, stderr] = [stdout, stderr].map(|said| without(said, &hidden));
    Ok(Ran { status, code, why, exception, stdout, stderr, peak_memory, time, is_full, is_clean })
}

/// What was said with these paths replaced, also where they stand in quotes with two of each backslash.
fn without(said: Vec<u8>, paths: &[(String, &str)]) -> Vec<u8> {
    if !said.windows(2).any(|two| two == b":\\") {
        return said;
    }
    let said = String::from_utf8_lossy(&said).into_owned();
    let hide = |said: String, (path, name): &(String, &str)| {
        said.replace(path, name).replace(&path.replace('\\', "\\\\"), name)
    };
    paths.iter().fold(said, hide).into_bytes()
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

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
