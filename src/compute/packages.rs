//! Public packages that programs can import: which are here, and how others get here.
//!
//! Each step can do as little as it needs. pip, which belongs to the Python of this Lemma, chooses versions that go together: it
//! has the network, and it cannot start anything (see `choose.py`). Lemma downloads the files itself and compares them with
//! their hashes. The sandbox unpacks them, without the network (see `unpack.py`). Then a package gets its place, nobody
//! changes it any more, and only a program that has named it, or something that needs it, can read it, in the sandbox as well.
//!
//! What a model says is a name and maybe a version ([`Requirement`]). It has no way to say where something comes from. A name
//! can have something of the conversation in it, so only those that tell nobody anything are looked up without a question
//! ([`Shelf::unfamiliar`]).

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs::{self, File};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::ScopedJoinHandle;
use std::time::{Duration, Instant, SystemTime};

use lemma_exec::place::{Checked, Lock, read, real, remove, sum};
use lemma_exec::supervise::{Exits, FREE};
use lemma_exec::{Limits, Status, consult, system};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::depot::{Tell, read_json, rename, storage, wait};
use super::fetch::{self, Miss, Want};
use super::local::PROCESSES;
use super::plan::{Kind, Leave, Missing, Plan, Size, is_common, usually, with_needs};
use super::sandbox::{self, Errand, Install, digest, hex, list, read_list, write_list};
use super::{Halt, MEMORY, Requirement, Step, Trouble, is_version};
use crate::cancel::lock;
use crate::http::{Client, Request};

const CHOOSE: &str = include_str!("choose.py");
const UNPACK: &str = include_str!("unpack.py");
/// For what Python these are. Another one needs other packages.
const PYTHON: &str = "cp314";
/// The right to change the dates of a file and nothing else.
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
/// So many packages may belong together. A plan has no room for many more folders.
const TOGETHER: usize = 48;
/// So much may be downloaded for one program.
pub const DOWNLOAD: u64 = 300 << 20;
/// So much may all packages take before those go that nobody has used for the longest time.
const KEPT: u64 = 5 << 30;
/// So much may all packages take that somebody gets at once.
const UNPACKED: u64 = 3 << 30;
/// How long choosing may take, and then each download.
const PATIENCE: [Duration; 2] = [Duration::from_secs(120), Duration::from_secs(900)];
const TRIES: usize = 3;
/// How many are unpacked at the same time.
const AT_ONCE: usize = 3;

/// How people know the index.
const FROM: &str = "pypi.org";

/// What may come by itself if somebody allows that, see [`super::Acquire::Common`]: so much for one question, so much may be there of
/// it in all, and so much of the disk has to stay free.
const COMMON: [u64; 3] = [150_000_000, 1_000_000_000, 2_000_000_000];
/// Of so many questions it is known how much has come for them.
const QUESTIONS: usize = 64;
/// What is not known of a package takes so many times its size once it is unpacked and compiled.
const GROWS: u64 = 5;

/// Where packages come from. Only a test has another place than [`Index::public`].
#[derive(Clone, Debug)]
pub struct Index {
    /// What there is.
    pub names: String,
    /// All files begin with this.
    pub files: String,
    pub is_local: bool,
    /// So much of the disk has to stay free.
    pub free: u64,
}

impl Index {
    pub fn public() -> Self {
        let (names, files) = ("https://pypi.org/simple/", "https://files.pythonhosted.org/packages/");
        Self { names: names.into(), files: files.into(), is_local: false, free: FREE }
    }
}

/// One file with one version of one package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wheel {
    pub name: String,
    pub version: String,
    url: String,
    sha256: String,
    /// The names of the packages that this one needs, or would need elsewhere or for more than somebody wants from it.
    needs: Vec<String>,
}

impl Wheel {
    fn file(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or_default()
    }

    /// Where it is on the shelf. People can read this.
    fn place(&self) -> String {
        format!("{}-{}-{}", self.name, self.version, &self.sha256[..12])
    }

    /// Whether this is a file of the index with what it says about itself. It can come from a record that was damaged.
    fn is_sound(&self, index: &Index) -> bool {
        let (file, name) = (self.file(), Requirement::read(&self.name));
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"._-+!".contains(&byte);
        self.url.starts_with(&index.files)
            && self.url.bytes().all(|byte| is_plain(byte) || b":/%".contains(&byte))
            && !self.url.contains("..")
            && name.is_some_and(|name| {
                let own = file.split('-').next().unwrap_or_default();
                name.is_any()
                    && name.name == self.name
                    && Requirement::read(own).is_some_and(|own| own.name == name.name)
            })
            && is_version(&self.version)
            && file.len() <= 200
            && file.ends_with(".whl")
            && file.bytes().all(is_plain)
            && digest(&self.sha256).is_some()
    }
}

/// Versions that were chosen together. They stay as they are until somebody removes them.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Choice {
    python: String,
    asked: Vec<String>,
    wheels: Vec<Wheel>,
    /// Which of them came first. The dates of files do not say that: they change with a copy, and Windows gives a new file the date
    /// of the one that had its name a moment ago.
    #[serde(default)]
    turn: u64,
}

impl Choice {
    fn has(&self, one: &Requirement) -> bool {
        self.asked.contains(&one.to_string())
            || self.wheels.iter().any(|wheel| wheel.name == one.name && one.is_met_by(&wheel.version))
    }
}

/// Those of them that somebody wants and those that these need. Nobody gets any other one: it could have a module with the name
/// of one that is wanted.
fn needed<'a>(wheels: &'a [Wheel], wanted: &[Requirement]) -> Vec<&'a Wheel> {
    let mut names: Vec<&str> = wanted.iter().map(|one| &*one.name).collect();
    let mut found = BTreeMap::new();
    while let Some(name) = names.pop() {
        if let Some(wheel) = wheels.iter().find(|wheel| wheel.name == name)
            && found.insert(name, wheel).is_none()
        {
            names.extend(wheel.needs.iter().map(String::as_str));
        }
    }
    found.into_values().collect()
}

fn asked(wanted: &[Requirement]) -> Vec<String> {
    let mut asked: Vec<String> = wanted.iter().map(ToString::to_string).collect();
    asked.sort();
    asked
}

/// What is known about a package that has its place.
#[derive(Debug, Serialize, Deserialize)]
struct About {
    wheel: Wheel,
    bytes: u64,
    unpacked: u64,
    /// SHA-256 of the list of its files.
    list: String,
}

/// Packages for one program. Nobody removes them as long as this exists.
pub struct Ready {
    pub wheels: Vec<Wheel>,
    pub folders: Vec<PathBuf>,
    /// How many were downloaded for this, and how many bytes.
    pub got: (usize, u64),
    _held: Lock,
}

impl Ready {
    /// Exactly what a program has had, for the record of it.
    pub fn list(&self) -> Vec<Value> {
        self.wheels.iter().map(|wheel| json!([wheel.name, wheel.version, wheel.sha256])).collect()
    }
}

/// What somebody can see and remove.
pub struct Kept {
    pub name: String,
    pub version: String,
    pub bytes: u64,
}

pub struct Shelf {
    install: Arc<Install>,
    root: PathBuf,
    /// Those whose files this Lemma has compared with their list.
    checked: Mutex<HashSet<String>>,
}

impl Shelf {
    /// Reads nothing yet.
    pub fn new(install: Arc<Install>, home: &Path) -> Self {
        Self { install, root: home.join("packages"), checked: Mutex::default() }
    }

    fn index(&self) -> &Index {
        &self.install.index
    }

    fn at(&self, part: &str) -> PathBuf {
        self.root.join(part)
    }

    fn home_of(&self, wheel: &Wheel) -> PathBuf {
        self.at("wheels").join(wheel.place())
    }

    /// All choices and where they are kept, those that were made first at the beginning.
    fn choices(&self) -> Vec<(PathBuf, Choice)> {
        let entries = fs::read_dir(self.at("choices")).into_iter().flatten().flatten();
        let mut found: Vec<_> = entries
            .filter_map(|entry| {
                let choice: Choice = read_json(&entry.path())?;
                let is_sound = choice.python == PYTHON
                    && choice.wheels.len() <= TOGETHER
                    && choice.wheels.iter().all(|wheel| wheel.is_sound(self.index()))
                    && choice.asked.iter().all(|asked| {
                        Requirement::read(asked)
                            .is_some_and(|asked| choice.wheels.iter().any(|wheel| wheel.name == asked.name))
                    });
                is_sound.then(|| (entry.path(), choice))
            })
            .collect();
        found.sort_by(|(at, one), (other_at, other)| one.turn.cmp(&other.turn).then_with(|| at.cmp(other_at)));
        found
    }

    /// What was chosen before, if that answers this as well. Somebody who wants less gets the same versions again, and so does
    /// somebody who wants two of them together: a package only has a say about those that it needs, and these are in the
    /// same choice. So two choices go together if they agree about everything that both are needed for.
    ///
    /// Of several answers the one that was chosen first counts. None can come before it later, so the same names go on to mean
    /// the same versions.
    fn known(&self, wanted: &[Requirement]) -> Option<Vec<Wheel>> {
        let choices = self.choices();
        let first = |wanted: &[Requirement], fits: &dyn Fn(&Choice) -> bool| {
            let (path, choice) = choices.iter().find(|(_, choice)| fits(choice))?;
            Some((path, needed(&choice.wheels, wanted)))
        };
        let words = asked(wanted);
        let just_this = first(wanted, &|choice| choice.asked == words).map(|one| vec![one]);
        let parts = wanted.iter().map(|one| first(std::slice::from_ref(one), &|choice| choice.has(one))).collect();
        let whole = first(wanted, &|choice| wanted.iter().all(|one| choice.has(one))).map(|one| vec![one]);
        [just_this, parts, whole].into_iter().flatten().find_map(|parts: Vec<_>| {
            let mut together = BTreeMap::new();
            for wheel in parts.iter().flat_map(|(_, wheels)| wheels) {
                if together.insert(&wheel.name, *wheel).is_some_and(|other| other != *wheel) {
                    return None;
                }
            }
            for (path, _) in &parts {
                // It was used just now. If that cannot be written down, it only goes earlier than it would have to. Whoever asks
                // for no more than this right is in nobody's way: others may be reading it at this moment.
                let file = File::options().access_mode(FILE_WRITE_ATTRIBUTES).open(path);
                let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
            }
            (together.len() <= TOGETHER).then(|| together.into_values().cloned().collect())
        })
    }

    /// Whether it is there with exactly the files that it was unpacked to. That takes a moment, so it happens once.
    fn is_whole(&self, wheel: &Wheel, halt: &Halt) -> bool {
        let home = self.home_of(wheel);
        if !home.join("about.json").is_file() {
            return false;
        }
        let place = wheel.place();
        if lock(&self.checked).contains(&place) {
            return true;
        }
        let compare = || {
            let about: About = read_json(&home.join("about.json"))?;
            let listed = Checked::open(&home.join("files.txt"), &digest(&about.list)?).ok()?.text().ok()?;
            let found = list(&home.join("files"), "", &|| halt.is_over()).ok()?;
            (about.wheel == *wheel && found == read_list(&listed)?).then_some(())
        };
        let is_whole = compare().is_some();
        if is_whole {
            lock(&self.checked).insert(place);
        }
        is_whole
    }

    /// Whether nothing has to be downloaded for these, unless somebody has changed them. Looking into them would take too long
    /// for somebody who waits.
    pub fn has(&self, wanted: &[Requirement]) -> bool {
        let is_here = |wheel: &Wheel| self.home_of(wheel).join("about.json").is_file();
        self.known(wanted).is_some_and(|wheels| wheels.iter().all(is_here))
    }

    /// The names that nobody but the user may say to the index. Asking whether there is such a package gives the name away
    /// already, and whoever has made it up can have taken it from the conversation, on purpose or not. That a name is in there does
    /// not help either: a private word can be. So what counts is only what everybody uses, and what was looked up before because
    /// somebody has allowed that.
    pub fn unfamiliar(&self, wanted: &[Requirement]) -> Vec<String> {
        // For these nobody has to be asked, neither the index nor the user.
        if wanted.is_empty() || self.known(wanted).is_some() {
            return Vec::new();
        }
        let names = self.familiar();
        wanted.iter().map(|one| one.name.clone()).filter(|name| !names.contains(name)).collect()
    }

    /// Every other name.
    fn familiar(&self) -> HashSet<String> {
        let choices = self.choices();
        let mut names: HashSet<String> =
            choices.iter().flat_map(|(_, choice)| choice.wheels.iter().map(|wheel| wheel.name.clone())).collect();
        let known = fs::read_to_string(&self.install.known).unwrap_or_default();
        names.extend(known.lines().map(str::to_owned));
        names
    }

    /// What would have to come for these, as far as that is known without asking anybody. Nothing if all of it is here. `is_all` is for
    /// somebody who cannot use what is here, because it was changed.
    pub fn plan(&self, wanted: &[Requirement], is_all: bool) -> Option<Plan> {
        if wanted.is_empty() || !is_all && self.has(wanted) {
            return None;
        }
        if let Some(wheels) = self.known(wanted) {
            let is_here = |wheel: &&Wheel| self.home_of(wheel).join("about.json").is_file();
            let missing = wheels.iter().filter(|wheel| is_all || !is_here(wheel));
            return Some(Plan::new(missing.map(|wheel| self.component(wheel, Size::Unknown)).collect()));
        }
        let here: Vec<Wheel> = self.all().into_iter().map(|(_, about)| about.wheel).collect();
        let familiar = self.familiar();
        let one = |name: &str| {
            let (own, usual) = (wanted.iter().find(|one| one.name == name), usually(name));
            Missing {
                kind: Kind::Package,
                name: name.to_owned(),
                version: own.and_then(Requirement::exactly),
                from: FROM,
                is_familiar: familiar.contains(name) || is_common(name),
                download: usual.map_or(Size::Unknown, |one| one.download()),
                disk: usual.map_or(Size::Unknown, |one| one.disk()),
            }
        };
        let is_here = |name: &str| {
            let fits = |wheel: &Wheel| match wanted.iter().find(|one| one.name == name) {
                Some(one) => one.is_met_by(&wheel.version),
                None => true,
            };
            here.iter().any(|wheel| wheel.name == name && fits(wheel))
        };
        let names = with_needs(wanted.iter().map(|one| &*one.name));
        let mut missing: Vec<_> = names.iter().filter(|name| is_all || !is_here(name)).map(|name| one(name)).collect();
        if missing.is_empty() {
            // Each of them is here, but nobody knows yet whether they go together.
            missing = wanted.iter().map(|want| one(&want.name)).collect();
        }
        Some(Plan::new(missing))
    }

    /// The same once it is known which file it is.
    fn component(&self, wheel: &Wheel, download: Size) -> Missing {
        let usual = usually(&wheel.name);
        let disk = match (download, usual) {
            // It can have become larger than it was.
            (Size::Exactly(bytes), Some(usual)) => Size::About(usual.unpacked().max(bytes.saturating_mul(GROWS - 1))),
            (Size::Exactly(bytes), None) => Size::About(bytes.saturating_mul(GROWS)),
            (_, usual) => usual.map_or(Size::Unknown, |usual| usual.disk()),
        };
        Missing {
            kind: Kind::Package,
            name: wheel.name.clone(),
            version: Some(wheel.version.clone()),
            from: FROM,
            is_familiar: is_common(&wheel.name) || self.familiar().contains(&wheel.name),
            download: match (download, usual) {
                (Size::Unknown, Some(usual)) => usual.download(),
                _ => download,
            },
            disk,
        }
    }

    /// Whether all of this may come by itself for this question, as far as anybody can tell.
    pub fn is_common(&self, question: &str, plan: &Plan) -> bool {
        let [most, kept, left] = COMMON;
        let (Some(download), Some(disk)) = (plan.download(), plan.disk()) else { return false };
        let there: u64 =
            self.all().iter().filter(|(_, about)| is_common(&about.wheel.name)).map(|(_, about)| about.unpacked).sum();
        let room = lemma_exec::place::free(self.root.parent().unwrap_or(&self.root)).unwrap_or(0);
        plan.components.iter().all(|one| one.kind == Kind::Package && is_common(&one.name))
            && self.taken(question).saturating_add(download) <= most
            && there.saturating_add(disk) <= kept
            && room >= left.max(self.index().free).saturating_add(download).saturating_add(disk)
    }

    /// How much has come by itself for each question, the latest at the end.
    fn questions(&self) -> Vec<(String, u64)> {
        read_json(&self.at("questions.json")).unwrap_or_default()
    }

    fn taken(&self, question: &str) -> u64 {
        self.questions().iter().find(|(one, _)| one == question).map_or(0, |(_, bytes)| *bytes)
    }

    /// Takes note of what was downloaded. Whoever does that has the lock of everybody who gets something.
    fn take(&self, question: &str, bytes: u64) -> io::Result<()> {
        let mut all = self.questions();
        let before = all.iter().position(|(one, _)| one == question).map_or(0, |at| all.remove(at).1);
        all.push((question.to_owned(), before.saturating_add(bytes)));
        all.drain(..all.len().saturating_sub(QUESTIONS));
        let new = self.at("new").join("questions.json");
        fs::write(&new, serde_json::to_vec(&all).unwrap_or_default())?;
        rename(&new, &self.at("questions.json"))
    }

    /// Looks at what would come before any of it does: whether somebody has agreed to it, and whether there is room.
    fn looks(&self, leave: &Leave, missing: &[&Wheel], client: &Client, halt: &Halt) -> Result<(), Trouble> {
        if !leave.is_bound() || missing.is_empty() {
            return Ok(());
        }
        let length = |wheel: &Wheel| match fetch::length(client, &wheel.url, halt) {
            Ok(Some(bytes)) => Ok(Size::Exactly(bytes)),
            Ok(None) => Ok(Size::Unknown),
            // Whoever gets it finds out what is wrong, and says it in other words.
            Err(Miss::Gone | Miss::Offline | Miss::Slow) => Ok(Size::Unknown),
            Err(miss) => Err(fetch::trouble(miss, ["packages_offline"; 5])),
        };
        let mut real = Vec::new();
        for some in missing.chunks(8) {
            let sizes = std::thread::scope(|scope| {
                let asked: Vec<_> = some.iter().map(|wheel| scope.spawn(|| length(wheel))).collect();
                let sizes = asked.into_iter().map(|one| one.join().unwrap_or(Ok(Size::Unknown)));
                sizes.collect::<Result<Vec<_>, _>>()
            })?;
            real.extend(some.iter().zip(sizes).map(|(wheel, size)| self.component(wheel, size)));
        }
        let plan = Plan::new(real);
        let is_fine = match leave {
            Leave::Any => true,
            Leave::Most(most) => {
                if plan.most_download > *most {
                    return Err(Trouble::new("too_large").with(format!("It takes up to {} bytes.", plan.most_download)));
                }
                true
            }
            Leave::Plan(agreed) => agreed.covers(&plan.components),
            Leave::Common(question) => self.is_common(question, &plan),
        };
        if !is_fine {
            return Err(Trouble::beyond(plan));
        }
        let needed = plan.most_download.saturating_add(plan.disk().unwrap_or(0));
        let room = lemma_exec::place::free(&self.root).unwrap_or(0);
        if room < self.index().free.saturating_add(needed) {
            return Err(Trouble::new("disk_low").with(format!(
                "It needs {}, and {} are free.",
                super::size(needed),
                super::size(room)
            )));
        }
        Ok(())
    }

    /// Finds these packages, or gets them as far as somebody has given leave to that.
    pub fn prepare(
        &self,
        wanted: &[Requirement],
        leave: &Leave,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<Ready, Trouble> {
        let locks = self.at("locks");
        fs::create_dir_all(&locks).map_err(storage)?;
        let mut got = (0, 0);
        // Somebody can remove them between the look and the use.
        for _ in 0..TRIES {
            {
                let held = wait(halt, || Lock::shared(&locks, "use"))?;
                if let Some(wheels) =
                    self.known(wanted).filter(|wheels| wheels.iter().all(|one| self.is_whole(one, halt)))
                {
                    let folders = wheels.iter().map(|wheel| real(&self.home_of(wheel).join("files")));
                    let folders = folders.collect::<io::Result<_>>().map_err(storage)?;
                    return Ok(Ready { wheels, folders, got, _held: held });
                }
            }
            halt.check()?;
            self.get(wanted, leave, halt, tell, &mut got)?;
        }
        Err(Trouble::new("storage"))
    }

    /// Chooses and downloads what is missing. Only one Lemma does that at a time.
    fn get(
        &self,
        wanted: &[Requirement],
        leave: &Leave,
        halt: &Halt,
        tell: Tell<'_>,
        got: &mut (usize, u64),
    ) -> Result<(), Trouble> {
        if !halt.may_fetch() {
            return Err(Trouble::new("acquire_denied"));
        }
        self.install.whole().map_err(Trouble::new)?;
        let (locks, new) = (self.at("locks"), self.at("new"));
        let _lock = match Lock::new(&locks, "get") {
            Ok(lock) => lock,
            Err(_) => {
                tell(Step::Waiting);
                wait(halt, || Lock::new(&locks, "get"))?
            }
        };
        // Whoever has left something here is gone. None of it may get into what comes now.
        remove(&new);
        fs::create_dir(&new).map_err(storage)?;
        let done = self.get_into(&new, wanted, leave, halt, tell, got);
        remove(&new);
        done
    }

    fn get_into(
        &self,
        new: &Path,
        wanted: &[Requirement],
        leave: &Leave,
        halt: &Halt,
        tell: Tell<'_>,
        got: &mut (usize, u64),
    ) -> Result<(), Trouble> {
        for folder in ["wheels", "choices"] {
            fs::create_dir_all(self.at(folder)).map_err(storage)?;
        }
        let client = Client::direct(!self.index().is_local);
        let known = self.known(wanted);
        let is_new = known.is_none();
        let wheels = match known {
            Some(wheels) => wheels,
            None => {
                tell(Step::Choosing(FROM));
                self.choose(wanted, &client, halt)?
            }
        };
        // Somebody else can have got some meanwhile, or they belong to another choice as well.
        let missing: Vec<_> = wheels.iter().filter(|wheel| !self.is_whole(wheel, halt)).collect();
        self.looks(leave, &missing, &client, halt)?;
        let (most, room) = match leave {
            Leave::Any => (DOWNLOAD, UNPACKED),
            Leave::Common(question) => (COMMON[0].saturating_sub(self.taken(question)), COMMON[1]),
            Leave::Most(most) => (*most, UNPACKED),
            Leave::Plan(plan) => (plan.most_download, plan.most_disk),
        };
        let most = got.1.saturating_add(most).min(DOWNLOAD);
        // What is left of that after what was taken by now.
        let taken = &AtomicU64::new(UNPACKED.saturating_sub(room));
        std::thread::scope(|scope| {
            // One is downloaded while others are unpacked. What is complete stays, whatever becomes of the rest.
            let mut unpacked = VecDeque::new();
            for (index, wheel) in missing.into_iter().enumerate() {
                let work = new.join(index.to_string());
                let bytes = self.fetch(wheel, &work, &client, halt, tell, most.saturating_sub(got.1));
                let bytes = bytes.map_err(|trouble| match trouble.code {
                    "packages_large" if most < DOWNLOAD => {
                        trouble.with(format!("With `{}` it is more than was agreed to.", wheel.name))
                    }
                    _ => trouble,
                })?;
                *got = (got.0 + 1, got.1 + bytes);
                if let Leave::Common(question) = leave {
                    self.take(question, bytes).map_err(storage)?;
                }
                unpacked.push_back(scope.spawn(move || self.place(wheel, &work, bytes, taken, halt)));
                if unpacked.len() == AT_ONCE {
                    join(unpacked.pop_front())?;
                }
            }
            tell(Step::Unpacking);
            unpacked.into_iter().try_for_each(|thread| join(Some(thread)))
        })?;
        if is_new {
            let asked = asked(wanted);
            let name = format!("{}.json", &hex(&sum(&mut asked.join("\n").as_bytes()).map_err(storage)?)[..16]);
            let turn = self.choices().last().map_or(0, |(_, last)| last.turn) + 1;
            let choice = Choice { python: PYTHON.into(), asked, wheels: wheels.clone(), turn };
            let file = new.join(&name);
            fs::write(&file, serde_json::to_vec_pretty(&choice).unwrap_or_default()).map_err(storage)?;
            rename(&file, &self.at("choices").join(name)).map_err(storage)?;
        }
        self.make_room(&wheels);
        Ok(())
    }

    /// Lets pip choose. It gets the names and nothing else.
    fn choose(&self, wanted: &[Requirement], client: &Client, halt: &Halt) -> Result<Vec<Wheel>, Trouble> {
        let work = self.at("new").join("choose");
        fs::create_dir_all(&work).map_err(storage)?;
        let text = |path: &Path| path.to_str().map(str::to_owned).ok_or_else(|| Trouble::new("storage"));
        let (own, runtime) = (text(&work)?, real(&self.install.runtime).map_err(storage)?);
        let report = work.join("report.json");
        let mut words = ["-I", "-S", "-B", "-X", "utf8", "-c", CHOOSE].map(str::to_owned).to_vec();
        words.push(text(&runtime.join("pip.whl"))?);
        words.push(self.index().files.clone());
        words.extend(
            [
                "install",
                "--isolated",
                "--dry-run",
                "--ignore-installed",
                "--only-binary=:all:",
                "--no-input",
                "--no-cache-dir",
                "--disable-pip-version-check",
                "--no-color",
                "--progress-bar=off",
                "--retries=1",
                "--timeout=15",
                "--quiet",
                "--index-url",
                &self.index().names,
                "--report",
            ]
            .map(str::to_owned),
        );
        words.push(text(&report)?);
        words.extend(wanted.iter().map(ToString::to_string));
        // None of the user's: no configuration, no other index, no password of a proxy.
        let mut variables = vec![("SYSTEMROOT", system()), ("PIP_CONFIG_FILE", "nul".into()), ("NO_PROXY", "*".into())];
        // What a package needs can depend on this. Programs are told the same.
        variables.push(("PROCESSOR_ARCHITECTURE", "AMD64".into()));
        variables.extend(["TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA"].map(|name| (name, own.clone())));
        let latest = Instant::now() + PATIENCE[0];
        let is_over = || halt.is_over() || Instant::now() >= latest;
        let told = consult(&runtime.join("python.exe"), &words, &variables, &is_over).map_err(storage)?;
        halt.check()?;
        let (code, said) = told.ok_or_else(|| Trouble::new("packages_slow"))?;
        if code != 0 {
            // What it says goes to the model, which is told where nothing is on this computer.
            let mut said = String::from_utf8_lossy(&said).into_owned();
            for folder in [own.clone(), text(&runtime)?] {
                said = said.replace(&folder.replace('\\', "\\\\"), "").replace(&folder, "");
            }
            return Err(self.why_not(wanted, &said, client, halt));
        }
        #[derive(Deserialize)]
        struct Report {
            install: Vec<Value>,
        }
        let odd = || Trouble::new("packages_unfit");
        let report = read(&report, 64 << 20).ok().and_then(|text| serde_json::from_slice::<Report>(&text).ok());
        let mut wheels = Vec::new();
        for item in report.ok_or_else(odd)?.install {
            let text = |at: &str| item.pointer(at).and_then(Value::as_str).unwrap_or_default().to_owned();
            let name = Requirement::read(&text("/metadata/name")).map(|own| own.name).unwrap_or_default();
            let (version, url) = (text("/metadata/version"), text("/download_info/url"));
            let needs = item.pointer("/metadata/requires_dist").and_then(Value::as_array).into_iter().flatten();
            let needs = needs.filter_map(|line| Requirement::leading(line.as_str()?)).collect();
            let sha256 = text("/download_info/archive_info/hashes/sha256");
            let wheel = Wheel { name, version, url, sha256, needs };
            if item["is_direct"] != false || !wheel.is_sound(self.index()) {
                return Err(odd().with(format!("`{}` does not come from the index.", wheel.name)));
            }
            wheels.push(wheel);
        }
        wheels.sort_by(|one, other| one.name.cmp(&other.name));
        let is_complete = wanted.iter().all(|one| wheels.iter().any(|wheel| wheel.name == one.name));
        match wheels.len() {
            0 => Err(odd()),
            count if count > TOGETHER => Err(Trouble::new("packages_large").with(format!("{count} belong together."))),
            _ if is_complete => Ok(wheels),
            _ => Err(odd()),
        }
    }

    /// pip says the same if there is no network, no such package and no version that fits. So this looks.
    fn why_not(&self, wanted: &[Requirement], said: &str, client: &Client, halt: &Halt) -> Trouble {
        for one in wanted {
            let url = format!("{}{}/", self.index().names, one.name);
            let latest = Some(Instant::now() + Duration::from_secs(20));
            let request = Request { url: &url, bearer: None, headers: &[], body: None };
            match client.send(request, halt.sooner(latest), &halt.cancel) {
                Ok(response) if response.status == 404 => {
                    return Trouble::new("packages_unknown").with(format!(
                        "There is no `{}`. A package can have another name than what is imported: `sklearn` is in \
                            `scikit-learn`.",
                        one.name
                    ));
                }
                Ok(response) if response.status == 200 => {}
                _ if halt.is_over() => return Trouble::new("stopped"),
                _ => return self.offline(),
            }
        }
        // What is left are its words about versions. Those of the index are in there too, so they are data.
        let is_plain = |line: &&str| !line.trim().is_empty() && !line.contains("://");
        // An error of pip itself is a page of its source, and the last line says what it was.
        let first = match said.contains("Traceback (most recent call last)") {
            true => said.lines().filter(is_plain).count().saturating_sub(1),
            false => 0,
        };
        let lines = said.lines().filter(is_plain).skip(first).take(12);
        let words = lines.map(|line| line.trim_start_matches("ERROR: ")).collect::<Vec<_>>().join("\n");
        let words = &words[..words.floor_char_boundary(1_500)];
        let is_about_versions = ["No matching distribution", "not find a version", "onflict", "Invalid requirement"];
        let code = match is_about_versions.iter().any(|about| said.contains(about)) {
            true => "packages_unfit",
            false => "packages_failed",
        };
        Trouble::new(code).quoting(words)
    }

    fn offline(&self) -> Trouble {
        // One that nobody has chosen yet cannot be used either.
        let choices = self.choices();
        let chosen = choices.iter().flat_map(|(_, choice)| &choice.wheels);
        let here: BTreeSet<String> = chosen
            .filter(|wheel| self.home_of(wheel).join("about.json").is_file())
            .map(|wheel| format!("{} {}", wheel.name, wheel.version))
            .collect();
        let here = here.into_iter().collect::<Vec<_>>().join(", ");
        Trouble::new("packages_offline").with(match &*here {
            "" => "No package is here, so only the standard library is left.".to_owned(),
            here => format!("These are here: {here}."),
        })
    }

    /// Downloads one package into this folder, if need be more than once. Returns its size.
    fn fetch(
        &self,
        wheel: &Wheel,
        work: &Path,
        client: &Client,
        halt: &Halt,
        tell: Tell<'_>,
        most: u64,
    ) -> Result<u64, Trouble> {
        fs::create_dir_all(work.join("in")).map_err(storage)?;
        let file = work.join("in").join(wheel.file());
        let (name, title) = (&wheel.name, format!("{} {}", wheel.name, wheel.version));
        // Unpacked and compiled, most packages are four times as large.
        let want =
            Want { url: &wheel.url, onward: &[], most, sha256: Some(&wheel.sha256), free: self.index().free, times: 5 };
        let step = |done, all| tell(Step::Getting { name: title.clone(), from: FROM, done, all });
        fetch::fetch(client, &want, &file, halt, &step).map_err(|miss| {
            const CODES: [&str; 5] =
                ["packages_offline", "packages_slow", "packages_gone", "packages_large", "packages_damaged"];
            let trouble = fetch::trouble(miss, CODES);
            match miss {
                Miss::Offline => self.offline(),
                Miss::Gone => trouble
                    .with(format!("It is {title}. `lemma packages remove {name}` lets Lemma choose another version.")),
                Miss::Large => trouble.with(format!("With `{name}` it is more than {} MB.", DOWNLOAD >> 20)),
                Miss::Damaged => trouble.with(format!("It is `{name}`.")),
                _ => trouble,
            }
        })
    }

    /// Unpacks what was downloaded and gives it its place.
    fn place(&self, wheel: &Wheel, work: &Path, bytes: u64, taken: &AtomicU64, halt: &Halt) -> Result<(), Trouble> {
        let (input, files, scratch) = (work.join("in"), work.join("files"), work.join("work"));
        for folder in [&files, &scratch] {
            fs::create_dir_all(folder).map_err(storage)?;
        }
        let too_large = || Trouble::new("packages_large").with(format!("`{}` is, once unpacked.", wheel.name));
        let left = UNPACKED.saturating_sub(taken.load(Relaxed));
        self.unpack(wheel, [&input, &files, &scratch], left, halt).map_err(|trouble| match trouble.code {
            "packages_large" => too_large(),
            _ => trouble,
        })?;
        remove(&input);
        remove(&scratch);
        // From here on nobody else has anything to do with them.
        let unpacked = || Trouble::new("packages_unpacked").with(format!("It is `{}`.", wheel.name));
        let found = list(&files, "", &|| halt.is_over());
        halt.check()?;
        let found = found.map_err(|_| unpacked())?;
        let text = write_list(&found);
        fs::write(work.join("files.txt"), &text).map_err(storage)?;
        let list = hex(&sum(&mut text.as_bytes()).map_err(storage)?);
        let unpacked = found.values().map(|(_, size)| size).sum();
        // Others are unpacked at the same time, and none of them knew of this.
        if taken.fetch_add(unpacked, Relaxed) + unpacked > UNPACKED {
            return Err(too_large());
        }
        let about = About { wheel: wheel.clone(), bytes, unpacked, list };
        fs::write(work.join("about.json"), serde_json::to_vec_pretty(&about).unwrap_or_default()).map_err(storage)?;
        let home = self.home_of(wheel);
        if home.exists() {
            // It is damaged. Nobody may be using it now.
            let _alone = wait(halt, || Lock::new(&self.at("locks"), "use"))?;
            self.throw_away(&home).map_err(storage)?;
        }
        rename(work, &home).map_err(storage)?;
        // It is what was listed a moment ago.
        lock(&self.checked).insert(wheel.place());
        Ok(())
    }

    /// Has the sandbox unpack it. Whatever is wrong with the file, it stays in there.
    fn unpack(
        &self,
        wheel: &Wheel,
        [input, files, scratch]: [&Path; 3],
        disk: u64,
        halt: &Halt,
    ) -> Result<(), Trouble> {
        let find = |path: &Path| real(path).map_err(storage);
        fs::write(input.join("unpack.py"), UNPACK).map_err(storage)?;
        let (runtime, input, files, scratch) =
            (find(&self.install.runtime)?, find(input)?, find(files)?, find(scratch)?);
        let words = ["-I", "-B", "-X", "utf8"].map(str::to_owned).into_iter();
        let paths = [input.join("unpack.py"), input.join(wheel.file()), files.clone()];
        let limits = Limits {
            wall_ms: 600_000,
            cpu_ms: 1_800_000,
            memory: MEMORY,
            processes: PROCESSES,
            output: 64 << 10,
            disk,
            files: 50_000,
        };
        let errand = Errand {
            id: "package",
            program: &runtime.join("python.exe"),
            words: words.chain(paths.iter().map(|path| path.to_string_lossy().into_owned())).collect(),
            readable: vec![&runtime, &input],
            writable: vec![&scratch, &files],
            limits,
        };
        let ran = sandbox::carry(&self.install, errand, halt, Exits::default()).map_err(storage)?;
        if !ran.is_clean {
            return Err(Trouble::new("cleanup"));
        }
        halt.check()?;
        Err(match ran.status {
            Status::Exited if ran.code == Some(0) => return Ok(()),
            Status::Refused => Trouble::new(ran.why.unwrap_or("sandbox_failed")),
            Status::DiskLimit if ran.why == Some("disk_low") => Trouble::new("disk_low"),
            Status::DiskLimit => Trouble::new("packages_large"),
            _ => Trouble::new("packages_unpacked").with(format!("It is `{}`.", wheel.name)),
        })
    }

    /// Takes away a package as a whole or not at all, so nobody ever finds a part of one.
    fn throw_away(&self, home: &Path) -> io::Result<()> {
        let gone = self.at("new").join("gone");
        remove(&gone);
        fs::create_dir_all(self.at("new"))?;
        rename(home, &gone)?;
        if let Some(place) = home.file_name().and_then(|name| name.to_str()) {
            lock(&self.checked).remove(place);
        }
        remove(&gone);
        Ok(())
    }

    /// What is on the shelf, with the folder of each.
    fn all(&self) -> Vec<(PathBuf, About)> {
        let entries = fs::read_dir(self.at("wheels")).into_iter().flatten().flatten();
        let mut all: Vec<_> = entries
            .filter_map(|entry| Some((entry.path(), read_json::<About>(&entry.path().join("about.json"))?)))
            .collect();
        all.sort_by(|one, other| one.0.cmp(&other.0));
        all
    }

    pub fn kept(&self) -> Vec<Kept> {
        let kept = |(_, about): (_, About)| Kept {
            name: about.wheel.name,
            version: about.wheel.version,
            bytes: about.unpacked,
        };
        self.all().into_iter().map(kept).collect()
    }

    /// Whether a program has any of them right now. Then nobody can remove one.
    pub fn is_used(&self) -> bool {
        self.root.is_dir() && Lock::new(&self.at("locks"), "use").is_err()
    }

    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// Lets go of what was not used for the longest time, once there is too much. If somebody is using packages right now, that
    /// waits until the next time.
    fn make_room(&self, needed: &[Wheel]) {
        let size = |all: &[(PathBuf, About)]| all.iter().map(|(_, about)| about.unpacked).sum::<u64>();
        if size(&self.all()) <= KEPT {
            return;
        }
        let Ok(_alone) = Lock::new(&self.at("locks"), "use") else { return };
        let _ = self.sweep();
        let (mut choices, mut at) = (self.choices(), 0);
        choices.sort_by_key(|(path, _)| fs::metadata(path).and_then(|about| about.modified()).ok());
        while at < choices.len() && size(&self.all()) > KEPT {
            let has = |other: usize, wheel| other != at && choices[other].1.wheels.contains(wheel);
            if needed.iter().all(|wheel| (0..choices.len()).any(|other| has(other, wheel))) {
                let _ = fs::remove_file(choices.remove(at).0);
                let _ = self.sweep();
            } else {
                at += 1;
            }
        }
    }

    /// Removes the packages that belong to no choice, as far as Windows lets it. Nobody may be using any.
    fn sweep(&self) -> io::Result<()> {
        let used: HashSet<String> =
            self.choices().iter().flat_map(|(_, choice)| choice.wheels.iter().map(Wheel::place)).collect();
        let mut done = Ok(());
        for entry in fs::read_dir(self.at("wheels")).into_iter().flatten().flatten() {
            if !used.contains(&*entry.file_name().to_string_lossy()) {
                done = done.and(self.throw_away(&entry.path()));
            }
        }
        done
    }

    /// Removes these packages and what was chosen together with them, or everything. Whoever wants them again gets the versions
    /// of that day. Returns whether there was any, or nothing if another Lemma is using them.
    pub fn remove(&self, names: Option<&[Requirement]>) -> io::Result<Option<bool>> {
        if !self.root.is_dir() {
            return Ok(Some(false));
        }
        let locks = self.at("locks");
        let (Ok(_get), Ok(_alone)) = (Lock::new(&locks, "get"), Lock::new(&locks, "use")) else { return Ok(None) };
        let is_named = |wheel: &Wheel| names.is_none_or(|names| names.iter().any(|name| wheel.name == name.name));
        let mut was_there = self.all().iter().any(|(_, about)| is_named(&about.wheel));
        for entry in fs::read_dir(self.at("choices")).into_iter().flatten().flatten() {
            let choice = read_json::<Choice>(&entry.path());
            let is_meant = choice.as_ref().is_some_and(|choice| choice.wheels.iter().any(is_named));
            was_there |= is_meant;
            // Nobody can use one that cannot be read.
            if is_meant || choice.is_none() || names.is_none() {
                fs::remove_file(entry.path())?;
            }
        }
        let done = self.sweep();
        remove(&self.at("new"));
        done?;
        Ok(Some(was_there))
    }
}

fn join(thread: Option<ScopedJoinHandle<'_, Result<(), Trouble>>>) -> Result<(), Trouble> {
    thread.map_or(Ok(()), |thread| thread.join().unwrap_or_else(|_| Err(Trouble::new("packages_unpacked"))))
}

#[cfg(test)]
mod tests {
    use lemma_exec::supervise::Helper;

    use super::*;

    const NAMES: &str = "https://index.example/files/";

    fn wheel(name: &str, version: &str) -> Wheel {
        let url = format!("{NAMES}{name}-{version}-py3-none-any.whl");
        let sha256 = hex(&sum(&mut format!("{name} {version}").as_bytes()).unwrap());
        Wheel { name: name.into(), version: version.into(), url, sha256, needs: Vec::new() }
    }

    struct Scratch(Shelf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("lemma-shelf-{name}-{}", std::process::id()));
            remove(&home);
            let helper = Helper { path: home.join("none"), hash: [0; 32] };
            let mut install = Install::new(helper, home.join("none"), [0; 32]);
            install.index = Index { names: String::new(), files: NAMES.into(), is_local: true, free: 0 };
            let shelf = Shelf::new(Arc::new(install), &home);
            for folder in ["choices", "wheels", "locks"] {
                fs::create_dir_all(shelf.at(folder)).unwrap();
            }
            Self(shelf)
        }

        fn choose(&self, file: &str, asked: &[&str], wheels: &[Wheel], turn: u64) {
            let asked = asked.iter().map(|one| (*one).to_owned()).collect();
            let choice = Choice { python: PYTHON.into(), asked, wheels: wheels.to_vec(), turn };
            fs::write(self.0.at("choices").join(file), serde_json::to_vec(&choice).unwrap()).unwrap();
        }

        /// It says that it is so large.
        fn put(&self, wheel: &Wheel, unpacked: u64) {
            let home = self.0.home_of(wheel);
            fs::create_dir_all(home.join("files")).unwrap();
            let about = About { wheel: wheel.clone(), bytes: 1, unpacked, list: String::new() };
            fs::write(home.join("about.json"), serde_json::to_vec(&about).unwrap()).unwrap();
        }

        fn names(&self) -> Vec<String> {
            self.0.kept().into_iter().map(|kept| kept.name).collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            remove(self.0.root.parent().unwrap());
        }
    }

    fn wants(names: &[&str]) -> Vec<Requirement> {
        names.iter().map(|name| Requirement::read(name).unwrap()).collect()
    }

    /// What comes without a question is counted for each question, in every process, and it never fills the disk.
    #[test]
    fn what_everybody_uses_comes_by_itself_only_in_small_amounts() {
        let scratch = Scratch::new("common");
        let shelf = &scratch.0;
        let plan = |names: &[&str]| shelf.plan(&wants(names), false).unwrap();
        let is_common = |question: &str, names: &[&str]| shelf.is_common(question, &plan(names));
        assert!(is_common("r1", &["scipy"]) && is_common("r1", &["matplotlib", "pandas", "sympy"]));
        // Familiar and common are two things, and a wish for a version changes nothing.
        assert!(is_common("r1", &["numpy==2.6.0"]));
        for other in ["networkx", "scikit-learn", "nobody-knows"] {
            assert!(!is_common("r1", &[other]) && !is_common("r1", &["numpy", other]), "{other}");
        }
        fs::create_dir_all(shelf.at("new")).unwrap();
        shelf.take("r1", 60_000_000).unwrap();
        shelf.take("r1", 50_000_000).unwrap();
        assert_eq!((shelf.taken("r1"), shelf.taken("r2")), (110_000_000, 0));
        assert!(!is_common("r1", &["scipy"]) && is_common("r1", &["sympy"]) && is_common("r2", &["scipy"]));
        // Another process reads the same.
        let other = Shelf::new(shelf.install.clone(), shelf.root.parent().unwrap());
        assert!(!other.is_common("r1", &plan(&["scipy"])));
        // What was unpacked before counts as well, and only what comes by itself.
        scratch.put(&wheel("networkx", "3.6"), 5_000_000_000);
        assert!(is_common("r2", &["scipy"]));
        scratch.put(&wheel("pandas", "3.1"), 900_000_000);
        assert!(!is_common("r2", &["scipy"]) && is_common("r2", &["mpmath"]));
        // And so does the room that has to stay free.
        let mut install = Install::new(shelf.install.helper.clone(), shelf.install.runtime.clone(), [0; 32]);
        install.index = Index { free: u64::MAX / 2, ..shelf.index().clone() };
        let other = Shelf::new(Arc::new(install), shelf.root.parent().unwrap());
        assert!(!other.is_common("r2", &plan(&["mpmath"])));
    }

    /// Two Lemmas, or two of these, read and write the same file at the same moment.
    #[test]
    fn whoever_looks_at_the_same_time_gets_the_same_versions() {
        let scratch = Scratch::new("same");
        scratch.choose("b.json", &["base"], &[wheel("base", "1.5")], 1);
        scratch.choose("a.json", &["base>1.5"], &[wheel("base", "1.6")], 2);
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    for _ in 0..150 {
                        let known = scratch.0.known(&wants(&["base"])).unwrap();
                        assert_eq!(known, [wheel("base", "1.5")]);
                    }
                });
            }
        });
    }

    #[test]
    fn what_was_chosen_first_counts_whatever_the_dates_of_the_files_say() {
        let scratch = Scratch::new("first");
        scratch.choose("a.json", &["base>1.5"], &[wheel("base", "1.6")], 8);
        scratch.choose("b.json", &["tool"], &[wheel("base", "1.5"), wheel("tool", "1")], 7);
        let version = || scratch.0.known(&wants(&["base"])).unwrap()[0].version.clone();
        assert_eq!(version(), "1.5");
        fs::remove_file(scratch.0.at("choices").join("b.json")).unwrap();
        assert_eq!(version(), "1.6");
        scratch.choose("b.json", &["tool"], &[wheel("base", "1.7"), wheel("tool", "1")], 9);
        assert_eq!(version(), "1.6");
        // A record without what it is about is none.
        scratch.choose("c.json", &["other"], &[wheel("base", "1.5")], 1);
        assert!(scratch.0.known(&wants(&["other"])).is_none() && version() == "1.6");
    }

    #[test]
    fn what_nobody_has_used_for_the_longest_time_makes_room() {
        let scratch = Scratch::new("room");
        let all = ["old", "used", "shared", "new", "orphan"].map(|name| wheel(name, "1"));
        let [old, used, shared, new, orphan] = &all;
        all.iter().for_each(|one| scratch.put(one, 1 << 30));
        scratch.choose("1.json", &["old"], &[old.clone(), shared.clone()], 1);
        scratch.choose("2.json", &["used"], std::slice::from_ref(used), 2);
        scratch.choose("3.json", &["new"], &[new.clone(), shared.clone()], 3);
        for (file, days) in [("1.json", 9), ("2.json", 5), ("3.json", 0)] {
            let at = SystemTime::now() - Duration::from_secs(days * 86_400);
            File::options().write(true).open(scratch.0.at("choices").join(file)).unwrap().set_modified(at).unwrap();
        }
        // Not more than it may be, so nothing goes, not even what belongs to nothing.
        scratch.0.make_room(&[]);
        assert_eq!(scratch.names().len(), 5);
        scratch.put(used, 3 << 30);
        let held = Lock::shared(&scratch.0.at("locks"), "use").unwrap();
        scratch.0.make_room(&[]);
        assert_eq!(scratch.names().len(), 5, "somebody is using them");
        drop(held);
        scratch.0.make_room(std::slice::from_ref(new));
        assert_eq!(scratch.names(), ["new", "shared", "used"]);
        scratch.put(new, 3 << 30);
        // What somebody has just asked for stays, even if it was not used for longer than the rest.
        let long_ago = SystemTime::now() - Duration::from_secs(99 * 86_400);
        let newest = File::options().write(true).open(scratch.0.at("choices").join("3.json")).unwrap();
        newest.set_modified(long_ago).unwrap();
        drop(newest);
        scratch.0.make_room(&[new.clone(), shared.clone()]);
        assert_eq!(scratch.names(), ["new", "shared"]);
        assert!(scratch.0.home_of(orphan).join("about.json").metadata().is_err());
    }

    #[test]
    fn what_nobody_has_chosen_is_not_offered_and_can_be_removed() {
        let scratch = Scratch::new("orphan");
        scratch.put(&wheel("orphan", "1"), 5);
        assert!(scratch.0.offline().more.starts_with("No package is here"), "{}", scratch.0.offline().more);
        assert_eq!(scratch.0.remove(Some(&wants(&["nothing"]))).unwrap(), Some(false));
        scratch.put(&wheel("orphan", "1"), 5);
        assert_eq!(scratch.0.remove(Some(&wants(&["orphan"]))).unwrap(), Some(true));
        assert!(scratch.names().is_empty());
    }
}
