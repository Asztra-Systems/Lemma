//! Tools that are too large to come with Lemma, such as a compiler. Lemma gets one when somebody needs it, and not before.
//!
//! What a tool consists of is a part of Lemma: where each file comes from, how large it is and its SHA-256. A model can neither
//! name one nor change anything about it. Lemma downloads the files itself, the sandbox unpacks them without the network, and then
//! the whole tree gets its place. Nobody changes it any more, and before this Lemma uses it for the first time, it compares
//! all of it with the list that was made then.
//!
//! What has come of a tool stays until all of it is there, so that nobody has to download that again.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use lemma_exec::place::{Checked, Lock, free, read, real, remove, sum, sweep};
use serde::{Deserialize, Serialize};

use super::fetch::{self, Want};
use super::lean::library::{self, LEAN};
use super::sandbox::{Files, Install, digest, hex, list, measured, read_list, write_list};
use super::{Halt, Step, TOOLS, Trouble, size};
use crate::cancel::lock;
use crate::http::Client;

const TRIES: usize = 3;
/// So many files of one tool come at the same time.
const LOADERS: usize = 8;

/// One tool.
pub struct Part<'a> {
    /// What people type.
    pub name: &'a str,
    /// What it is, for people.
    pub title: &'a str,
    pub version: &'a str,
    /// Under which terms it comes, and where its source is.
    pub terms: &'a str,
    /// How people know the place that it comes from.
    pub from: &'static str,
    pub pieces: &'a [Piece<'a>],
    /// What Lemma itself adds or needs to make it. A Lemma with something else here makes it again.
    pub recipe: &'a [&'a str],
    /// Makes it out of its pieces, in the sandbox.
    pub make: &'a (dyn Fn(&Making<'_>) -> Result<(), Trouble> + Sync),
    /// So much room does it take in the end.
    pub unpacked: u64,
    /// Reading all of it would take too long before every first use. Then only what Windows can execute is read, and of
    /// everything else the size counts.
    pub is_vast: bool,
    /// Others with this name and version stay beside it: each has what the others do not have.
    pub is_layer: bool,
}

/// One file that is downloaded for it.
pub struct Piece<'a> {
    pub file: &'a str,
    pub url: &'a str,
    /// See [`Want`].
    pub onward: &'a [&'a str],
    /// Its size, or the most that it may have if nobody knows its SHA-256.
    pub bytes: u64,
    pub sha256: Option<&'a str>,
}

impl Part<'_> {
    pub fn download(&self) -> u64 {
        self.pieces.iter().map(|piece| piece.bytes).sum()
    }

    /// Where it is, below the place for all of them. People can read this.
    fn place(&self) -> String {
        let mut all =
            self.pieces.iter().map(|piece| piece.sha256.unwrap_or(piece.url)).chain(self.recipe.iter().copied());
        let all = all.by_ref().collect::<Vec<_>>().join("\n");
        let key = sum(&mut all.as_bytes()).map(|sum| hex(&sum)).unwrap_or_default();
        format!("{}-{}-{}", self.name, self.version, key.get(..12).unwrap_or_default())
    }
}

/// What somebody needs who makes one out of what was downloaded. All of these folders are for this alone.
pub struct Making<'a> {
    pub install: &'a Install,
    /// The pieces, with their names.
    pub input: &'a Path,
    /// What is in here in the end is the tool.
    pub files: &'a Path,
    pub scratch: &'a Path,
    pub halt: &'a Halt,
    pub tell: Tell<'a>,
}

pub type Tell<'a> = &'a dyn Fn(Step);

/// What is known about one that has its place.
#[derive(Debug, Serialize, Deserialize)]
pub struct About {
    pub name: String,
    title: String,
    pub version: String,
    unpacked: u64,
    /// SHA-256 of the list of its files.
    list: String,
    /// The same for a list with every single SHA-256, of a vast one.
    #[serde(default)]
    sums: Option<String>,
}

/// A tool that is there. Nobody removes it as long as this exists.
pub struct Held {
    pub folder: PathBuf,
    /// SHA-256 of the list of its files, for the record.
    pub list: String,
    _held: Lock,
}

impl Held {
    /// What is in there.
    pub fn files(&self) -> Option<Files> {
        let list = self.folder.parent()?.join("files.txt");
        read_list(&Checked::open(&list, &digest(&self.list)?).ok()?.text().ok()?)
    }
}

/// What somebody can see and remove.
pub struct Kept {
    pub name: String,
    pub title: String,
    /// Empty for what nobody has finished.
    pub version: String,
    pub bytes: u64,
    pub state: State,
    /// Somebody has it right now, so nobody can remove it.
    pub is_used: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// This Lemma would use it.
    Current,
    /// It belongs to an earlier Lemma.
    Old,
    /// Somebody has changed it, so nobody uses it.
    Damaged,
    /// Somebody was getting it and has not come to the end.
    Unfinished,
}

pub struct Depot {
    install: Arc<Install>,
    root: PathBuf,
    /// Here several versions of the same stay beside each other.
    is_shelf: bool,
    /// Those that this Lemma has compared with their lists.
    checked: Mutex<HashSet<String>>,
}

pub fn storage(_: io::Error) -> Trouble {
    Trouble::new("storage")
}

/// Whether Windows does not hand out a file, mostly because another program has it to itself. That passes, and says nothing about
/// what is in it.
fn is_busy(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

pub fn read_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    try_json(path).ok().flatten()
}

/// The same, but it says so if nobody can know what is there.
fn try_json<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>, Trouble> {
    let mut tries = 0;
    loop {
        match read(path, 1 << 20) {
            Ok(text) => return Ok(serde_json::from_slice(&text).ok()),
            // Somebody has it for a moment. To take it for missing would bring something else.
            Err(error) if is_busy(&error) && tries < 100 => tries += 1,
            Err(error) if is_busy(&error) => return Err(Trouble::new("tool_busy")),
            Err(_) => return Ok(None),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whoever looks into every new file, such as a scanner for viruses, keeps Windows from this for a moment.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..100 {
        match fs::rename(from, to) {
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
    fs::rename(from, to)
}

/// How large everything in a folder is, as far as anybody can see that.
fn weight(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let own = |entry: fs::DirEntry| match entry.metadata() {
        Ok(about) if about.is_dir() => weight(&entry.path()),
        Ok(about) => about.len(),
        Err(_) => 0,
    };
    entries.map(own).sum()
}

/// Waits until nobody else has it.
pub fn wait(halt: &Halt, take: impl Fn() -> io::Result<Lock>) -> Result<Lock, Trouble> {
    let mut refusals = 0;
    loop {
        match take().map_err(|error| error.raw_os_error()) {
            Ok(lock) => return Ok(lock),
            // Somebody has it.
            Err(Some(32)) => refusals = 0,
            // Somebody is just giving it back, or nobody may open it at all.
            Err(Some(5)) if refusals < 100 => refusals += 1,
            Err(_) => return Err(Trouble::new("storage")),
        }
        halt.check()?;
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Depot {
    /// Reads nothing yet.
    pub fn new(install: Arc<Install>, home: &Path) -> Self {
        Self { install, root: home.join("tools"), is_shelf: false, checked: Mutex::default() }
    }

    /// A place of its own for what nobody can name before it is wanted. Who needs which version is decided elsewhere, so none of
    /// them makes room for another one.
    pub fn shelf(install: Arc<Install>, root: PathBuf) -> Self {
        Self { install, root, is_shelf: true, checked: Mutex::default() }
    }

    fn at(&self, part: &str) -> PathBuf {
        self.root.join(part)
    }

    pub fn home_of(&self, part: &Part) -> PathBuf {
        self.at("parts").join(part.place())
    }

    /// The lock of whoever gets this, and the folder where that happens. Both have the same name, see [`sweep`].
    pub(super) fn getting(name: &str) -> String {
        format!("get-{name}")
    }

    /// Removes what a Lemma has left that was ended while it was getting something.
    fn tidy(&self) {
        sweep(&self.at("new"), &self.at("locks"));
    }

    /// Who uses one is asked by its name, so that a new version can take the place of an old one. Where they stay beside each
    /// other, one of them can be in use while another one with its name is made.
    fn user(&self, name: &str, home: &Path) -> String {
        let place = home.file_name().and_then(|place| place.to_str()).filter(|_| self.is_shelf);
        format!("use-{}", place.unwrap_or(name))
    }

    /// Whether nothing has to be downloaded for it, unless somebody has changed it.
    pub fn has(&self, part: &Part) -> bool {
        self.home_of(part).join("about.json").is_file()
    }

    /// What is in there now. For a vast one, see [`Part::is_vast`].
    fn found(&self, is_vast: bool, files: &Path, halt: &Halt) -> io::Result<Files> {
        if is_vast { measured(files, &|| halt.is_over()) } else { list(files, "", &|| halt.is_over()) }
    }

    /// The SHA-256 of its list, if it is there with exactly the files that it was made with. That takes a moment, so it happens
    /// once.
    fn whole(&self, home: &Path, is_vast: bool, halt: &Halt) -> Result<Option<String>, Trouble> {
        let Some(about) = try_json::<About>(&home.join("about.json"))? else { return Ok(None) };
        let Some(place) = home.file_name().and_then(|name| name.to_str()) else { return Ok(None) };
        if lock(&self.checked).contains(place) {
            return Ok(Some(about.list));
        }
        if !self.is_listed(home, ("files.txt", &about.list), is_vast, halt)? {
            return Ok(None);
        }
        lock(&self.checked).insert(place.to_owned());
        Ok(Some(about.list))
    }

    /// Whether the files are those of this list, which has this SHA-256.
    fn is_listed(
        &self,
        home: &Path,
        (name, sha256): (&str, &str),
        is_vast: bool,
        halt: &Halt,
    ) -> Result<bool, Trouble> {
        let compare = || -> io::Result<bool> {
            let odd = || io::Error::from(io::ErrorKind::InvalidData);
            let mut listed = Checked::open(&home.join(name), &digest(sha256).ok_or_else(odd)?)?;
            let listed = read_list(&listed.text()?).ok_or_else(odd)?;
            Ok(self.found(is_vast, &home.join("files"), halt)? == listed)
        };
        let mut tries = 0;
        loop {
            let done = compare();
            // Whoever is stopped has not seen all of it.
            halt.check()?;
            match done {
                Ok(is_same) => return Ok(is_same),
                // To take it for damaged would download it again.
                Err(error) if is_busy(&error) && tries < 10 => tries += 1,
                Err(error) if is_busy(&error) => return Err(Trouble::new("tool_busy")),
                Err(_) => return Ok(false),
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// Reads every file of everything with this name, and takes away what is not as it was. In no case does it get anything.
    pub fn sort_out(&self, name: &str, halt: &Halt) -> Result<(), Trouble> {
        let start = format!("{name}-");
        for entry in fs::read_dir(self.at("parts")).into_iter().flatten().flatten() {
            let (home, place) = (entry.path(), entry.file_name());
            let is_it = |about: &About| about.name == name;
            let about = try_json::<About>(&home.join("about.json"))?;
            let is_whole = match &about {
                Some(about) if !is_it(about) => continue,
                None if !place.to_string_lossy().starts_with(&start) => continue,
                None => false,
                Some(About { sums: Some(sums), .. }) => self.is_listed(&home, ("sums.txt", sums), false, halt)?,
                Some(about) => self.is_listed(&home, ("files.txt", &about.list), false, halt)?,
            };
            if !is_whole {
                let locks = self.at("locks");
                let _get = wait(halt, || Lock::new(&locks, &Self::getting(name)))?;
                let _alone = wait(halt, || Lock::new(&locks, &self.user(name, &home)))?;
                let new = self.at("new").join(Self::getting(name));
                self.throw_away(&home, &new).map_err(storage)?;
                remove(&new);
            }
        }
        Ok(())
    }

    /// Finds what is there of this name at this place, and gets nothing. There is none if somebody has changed it.
    pub fn hold(&self, name: &str, home: &Path, is_vast: bool, halt: &Halt) -> Result<Option<Held>, Trouble> {
        let locks = self.at("locks");
        fs::create_dir_all(&locks).map_err(storage)?;
        let user = self.user(name, home);
        let held = wait(halt, || Lock::shared(&locks, &user))?;
        let Some(list) = self.whole(home, is_vast, halt)? else { return Ok(None) };
        let folder = real(&home.join("files")).map_err(storage)?;
        Ok(Some(Held { folder, list, _held: held }))
    }

    /// Finds it, and takes it away if somebody has changed it. In no case does it get anything.
    pub fn find(&self, part: &Part, halt: &Halt) -> Result<Option<Held>, Trouble> {
        let home = self.home_of(part);
        let found = self.hold(part.name, &home, part.is_vast, halt)?;
        if found.is_none() {
            let locks = self.at("locks");
            let _get = wait(halt, || Lock::new(&locks, &Self::getting(part.name)))?;
            // Somebody can still be using it, or has made it again by now.
            let alone = Lock::new(&locks, &self.user(part.name, &home)).ok();
            if alone.is_some() && home.exists() && self.whole(&home, part.is_vast, halt)?.is_none() {
                halt.check()?;
                let new = self.at("new").join(Self::getting(part.name));
                self.throw_away(&home, &new).map_err(storage)?;
                remove(&new);
            }
        }
        Ok(found)
    }

    /// Finds it, or gets it.
    pub fn prepare(&self, part: &Part, halt: &Halt, tell: Tell<'_>) -> Result<Held, Trouble> {
        // Somebody can remove it between the look and the use.
        for _ in 0..TRIES {
            if let Some(held) = self.hold(part.name, &self.home_of(part), part.is_vast, halt)? {
                return Ok(held);
            }
            self.get(part, halt, tell)?;
        }
        Err(Trouble::new("storage"))
    }

    /// Downloads and makes it. Only one Lemma does that at a time.
    fn get(&self, part: &Part, halt: &Halt, tell: Tell<'_>) -> Result<(), Trouble> {
        self.install.whole().map_err(Trouble::new)?;
        let _lock = wait(halt, || Lock::new(&self.at("locks"), &Self::getting(part.name)))?;
        // Somebody else can have done it meanwhile.
        if self.whole(&self.home_of(part), part.is_vast, halt)?.is_some() {
            return Ok(());
        }
        halt.check()?;
        // Whoever has left something here is gone. None of it may get into what comes now.
        self.tidy();
        let [new, input] = [self.at("new"), self.at("pieces")].map(|folder| folder.join(Self::getting(part.name)));
        remove(&new);
        let done = self.get_into(&new, &input, part, halt, tell);
        remove(&new);
        // What has no SHA-256 can be something else the next time.
        if done.is_ok() || part.pieces.iter().any(|piece| piece.sha256.is_none()) {
            remove(&input);
        }
        // Nothing is left if nothing has come.
        let _ = fs::remove_dir(&input);
        done
    }

    fn get_into(&self, new: &Path, input: &Path, part: &Part, halt: &Halt, tell: Tell<'_>) -> Result<(), Trouble> {
        let work = new.join("work");
        let (files, scratch) = (work.join("files"), new.join("scratch"));
        for folder in [input, &files, &scratch, &self.at("parts")] {
            fs::create_dir_all(folder).map_err(storage)?;
        }
        // An earlier try has left these, and what is not a piece of this one belongs to something else.
        let pieces: HashSet<_> = part.pieces.iter().map(|piece| piece.file).collect();
        for entry in fs::read_dir(input).map_err(storage)?.flatten() {
            if entry.file_name().to_str().is_none_or(|name| !pieces.contains(name)) {
                fs::remove_file(entry.path()).map_err(storage)?;
            }
        }
        let is_about_it = |code: &str| code.starts_with("tool_") || code == "library_large";
        let about = |trouble: Trouble| match trouble.more.is_empty() && is_about_it(trouble.code) {
            true => trouble.with(format!("Missing: {}.", part.title)),
            false => trouble,
        };
        self.load(part, input, halt, tell).map_err(about)?;
        tell(Step::Unpacking);
        let [input, files, scratch] = [real(input), real(&files), real(&scratch)];
        let (input, files, scratch) = (input.map_err(storage)?, files.map_err(storage)?, scratch.map_err(storage)?);
        let made = (part.make)(&Making {
            install: &self.install,
            input: &input,
            files: &files,
            scratch: &scratch,
            halt,
            tell,
        });
        halt.check()?;
        made.map_err(about)?;
        // From here on nobody else has anything to do with it.
        let listed = |name: &str, is_vast: bool| -> Result<(String, u64), Trouble> {
            let found = self.found(is_vast, &files, halt);
            halt.check()?;
            let found = found.map_err(|_| about(Trouble::new("tool_unpacked")))?;
            let text = write_list(&found);
            fs::write(work.join(name), &text).map_err(storage)?;
            Ok((hex(&sum(&mut text.as_bytes()).map_err(storage)?), found.values().map(|(_, size)| size).sum()))
        };
        let (list, unpacked) = listed("files.txt", part.is_vast)?;
        let sums = if part.is_vast { Some(listed("sums.txt", false)?.0) } else { None };
        let [name, title, version] = [part.name, part.title, part.version].map(str::to_owned);
        let about =
            serde_json::to_vec_pretty(&About { name, title, version, unpacked, list, sums }).unwrap_or_default();
        fs::write(work.join("about.json"), about).map_err(storage)?;
        // Nobody may be using what is there: it is damaged, or it belongs to an earlier Lemma.
        let home = self.home_of(part);
        let user = self.user(part.name, &home);
        let _alone = wait(halt, || Lock::new(&self.at("locks"), &user))?;
        let is_in_the_way = |about: &About| {
            !self.is_shelf && about.name == part.name && !(part.is_layer && about.version == part.version)
        };
        for (path, _) in self.all().into_iter().filter(|(_, about)| is_in_the_way(about)) {
            self.throw_away(&path, new).map_err(storage)?;
        }
        if home.exists() {
            self.throw_away(&home, new).map_err(storage)?;
        }
        drop((input, files, scratch));
        rename(&work, &home).map_err(storage)?;
        lock(&self.checked).insert(part.place());
        Ok(())
    }

    /// Downloads all of its pieces, several at a time if there are many. As soon as one cannot come, no other one begins.
    fn load(&self, part: &Part, input: &Path, halt: &Halt, tell: Tell<'_>) -> Result<(), Trouble> {
        let floor = self.install.index.free.saturating_add(part.unpacked);
        let (all, room) = (part.download(), free(input).unwrap_or(0));
        let has_come = |piece: &Piece| fs::metadata(input.join(piece.file)).map_or(0, |about| about.len());
        let left = all.saturating_sub(part.pieces.iter().map(has_come).sum());
        if room < floor.saturating_add(left) {
            let (needed, room) = (size(floor.saturating_add(left)), size(room));
            return Err(Trouble::new("disk_low").with(format!("{} needs {needed}, and {room} are free.", part.title)));
        }
        let client = Client::direct(self.install.mirror.is_none());
        let (next, done) = (AtomicUsize::new(0), AtomicU64::new(0));
        let size = part.pieces.iter().all(|piece| piece.sha256.is_some()).then_some(all);
        let get = |piece: &Piece, said: &mpsc::Sender<()>| {
            let url = match &self.install.mirror {
                Some(mirror) => format!("{mirror}{}", piece.file),
                None => piece.url.to_owned(),
            };
            let (onward, sha256) = (piece.onward, piece.sha256);
            let want = Want { url: &url, onward, most: piece.bytes, sha256, free: floor, times: 1 };
            // Another try can begin at nothing again.
            let mut own = AtomicU64::new(0);
            let step = |now: u64, _: Option<u64>| {
                let before = own.swap(now, Ordering::Relaxed);
                done.fetch_add(now.wrapping_sub(before), Ordering::Relaxed);
                let _ = said.send(());
            };
            // Where nobody knows what it should be, it can just be too much.
            let large = if sha256.is_some() { "tool_damaged" } else { "library_large" };
            let codes = ["tool_offline", "tool_slow", "tool_gone", large, "tool_damaged"];
            let bytes = fetch::fetch(&client, &want, &input.join(piece.file), halt, &step)
                .map_err(|miss| fetch::trouble(miss, codes))?;
            done.fetch_add(bytes.wrapping_sub(*own.get_mut()), Ordering::Relaxed);
            let _ = said.send(());
            Ok(())
        };
        let loader = |said: mpsc::Sender<()>| {
            while let Some(piece) = part.pieces.get(next.fetch_add(1, Ordering::Relaxed)) {
                let got = get(piece, &said);
                if got.is_err() {
                    next.store(part.pieces.len(), Ordering::Relaxed);
                    return got;
                }
            }
            Ok(())
        };
        std::thread::scope(|scope| {
            let (said, news) = mpsc::channel();
            // Somebody else may take a while to answer, and until then people should know who that is.
            let _ = said.send(());
            let loaders: Vec<_> = (0..LOADERS.min(part.pieces.len()))
                .map(|_| {
                    let (said, loader) = (said.clone(), &loader);
                    scope.spawn(move || loader(said))
                })
                .collect();
            drop(said);
            let mut told = None;
            for () in news {
                let done = done.load(Ordering::Relaxed);
                // Whoever waits wants to know when all of it is there.
                if told != Some(done >> 20) || done == all {
                    let (name, from) = (part.title.into(), part.from);
                    tell(Step::Getting { name, from, done, all: size });
                    told = Some(done >> 20);
                }
            }
            loaders.into_iter().try_for_each(|loader| loader.join().unwrap_or_else(|_| Err(Trouble::new("storage"))))
        })
    }

    /// Takes one away as a whole or not at all, so nobody ever finds a part of it.
    fn throw_away(&self, home: &Path, new: &Path) -> io::Result<()> {
        let gone = new.join("gone");
        remove(&gone);
        fs::create_dir_all(new)?;
        rename(home, &gone)?;
        if let Some(place) = home.file_name().and_then(|name| name.to_str()) {
            lock(&self.checked).remove(place);
        }
        remove(&gone);
        Ok(())
    }

    /// Where each one is, and what is known about it.
    pub fn all(&self) -> Vec<(PathBuf, About)> {
        let entries = fs::read_dir(self.at("parts")).into_iter().flatten().flatten();
        let read = |entry: fs::DirEntry| Some((entry.path(), read_json(&entry.path().join("about.json"))?));
        let mut all: Vec<_> = entries.filter_map(read).collect();
        all.sort_by(|one: &(PathBuf, About), other| one.0.cmp(&other.0));
        all
    }

    /// What is there, also of an earlier Lemma, and what somebody has left who was getting something.
    pub fn kept(&self) -> Vec<Kept> {
        let current: Vec<_> = TOOLS.iter().chain([&&LEAN]).map(|part| self.home_of(part)).collect();
        let state = |path: &PathBuf, about: &About| match () {
            // To find that out about any other one takes as long as to use it.
            () if about.sums.is_some() && matches!(self.whole(path, true, &Halt::default()), Ok(None)) => {
                State::Damaged
            }
            () if self.is_shelf || current.contains(path) || library::is_layer(about) => State::Current,
            () => State::Old,
        };
        let locks = self.at("locks");
        let kept = |(path, about): (PathBuf, About)| Kept {
            state: state(&path, &about),
            is_used: Lock::new(&locks, &self.user(&about.name, &path)).is_err(),
            name: about.name,
            title: about.title,
            version: about.version,
            bytes: about.unpacked,
        };
        let mut all: Vec<_> = self.all().into_iter().map(kept).collect();
        all.extend(self.left().into_iter().map(|name| {
            let bytes = self.remains(&name).iter().map(|folder| weight(folder)).sum();
            let (title, version) = ("What was left of getting it".into(), String::new());
            Kept { title, version, name, bytes, state: State::Unfinished, is_used: false }
        }));
        all
    }

    /// The names of what somebody was getting who has not come to the end and does not do anything about it now. A tool that has
    /// lost its description is called like its folder.
    fn left(&self) -> BTreeSet<String> {
        let names = |folder: &str| {
            let entries = fs::read_dir(self.at(folder)).into_iter().flatten().flatten();
            entries.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let is_left = |name: &String| Lock::new(&self.at("locks"), name).is_ok();
        let getting = names("new").into_iter().chain(names("pieces")).filter(is_left);
        let mut left: BTreeSet<_> = getting.filter_map(|name| Some(name.strip_prefix("get-")?.to_owned())).collect();
        left.extend(names("parts").into_iter().filter(|name| !self.at("parts").join(name).join("about.json").exists()));
        left
    }

    /// What there is of such a thing.
    fn remains(&self, name: &str) -> Vec<PathBuf> {
        let getting = Self::getting(name);
        let mut all = vec![self.at("new").join(&getting), self.at("pieces").join(getting)];
        let part = self.at("parts").join(name);
        all.extend(Some(part).filter(|part| !part.join("about.json").exists()));
        all.retain(|folder| folder.is_dir());
        all
    }

    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// Removes this one, whichever version it has, or all of them. Returns whether there was any, or nothing if somebody is using
    /// it.
    pub fn remove(&self, name: Option<&str>) -> io::Result<Option<bool>> {
        // None of them is called like the way to something.
        if !self.root.is_dir() || name.is_some_and(|name| name.contains('/')) {
            return Ok(Some(false));
        }
        let names = match name {
            Some(name) => HashSet::from([name.to_owned()]),
            None => self.all().into_iter().map(|(_, about)| about.name).chain(self.left()).collect(),
        };
        let mut was_there = false;
        for name in names {
            match self.remove_one(&name)? {
                Some(found) => was_there |= found,
                None => return Ok(None),
            }
        }
        self.tidy();
        Ok(Some(was_there))
    }

    fn remove_one(&self, name: &str) -> io::Result<Option<bool>> {
        let locks = self.at("locks");
        let is_left = self.left().contains(name);
        let Ok(_get) = Lock::new(&locks, &Self::getting(name)) else { return Ok(None) };
        let homes: Vec<_> =
            self.all().into_iter().filter(|(_, about)| about.name == name).map(|(home, _)| home).collect();
        let users: HashSet<_> = homes.iter().map(|home| self.user(name, home)).collect();
        let alone: Vec<_> = users.iter().map_while(|user| Lock::new(&locks, user).ok()).collect();
        if alone.len() < users.len() {
            return Ok(None);
        }
        let left = if is_left { self.remains(name) } else { Vec::new() };
        let new = self.at("new").join(Self::getting(name));
        for home in &homes {
            self.throw_away(home, &new)?;
        }
        remove(&new);
        left.iter().for_each(|folder| remove(folder));
        Ok(Some(!homes.is_empty() || !left.is_empty()))
    }
}
