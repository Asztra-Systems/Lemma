//! Public C and C++ libraries that programs can use: which there are, what belongs together, and how they get here.
//!
//! They come from MSYS2, where some thousand of them are built for Windows with one and the same compiler. One signed list says
//! what each file is and what else a library needs, so nothing of anybody else has to run to choose what belongs together. Lemma
//! checks the signature and the hashes, the sandbox reads the list and unpacks the files, and the rest is looking up names.
//!
//! What a model says is a name and maybe a version ([`Requirement`]). The name is looked up here and goes nowhere, unless there
//! is a library that is called like this and is not here yet.
//!
//! A list stays as it is, and the oldest one that knows an answer counts. So the same names go on to mean the same files, and
//! somebody else can find out later which these were.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA512, UnparsedPublicKey};
use lemma_exec::Limits;
use lemma_exec::place::{Checked, Lock, real, remove, sum};
use lemma_exec::supervise::Exits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::depot::{Depot, Held, Kept, Making, Part, Piece, Tell, read_json, rename, storage, wait};
use super::fetch::{self, Want};
use super::plan::{Kind, Leave, Missing, Plan, Size};
use super::sandbox::{self, Errand, Install, Ran, digest, hex};
use super::{Halt, MEMORY, Requirement, Step, Trouble, cpp};
use crate::http::Client;

/// What runs in the sandbox for this.
const LIBRARY: &str = include_str!("library.py");
/// Whoever signs the lists of MSYS2: the RSA key as in RFC 8017, and what OpenPGP calls it.
const SIGNER: &str = include_str!("libraries/signer.txt");
const FINGERPRINT: [u8; 20] = [
    0x5f, 0x94, 0x4b, 0x02, 0x7f, 0x7f, 0xe2, 0x09, 0x19, 0x85, 0xaa, 0x2e, 0xfa, 0x11, 0x53, 0x1a, 0xa0, 0xaa, 0x7f,
    0x57,
];

/// How people know the place.
pub const FROM: &str = "repo.msys2.org";
const SITE: &str = "https://repo.msys2.org/mingw/ucrt64/";
const LIST: &str = "ucrt64.db";
/// How large the list and its signature may be.
const LARGEST_LIST: [u64; 2] = [32 << 20, 16 << 10];
/// Nobody looks for a newer list before that.
const FRESH: Duration = Duration::from_secs(24 * 3_600);

/// So many libraries may belong together. A plan has room for some more folders.
const TOGETHER: usize = 48;
/// So much may be downloaded for one program, and so much may that be once it is unpacked.
const DOWNLOAD: u64 = 300 << 20;
const UNPACKED: u64 = 3 << 30;
/// So much may all of them take.
const KEPT: u64 = 8 << 30;
/// From this size on, not every file is read again before the first use if there are too many of them. See
/// [`sandbox::measured`].
const VAST: u64 = 64 << 20;

/// What it takes to compile something with them. All that these need comes with them.
const COMPILER: [&str; 5] = ["gcc", "libgomp", "libquadmath", "libatomic", "winpthreads"];
const COMPILER_NAME: &str = "cpp-libraries";
/// So much does it take once it is unpacked, and about so much to download.
const COMPILER_SIZE: [u64; 2] = [300 << 20, 110_000_000];
/// The libraries that somebody may mean without having looked at the list. All others are looked up there, and nobody hears of them.
const USUAL: [&str; 16] = [
    "boost",
    "cgal",
    "eigen3",
    "fftw",
    "flint",
    "fmt",
    "glpk",
    "gmp",
    "gsl",
    "mpc",
    "mpfi",
    "mpfr",
    "nlopt",
    "ntl",
    "openblas",
    "suitesparse",
];
/// What is built together with the compiler or belongs to Windows. A library that needs one of these finds it there.
const RUNTIME: [&str; 5] =
    ["mingw-w64-gcc", "mingw-w64-crt", "mingw-w64-headers", "mingw-w64-winpthreads", "mingw-w64-binutils"];

/// One of the files of MSYS2, as its list and `library.py` say.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Package {
    pub name: String,
    base: String,
    pub version: String,
    file: String,
    sha256: String,
    bytes: u64,
    unpacked: u64,
    pub terms: String,
    needs: Vec<String>,
    /// Other names for it.
    offers: Vec<String>,
    /// What it cannot be together with.
    clashes: Vec<String>,
}

/// The name in front of a condition such as `gmp>=6.3`.
fn bare(text: &str) -> &str {
    &text[..text.find(['<', '>', '=']).unwrap_or(text.len())]
}

/// A version without what only counts how often MSYS2 has built it.
fn upstream(version: &str) -> &str {
    let version = version.split_once('~').map_or(version, |(_, version)| version);
    version.rsplit_once('-').map_or(version, |(version, _)| version)
}

/// What somebody means who writes it a little differently.
fn key(name: &str) -> String {
    let parts = name.split(['.', '_', '-']).filter(|part| !part.is_empty()).collect::<Vec<_>>();
    parts.join("-").replace('+', "p").to_ascii_lowercase()
}

impl Package {
    fn upstream(&self) -> &str {
        upstream(&self.version)
    }

    /// Nothing in here can be a path or another address.
    fn is_sound(&self) -> bool {
        let is_plain = |text: &str, most: usize| {
            (1..=most).contains(&text.len())
                && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._+~-".contains(&byte))
                && !text.starts_with(['.', '-'])
                && !text.ends_with('.')
        };
        is_plain(&self.name, 80)
            && is_plain(&self.version, 80)
            && is_plain(&self.file, 200)
            && self.file.ends_with("-any.pkg.tar.zst")
            && digest(&self.sha256).is_some()
    }

    fn meets(&self, one: &Requirement) -> bool {
        one.is_any() || one.is_met_by(self.upstream())
    }

    fn title(&self) -> String {
        format!("{} {}", self.name, self.version)
    }

    /// The same for the record of a program that has used it.
    pub fn about(&self) -> Value {
        json!([self.name, self.version, self.sha256, self.terms])
    }
}

/// One list, as it was on one day.
struct List {
    /// Where it is.
    home: PathBuf,
    /// SHA-256 of what MSYS2 has signed, and when it has done that.
    sha256: String,
    signed: u64,
    packages: Vec<Package>,
    /// Something that is on it can no longer be downloaded.
    is_outdated: bool,
}

/// What is known about a list that has its place.
#[derive(Serialize, Deserialize)]
struct About {
    database: String,
    /// When it was signed, in seconds since 1970.
    signed: u64,
    /// SHA-256 of what was made of it.
    list: String,
}

/// The day of this time, as in 2026-12-30.
pub fn day(seconds: u64) -> String {
    // Years that begin in March have the odd day at their end, and 400 of them always have the same number of days.
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (day, month, late) = (day - (153 * month + 2) / 5 + 1, (month + 2) % 12 + 1, u64::from(month > 9));
    format!("{:04}-{month:02}-{day:02}", 400 * era + year + late)
}

/// How to find something in a list.
struct Names<'a> {
    all: &'a [Package],
    at: HashMap<String, usize>,
}

impl<'a> Names<'a> {
    fn new(all: &'a [Package]) -> Self {
        let mut at = HashMap::new();
        // Whatever is called like this comes before what only says that it can stand for it.
        for (index, package) in all.iter().enumerate() {
            at.entry(key(&package.name)).or_insert(index);
        }
        for (index, package) in all.iter().enumerate() {
            for name in &package.offers {
                at.entry(key(bare(name))).or_insert(index);
            }
        }
        Self { all, at }
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.at.get(&key(bare(name))).copied()
    }

    /// These and everything that they need, each once. Whoever needs something comes before it.
    fn closure(&self, first: impl IntoIterator<Item = usize>, is_left_out: impl Fn(usize) -> bool) -> Vec<usize> {
        let (mut left, mut seen, mut found) = (VecDeque::from_iter(first), HashSet::new(), Vec::new());
        while let Some(at) = left.pop_front() {
            if is_left_out(at) || !seen.insert(at) {
                continue;
            }
            found.push(at);
            // What is not on the list is for something else than a program, such as a shell.
            left.extend(self.all[at].needs.iter().filter_map(|name| self.find(name)));
        }
        found
    }

    fn compiler(&self) -> Vec<usize> {
        self.closure(COMPILER.iter().filter_map(|name| self.find(name)), |_| false)
    }

    /// What somebody could have meant.
    fn like(&self, name: &str) -> Vec<&'a str> {
        let name = key(name);
        let is_like = |other: &str| {
            let other = key(other);
            let (short, long) = if other.len() < name.len() { (&other, &name) } else { (&name, &other) };
            short.len() > 2 && long.contains(&**short)
        };
        let mut found: Vec<_> = self.all.iter().map(|package| &*package.name).filter(|other| is_like(other)).collect();
        found.sort_by_key(|other| (other.len().abs_diff(name.len()), *other));
        found.truncate(6);
        found
    }

    /// Everything that belongs to these.
    fn resolve(&self, wanted: &[Requirement]) -> Result<Vec<usize>, Trouble> {
        let mut first = Vec::new();
        for one in wanted {
            let Some(at) = self.find(&one.name) else {
                let like = self.like(&one.name).join(", ");
                let like = if like.is_empty() { String::new() } else { format!(" There are these: {like}.") };
                return Err(Trouble::new("library_unknown").with(format!("There is no `{}`.{like}", one.name)));
            };
            let there = &self.all[at];
            if !there.meets(one) {
                let (name, version) = (&there.name, there.upstream());
                return Err(Trouble::new("library_unfit")
                    .with(format!("There is {name} {version} and no other version, and not {one}.")));
            }
            first.push(at);
        }
        let compiler: HashSet<_> = self.compiler().into_iter().collect();
        let is_there = |at: usize| compiler.contains(&at) && RUNTIME.contains(&&*self.all[at].base);
        let found = self.closure(first, is_there);
        for (index, at) in found.iter().enumerate() {
            let one = &self.all[*at];
            for other in found.iter().enumerate().filter(|(other, _)| *other != index).map(|(_, at)| &self.all[*at]) {
                if one.clashes.iter().any(|clash| is_meant(clash, other)) {
                    let (one, other) = (&one.name, &other.name);
                    return Err(Trouble::new("library_unfit")
                        .with(format!("{one} and {other} cannot be used together, and these libraries need both.")));
                }
            }
        }
        let size = |of: fn(&Package) -> u64| found.iter().map(|at| of(&self.all[*at])).fold(0, u64::saturating_add);
        let (bytes, unpacked) = (size(|one| one.bytes), size(|one| one.unpacked));
        if found.len() > TOGETHER || bytes > DOWNLOAD || unpacked > UNPACKED {
            let (count, bytes, unpacked) = (found.len(), super::size(bytes), super::size(unpacked));
            return Err(Trouble::new("library_large")
                .with(format!("{count} belong together, with {bytes} to download and {unpacked} once unpacked.")));
        }
        Ok(found)
    }
}

/// Whether this is about that one, such as `cblas` or `gettext<=0.22.4`. A condition that nobody here can read is about another
/// version: MSYS2 has built all of these together, and it only names what was there before.
fn is_meant(clash: &str, other: &Package) -> bool {
    let name = bare(clash);
    if name.len() == clash.len() {
        return other.name == name || other.offers.iter().any(|offer| bare(offer) == name);
    }
    let rule = &clash[name.len()..];
    let (sign, version) = rule.split_at(rule.find(|part| !"<>=".contains(part)).unwrap_or(rule.len()));
    let sign = if sign == "=" { "==" } else { sign };
    let rule = Requirement::read(&format!("it{sign}{}", upstream(version)));
    other.name == name && rule.is_some_and(|rule| rule.is_met_by(other.upstream()))
}

/// What a compiler has to know about a library, as `library.py` has found it. All paths are in the folder of the library.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Facts {
    include: Vec<String>,
    defines: Vec<String>,
    archives: Vec<String>,
    /// Libraries of Windows that it needs as well.
    system: Vec<String>,
}

/// One library for one program. Nobody removes it as long as this exists.
pub struct Library {
    pub package: Package,
    pub folder: PathBuf,
    pub include: Vec<PathBuf>,
    pub defines: Vec<String>,
    pub archives: Vec<PathBuf>,
    pub system: Vec<String>,
    held: Held,
}

/// Everything for one program.
pub struct Ready {
    /// SHA-256 of the list that all of this is on, and when MSYS2 has signed it, in seconds since 1970.
    pub list: String,
    pub signed: u64,
    pub compiler: Held,
    /// What the compiler is called.
    pub title: String,
    pub libraries: Vec<Library>,
    /// What somebody has asked for, with versions.
    pub names: String,
    /// How many files were downloaded for this, and how many bytes.
    pub got: (usize, u64),
}

pub struct Libraries {
    install: Arc<Install>,
    depot: Depot,
    root: PathBuf,
}

impl Libraries {
    /// Reads nothing yet.
    pub fn new(install: Arc<Install>, home: &Path) -> Self {
        let root = home.join("tools").join("libraries");
        Self { depot: Depot::shelf(install.clone(), root.clone()), install, root }
    }

    fn at(&self, part: &str) -> PathBuf {
        self.root.join(part)
    }

    /// All lists, the oldest at the beginning. One that was changed is none.
    fn lists(&self) -> Vec<List> {
        let mut homes: Vec<_> =
            fs::read_dir(self.at("lists")).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        homes.sort();
        homes.into_iter().filter_map(read_list).collect()
    }

    /// What would have to come for these, as far as that is known without asking anybody. Nothing if all of it is here. `is_all` is for
    /// somebody who cannot use what is here, because it was changed.
    pub fn plan(&self, wanted: &[Requirement], is_all: bool) -> Option<Plan> {
        let (lists, is_gone) = (self.lists(), |list: &List| list.is_outdated);
        for list in &lists {
            let Ok(found) = Names::new(&list.packages).resolve(wanted) else { continue };
            let real = self.missing_parts(list, &found, is_all);
            if real.is_empty() {
                return None;
            }
            if !is_gone(list) {
                return Some(Plan::new(real));
            }
        }
        let library = |one: &Requirement| Missing {
            kind: Kind::Library,
            name: one.name.clone(),
            version: None,
            from: FROM,
            is_familiar: USUAL.contains(&&*one.name)
                || lists.iter().any(|list| Names::new(&list.packages).find(&one.name).is_some()),
            download: Size::Unknown,
            disk: Size::Unknown,
        };
        let has_compiler = !is_all && self.depot.all().iter().any(|(_, about)| about.name == COMPILER_NAME);
        let compiler = (!has_compiler).then(|| Missing {
            kind: Kind::Compiler,
            name: "GCC".into(),
            version: None,
            from: FROM,
            is_familiar: true,
            download: Size::About(COMPILER_SIZE[1]),
            disk: Size::About(COMPILER_SIZE[0]),
        });
        Some(Plan::new(compiler.into_iter().chain(wanted.iter().map(library)).collect()))
    }

    /// Each thing of this that is not here, with its size from the list.
    fn missing_parts(&self, list: &List, found: &[usize], is_all: bool) -> Vec<Missing> {
        let compiler: Vec<_> = Names::new(&list.packages).compiler().iter().map(|at| &list.packages[*at]).collect();
        let has_compiler = !is_all && with_compiler(&compiler, |part| self.depot.has(part));
        let version = compiler.iter().find(|one| one.name == COMPILER[0]).map(|one| one.upstream().to_owned());
        let compiler = (!has_compiler).then(|| Missing {
            kind: Kind::Compiler,
            name: "GCC".into(),
            version,
            from: FROM,
            is_familiar: true,
            download: Size::Exactly(compiler.iter().map(|one| one.bytes).sum()),
            disk: Size::About(COMPILER_SIZE[0]),
        });
        let libraries = found.iter().map(|at| &list.packages[*at]).filter(|one| is_all || !self.has(one));
        let library = |one: &Package| Missing {
            kind: Kind::Library,
            name: one.name.clone(),
            version: Some(one.upstream().to_owned()),
            from: FROM,
            // Whoever has signed the list says that this one belongs to it.
            is_familiar: true,
            download: Size::Exactly(one.bytes),
            disk: Size::Exactly(one.unpacked),
        };
        compiler.into_iter().chain(libraries.map(library)).collect()
    }

    /// Finds these libraries with all that belongs to them, or gets them as far as somebody has given leave to that.
    pub fn prepare(
        &self,
        wanted: &[Requirement],
        leave: &Leave,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<Ready, Trouble> {
        fs::create_dir_all(self.at("locks")).map_err(storage)?;
        let mut gone: Option<(PathBuf, Trouble)> = None;
        loop {
            let (list, found) = match self.choose(wanted, gone.as_ref().map(|(home, _)| &**home), halt, tell) {
                // There is no newer list. Whatever is missing can be there again tomorrow, and everything else is as good as before.
                Err(trouble) if trouble.code == "tool_gone" => {
                    let more = gone.map_or(trouble.more, |(_, first)| first.more);
                    return Err(Trouble::new("library_gone").with(more));
                }
                done => done?,
            };
            if let Some((home, _)) = &gone {
                // Whoever has everything of this list can go on using it, but nobody gets anything new from it.
                let _ = fs::write(home.join("outdated"), "");
            }
            self.looks(leave, &self.missing_parts(&list, &found, false))?;
            match self.bring(&list, &found, wanted, halt, tell) {
                Err(trouble) if trouble.code == "tool_gone" && gone.is_none() => gone = Some((list.home, trouble)),
                Err(trouble) if trouble.code == "tool_gone" => {
                    return Err(Trouble::new("library_gone").with(trouble.more));
                }
                done => return done,
            }
        }
    }

    /// Looks at what would come before any of it does. See the same for packages.
    fn looks(&self, leave: &Leave, real: &[Missing]) -> Result<(), Trouble> {
        if !leave.is_bound() || real.is_empty() {
            return Ok(());
        }
        let plan = Plan::new(real.to_vec());
        let is_fine = match leave {
            Leave::Any => true,
            Leave::Most(most) if plan.most_download > *most => {
                return Err(Trouble::new("too_large").with(format!("It takes {} bytes.", plan.most_download)));
            }
            Leave::Most(_) => true,
            Leave::Plan(agreed) => agreed.covers(real),
            Leave::Common(_) => false,
        };
        if !is_fine {
            return Err(Trouble::beyond(plan));
        }
        let needed = plan.most_download.saturating_add(plan.disk().unwrap_or(0));
        let room = lemma_exec::place::free(&self.root).unwrap_or(0);
        if room < self.install.index.free.saturating_add(needed) {
            let (needed, room) = (super::size(needed), super::size(room));
            return Err(Trouble::new("disk_low").with(format!("It needs {needed}, and {room} are free.")));
        }
        Ok(())
    }

    /// The oldest list that knows an answer, except for one that misses a file. If there is none, the newest one says why.
    fn known(
        &self,
        lists: Vec<List>,
        gone: Option<&Path>,
        wanted: &[Requirement],
    ) -> Result<(List, Vec<usize>), Option<Trouble>> {
        let mut why = None;
        for list in lists {
            match Names::new(&list.packages).resolve(wanted) {
                Ok(found) if !list.is_outdated && gone != Some(&*list.home) || self.missing(&list, &found).0 == 0 => {
                    return Ok((list, found));
                }
                Ok(_) => why = Some(Trouble::new("tool_gone")),
                Err(trouble) => why = Some(trouble),
            }
        }
        Err(why)
    }

    /// Finds a list that knows an answer, and gets a newer one if there is none.
    fn choose(
        &self,
        wanted: &[Requirement],
        gone: Option<&Path>,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<(List, Vec<usize>), Trouble> {
        if let Ok(known) = self.known(self.lists(), gone, wanted) {
            return Ok(known);
        }
        let _lock = wait(halt, || Lock::new(&self.at("locks"), "lists"))?;
        // Somebody else can have got one meanwhile.
        let lists = self.lists();
        let newest = lists.last().map(|list| list.home.clone());
        let why = match self.known(lists, gone, wanted) {
            Ok(known) => return Ok(known),
            Err(why) => why,
        };
        let age = |home: &PathBuf| fs::metadata(home.join("about.json")).ok()?.modified().ok()?.elapsed().ok();
        let is_fresh = newest.as_ref().and_then(age).is_some_and(|age| age < FRESH);
        let why = match why {
            Some(why) if is_fresh && gone.is_none() => return Err(why),
            why => why,
        };
        let list = match self.look(newest.as_deref(), halt, tell) {
            Ok(Some(list)) => list,
            Ok(None) => return Err(why.unwrap_or_else(|| Trouble::new("tool_gone"))),
            // Without a network, the older list is still right about what is on it.
            Err(trouble) if matches!(trouble.code, "tool_offline" | "tool_slow" | "tool_gone") => {
                return Err(why.unwrap_or(trouble));
            }
            Err(trouble) => return Err(trouble),
        };
        match (Names::new(&list.packages).resolve(wanted), newest) {
            (Ok(found), _) => Ok((list, found)),
            (Err(why), None) => Err(why),
            (Err(why), Some(newest)) => {
                // It is of no use, and with it other names could mean something else later.
                remove(&list.home);
                touch(&newest);
                Err(why)
            }
        }
    }

    /// Gets the list as it is now. Returns nothing if that is the newest one here.
    fn look(&self, newest: Option<&Path>, halt: &Halt, tell: Tell<'_>) -> Result<Option<List>, Trouble> {
        self.install.whole().map_err(Trouble::new)?;
        // Called like the lock of whoever does this, see `Depot::tidy`.
        let new = self.at("new").join("lists");
        remove(&new);
        let done = self.look_into(&new, newest, halt, tell);
        remove(&new);
        done
    }

    fn look_into(
        &self,
        new: &Path,
        newest: Option<&Path>,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<Option<List>, Trouble> {
        let (input, output) = (new.join("in"), new.join("out"));
        for folder in [&input, &output, &self.at("lists")] {
            fs::create_dir_all(folder).map_err(storage)?;
        }
        tell(Step::Choosing(FROM));
        let client = Client::direct(self.install.mirror.is_none());
        let site = self.install.mirror.as_deref().unwrap_or(SITE);
        let names = [LIST.to_owned(), format!("{LIST}.sig")];
        let key = from_hex(SIGNER.trim());
        let mut signed = None;
        // MSYS2 can put a new list there between the two.
        for _ in 0..2 {
            for (name, most) in names.iter().zip(LARGEST_LIST) {
                let url = format!("{site}{name}");
                let want = Want { url: &url, onward: &[], most, sha256: None, free: self.install.index.free, times: 4 };
                const CODES: [&str; 5] = ["tool_offline", "tool_slow", "tool_gone", "tool_unsigned", "tool_damaged"];
                fetch::fetch(&client, &want, &input.join(name), halt, &|_, _| {})
                    .map_err(|miss| fetch::trouble(miss, CODES).with("It is the list of the libraries."))?;
            }
            let [text, signature] = names.each_ref().map(|name| fs::read(input.join(name)));
            let text = text.map_err(storage)?;
            signed = when_signed(&text, &signature.map_err(storage)?, &key).map(|when| (when, sum(&mut &*text)));
            if signed.is_some() {
                break;
            }
        }
        let (when, sha256) = signed.ok_or_else(|| Trouble::new("tool_unsigned"))?;
        let sha256 = hex(&sha256.map_err(storage)?);
        let known = newest.and_then(|home| read_json::<About>(&home.join("about.json")));
        if let (Some(newest), Some(known)) = (newest, &known) {
            if known.database == sha256 {
                touch(newest);
                return Ok(None);
            }
            // An old list is signed as well. Whoever hands it out may want somebody to have a library with a known flaw.
            if when < known.signed {
                return Err(Trouble::new("library_old"));
            }
        }
        fs::write(input.join("library.py"), LIBRARY).map_err(storage)?;
        let words = ["list".into(), input.join(LIST), output.join("packages.json")];
        carry(&self.install, &input, &[&output], &words, halt)?;
        let listed = output.join("packages.json");
        let sum = fs::File::open(&listed).and_then(|mut file| sum(&mut file)).map_err(storage)?;
        let about = About { database: sha256, signed: when, list: hex(&sum) };
        fs::write(output.join("about.json"), serde_json::to_vec_pretty(&about).unwrap_or_default()).map_err(storage)?;
        let last = newest.and_then(|home| home.file_name()?.to_str()?.parse::<u32>().ok()).unwrap_or(0);
        let home = self.at("lists").join(format!("{:04}", last + 1));
        // One with this name was changed, or it would have been found.
        remove(&home);
        rename(&output, &home).map_err(storage)?;
        read_list(home).map(Some).ok_or_else(|| Trouble::new("tool_unpacked"))
    }

    /// Gets whatever of this is not here.
    fn bring(
        &self,
        list: &List,
        found: &[usize],
        wanted: &[Requirement],
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<Ready, Trouble> {
        let (missing, bytes) = self.missing(list, found);
        let here: u64 = self.depot.kept().iter().map(|one| one.bytes).sum();
        let more: u64 =
            found.iter().map(|at| &list.packages[*at]).filter(|one| !self.has(one)).map(|one| one.unpacked).sum();
        if more > 0 && here.saturating_add(more) > KEPT {
            return Err(Trouble::new("library_large").with(format!(
                "All libraries would then take more than {}. `lemma tools` shows them, and `lemma tools remove NAME` makes room.",
                super::size(KEPT)
            )));
        }
        let names = Names::new(&list.packages);
        let compiler: Vec<_> = names.compiler().into_iter().map(|at| &list.packages[at]).collect();
        let (title, compiler) =
            with_compiler(&compiler, |part| (part.title.to_owned(), self.depot.prepare(part, halt, tell)));
        let compiler = compiler?;
        let mut libraries = Vec::new();
        for at in found {
            let package = &list.packages[*at];
            let held = with_part(package, |part| self.depot.prepare(part, halt, tell))?;
            libraries.push(Library::new(package.clone(), held)?);
        }
        let asked = wanted.iter().filter_map(|one| Some(list.packages[names.find(&one.name)?].title()));
        let names = asked.collect::<Vec<_>>().join(", ");
        Ok(Ready {
            list: list.sha256.clone(),
            signed: list.signed,
            compiler,
            title,
            libraries,
            names,
            got: (missing, bytes),
        })
    }

    fn has(&self, package: &Package) -> bool {
        with_part(package, |part| self.depot.has(part))
    }

    /// How many files of this are not here, with the compiler, and how large these are.
    fn missing(&self, list: &List, found: &[usize]) -> (usize, u64) {
        let compiler: Vec<_> = Names::new(&list.packages).compiler().iter().map(|at| &list.packages[*at]).collect();
        let is_there = with_compiler(&compiler, |part| self.depot.has(part));
        let compiler = compiler.into_iter().filter(|_| !is_there);
        let libraries = found.iter().map(|at| &list.packages[*at]).filter(|one| !self.has(one));
        compiler.chain(libraries).fold((0, 0), |(count, bytes), one| (count + 1, bytes + one.bytes))
    }

    /// What somebody has to know who decides about a program that wants these.
    pub fn note(&self, wanted: &[Requirement]) -> String {
        let names = wanted.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
        let lists = self.lists();
        let known = lists.iter().find_map(|list| {
            let found = Names::new(&list.packages).resolve(wanted).ok()?;
            Some(self.missing(list, &found))
        });
        match known {
            Some((0, _)) => format!("It uses these public libraries, which are here: {names}."),
            Some((_, bytes)) => format!(
                "It uses these public libraries: {names}. If you say yes, Lemma downloads {} from {FROM} first.",
                super::size(bytes)
            ),
            None => format!(
                "It uses these public libraries: {names}. If you say yes, Lemma looks for them at {FROM} and downloads them, \
                    with a compiler for them of about 110 MB if that is not here."
            ),
        }
    }

    pub fn kept(&self) -> Vec<Kept> {
        self.depot.kept()
    }

    /// Reads every file of all of them, and takes away those that somebody has changed. In no case does it get anything.
    pub fn sort_out(&self, halt: &Halt) -> Result<(), Trouble> {
        let names: HashSet<_> = self.kept().into_iter().map(|one| one.name).collect();
        names.iter().try_for_each(|name| self.depot.sort_out(name, halt))
    }

    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// Removes this one, or everything with the lists. See [`Depot::remove`].
    pub fn remove(&self, name: Option<&str>) -> std::io::Result<Option<bool>> {
        if let Some(name) = name {
            // People write it as they would for a program.
            let is_it = |one: &Kept| key(&one.name) == key(name);
            let name = self.kept().into_iter().find(is_it).map_or_else(|| name.to_owned(), |one| one.name);
            return self.depot.remove(Some(&name));
        }
        let Some(mut was_there) = self.depot.remove(None)? else { return Ok(None) };
        if self.at("lists").is_dir() {
            let Ok(_lock) = Lock::new(&self.at("locks"), "lists") else { return Ok(None) };
            remove(&self.at("lists"));
            was_there = true;
        }
        Ok(Some(was_there))
    }
}

impl Library {
    fn new(package: Package, held: Held) -> Result<Self, Trouble> {
        let folder = held.folder.clone();
        let facts: Facts = read_json(&folder.join("facts.json")).ok_or_else(|| Trouble::new("tool_unpacked"))?;
        let Facts { include, defines, archives, system } = facts;
        // What a library says about itself can only be about itself.
        let is_inside = |name: &String| Path::new(name).components().all(|part| matches!(part, Component::Normal(_)));
        if !include.iter().chain(&archives).all(is_inside) {
            return Err(Trouble::new("tool_unpacked"));
        }
        // What belongs to the compiler and is not in there is only for others that need it, such as the runtime of Fortran.
        let is_own = !RUNTIME.contains(&&*package.base);
        let paths = |names: Vec<String>| names.iter().filter(|_| is_own).map(|name| folder.join(name)).collect();
        Ok(Self { include: paths(include), archives: paths(archives), defines, system, package, folder, held })
    }

    /// SHA-256 of the list of its files.
    pub fn list(&self) -> &str {
        &self.held.list
    }

    /// The same for the record of a program that has used it, with that hash and what it says.
    pub fn record(&self) -> Value {
        let is_whole = self.held.files().is_some_and(|files| files.values().all(|(sum, _)| *sum != [0; 32]));
        let covers = if is_whole {
            "all files"
        } else {
            "names and sizes of all files, and what is in its libraries, but not in its headers"
        };
        json!([
            self.package.name,
            self.package.version,
            self.package.sha256,
            self.package.terms,
            self.held.list,
            covers
        ])
    }
}

/// Somebody has asked for a newer one just now, so nobody has to for a while.
fn touch(home: &Path) {
    let file = fs::File::options().write(true).open(home.join("about.json"));
    let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
}

fn read_list(home: PathBuf) -> Option<List> {
    let about: About = read_json(&home.join("about.json"))?;
    let text = Checked::open(&home.join("packages.json"), &digest(&about.list)?).ok()?.text().ok()?;
    let mut packages: Vec<Package> = serde_json::from_str(&text).ok()?;
    packages.retain(Package::is_sound);
    let is_outdated = home.join("outdated").exists();
    Some(List { home, sha256: about.database, signed: about.signed, packages, is_outdated })
}

/// The part of the depot that one library is.
fn with_part<T>(package: &Package, work: impl FnOnce(&Part<'_>) -> T) -> T {
    let (url, title) = (format!("{SITE}{}", package.file), package.title());
    work(&Part {
        name: &package.name,
        title: &title,
        version: &package.version,
        terms: &package.terms,
        from: FROM,
        pieces: &[piece(package, &url)],
        recipe: &[LIBRARY],
        make: &|making| {
            let words = ["unpack".into(), making.files.to_owned(), making.input.join(&package.file)];
            unpack(making, &words)
        },
        unpacked: package.unpacked,
        is_vast: package.unpacked > VAST,
        is_layer: false,
    })
}

fn piece<'a>(package: &'a Package, url: &'a str) -> Piece<'a> {
    Piece { file: &package.file, url, onward: &[], bytes: package.bytes, sha256: Some(&package.sha256) }
}

/// The same for the compiler that has built them all.
fn with_compiler<T>(packages: &[&Package], work: impl FnOnce(&Part<'_>) -> T) -> T {
    let version = packages.iter().find(|one| one.name == COMPILER[0]).map_or("0", |one| &*one.version);
    let title = format!("C++ compiler for programs with libraries (GCC {version} of MSYS2)");
    let urls: Vec<_> = packages.iter().map(|one| format!("{SITE}{}", one.file)).collect();
    let pieces: Vec<_> = packages.iter().zip(&urls).map(|(package, url)| piece(package, url)).collect();
    work(&Part {
        name: COMPILER_NAME,
        title: &title,
        version,
        terms: "GCC and binutils are under the GPL, version 3 or later. What a program gets from them has other terms: that of GCC \
            is under its Runtime Library Exception, that of MinGW-w64 under the terms in its own licenses, such as those of MIT and \
            BSD, and libquadmath, for __float128 and some functions, under the LGPL, version 2.1 or later. The sources are at \
            https://packages.msys2.org",
        from: FROM,
        pieces: &pieces,
        recipe: &[LIBRARY, cpp::START, cpp::CHECKS, cpp::CHECKED, cpp::NUMBERS],
        make: &|making| {
            let kit = making.files.join(cpp::LINKED.folder);
            let archives = pieces.iter().map(|piece| making.input.join(piece.file));
            let words: Vec<_> = ["compiler".into(), kit.clone()].into_iter().chain(archives).collect();
            unpack(making, &words)?;
            cpp::add_own(making, &cpp::LINKED)
        },
        unpacked: 300 << 20,
        is_vast: false,
        is_layer: false,
    })
}

fn unpack(making: &Making<'_>, words: &[PathBuf]) -> Result<(), Trouble> {
    fs::write(making.input.join("library.py"), LIBRARY).map_err(storage)?;
    carry(making.install, making.input, &[making.files, making.scratch], words, making.halt).map_err(|trouble| {
        // Windows has its own idea of how long a path can be.
        let is_long = trouble.code == "tool_unpacked" && making.files.as_os_str().len() > 130;
        if is_long { trouble.with("The way to the folder of Lemma may be too long for it.") } else { trouble }
    })
}

/// Has the sandbox do one of the things that `library.py` can do.
fn carry(install: &Install, input: &Path, output: &[&Path], words: &[PathBuf], halt: &Halt) -> Result<(), Trouble> {
    let input = real(input).map_err(storage)?;
    let file = input.join("library.py");
    let words: Vec<_> = [&file].into_iter().chain(words).map(|path| path.to_string_lossy().into_owned()).collect();
    let limits = Limits {
        wall_ms: 600_000,
        cpu_ms: 600_000,
        memory: MEMORY,
        processes: 2,
        output: 64 << 10,
        disk: UNPACKED,
        files: 50_000,
    };
    cpp::has_done(&script(install, "library", &words, &input, output, limits, halt)?, halt)
}

/// Runs one of Lemma's own scripts in the sandbox, with the Python of this Lemma. The script is the first of these words.
pub fn script(
    install: &Install,
    id: &str,
    words: &[String],
    input: &Path,
    output: &[&Path],
    limits: Limits,
    halt: &Halt,
) -> Result<Ran, Trouble> {
    let (runtime, input) = (real(&install.runtime).map_err(storage)?, real(input).map_err(storage)?);
    let output = output.iter().map(|path| real(path)).collect::<Result<Vec<_>, _>>().map_err(storage)?;
    let errand = Errand {
        id,
        program: &runtime.join("python.exe"),
        words: ["-I", "-B", "-X", "utf8"].map(str::to_owned).into_iter().chain(words.iter().cloned()).collect(),
        readable: vec![&runtime, &input],
        writable: output.iter().map(|path| &**path).collect(),
        limits,
    };
    sandbox::carry(install, errand, halt, Exits::default()).map_err(storage)
}

fn from_hex(text: &str) -> Vec<u8> {
    let byte = |at: usize| text.get(at..at + 2).and_then(|two| u8::from_str_radix(two, 16).ok());
    (0..text.len()).step_by(2).filter_map(byte).collect()
}

/// When somebody has signed this, in seconds since 1970, if that was the one who has this key. Of all that OpenPGP can say
/// (RFC 4880) this reads the one form that MSYS2 uses, a signature with RSA and SHA-512 over a file, and takes nothing else.
fn when_signed(text: &[u8], signature: &[u8], key: &[u8]) -> Option<u64> {
    let long = |bytes: &[u8]| bytes.iter().fold(0, |number, byte| number << 8 | u64::from(*byte));
    let (head, rest) = signature.split_at_checked(3)?;
    let body = rest.get(..long(&head[1..]) as usize)?;
    // An old kind of packet with a length of two bytes, a signature, version 4, over bytes, RSA, SHA-512. Nothing comes after it.
    if head[0] != 0x89 || body.len() != rest.len() || body.get(..4)? != [4, 0, 1, 10] {
        return None;
    }
    let hashed = body.get(..6 + long(body.get(4..6)?) as usize)?;
    let (mut left, mut when, mut who) = (&hashed[6..], None, None);
    while let Some((length, more)) = left.split_first() {
        // From 192 on it would say how long the length is. None of these is that long.
        let (one, more) = more.split_at_checked(usize::from(*length)).filter(|_| *length < 192)?;
        match one.split_first()? {
            (2 | 0x82, time) if time.len() == 4 => when = Some(long(time)),
            (33 | 0xa1, [4, print @ ..]) => who = Some(print),
            // It ends some day, or it says something that nobody may overlook. Lemma does not know what that means.
            (3 | 0x80.., _) => return None,
            _ => {}
        }
        left = more;
    }
    let unhashed = body.get(hashed.len()..)?;
    let number = unhashed.get(2 + long(unhashed.get(..2)?) as usize + 2..)?;
    let bytes = number.get(2..)?;
    // Leading zeros are left out there, and it says how many bits are left.
    if long(&number[..2]) != (8 * bytes.len() as u64).checked_sub(bytes.first()?.leading_zeros().into())? {
        return None;
    }
    let mut value = vec![0; 512_usize.checked_sub(bytes.len())?];
    value.extend(bytes);
    let mut signed = text.to_vec();
    signed.extend(hashed);
    signed.extend([4, 0xff]);
    signed.extend((hashed.len() as u32).to_be_bytes());
    let is_it = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA512, key).verify(&signed, &value).is_ok();
    when.filter(|_| is_it && who == Some(&FINGERPRINT[..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_has_its_day() {
        for (seconds, name) in [
            (0, "1970-01-01"),
            (951_782_399, "2000-02-28"),
            (951_782_400, "2000-02-29"),
            (951_868_800, "2000-03-01"),
            (1_798_675_199, "2026-12-30"),
            (1_798_675_200, "2026-12-31"),
            (1_798_761_600, "2027-01-01"),
            (4_107_542_400, "2100-03-01"),
        ] {
            assert_eq!(day(seconds), name);
        }
    }

    fn package(name: &str, version: &str, needs: &[&str]) -> Package {
        let text = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        Package {
            name: name.into(),
            base: format!("mingw-w64-{name}"),
            version: version.into(),
            file: format!("mingw-w64-ucrt-x86_64-{name}-{version}-any.pkg.tar.zst"),
            sha256: "0".repeat(64),
            bytes: 1 << 20,
            unpacked: 4 << 20,
            terms: "MIT".into(),
            needs: text(needs),
            ..Package::default()
        }
    }

    fn some() -> Vec<Package> {
        let mut all = vec![
            package("gcc", "16.2.0-9", &["crt", "gmp", "libgcc"]),
            package("crt", "14.0.0.r861.g1ab7bf398-1", &["headers"]),
            package("headers", "14.0.0.r861.g1ab7bf398-1", &[]),
            package("libgcc", "16.2.0-9", &[]),
            package("libgfortran", "16.2.0-9", &["libgcc"]),
            package("gmp", "6.3.0-3", &["libgcc"]),
            package("mpfr", "4.2.2-1", &["gmp>=6.0"]),
            package("flint", "3.6.0-3", &["gmp", "mpfr", "openblas"]),
            package("openblas", "0.3.34-1", &["libgfortran"]),
            package("blis", "2.0-1", &[]),
            package("eigen3", "1~5.0.1-1", &["cmake-nobody-has"]),
            package("crypto++", "8.9.0-2", &[]),
            package("old", "2024.r7.gabcdef-1", &[]),
            package("huge", "1.0-1", &[]),
            package("gettext-runtime", "1.0-2", &[]),
            package("gettext", "0.22.4-1", &[]),
        ];
        for one in &mut all {
            match &*one.name {
                "libgcc" | "libgfortran" => one.base = "mingw-w64-gcc".into(),
                "openblas" => one.offers = vec!["cblas=3.12".into(), "blas".into()],
                "blis" => one.clashes = vec!["cblas".into()],
                "gettext-runtime" => one.clashes = vec!["gettext<=0.22.4-3".into()],
                "huge" => one.bytes = DOWNLOAD + 1,
                _ => {}
            }
        }
        all
    }

    fn resolved(texts: &[&str]) -> Result<String, String> {
        let all = some();
        let texts: Vec<_> = texts.iter().map(|text| (*text).to_owned()).collect();
        let wanted = Requirement::read_libraries(&texts).unwrap();
        let found =
            Names::new(&all).resolve(&wanted).map_err(|trouble| format!("{}: {}", trouble.code, trouble.more))?;
        Ok(found.iter().map(|at| &*all[*at].name).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn a_library_comes_with_all_that_it_needs_and_nothing_that_the_compiler_has() {
        // What needs something comes before it. The runtime of Fortran is no part of the compiler for C++.
        assert_eq!(resolved(&["flint"]).unwrap(), "flint gmp mpfr openblas libgfortran");
        assert_eq!(resolved(&["gmp", "flint"]).unwrap(), "flint gmp mpfr openblas libgfortran");
        assert_eq!(resolved(&["cblas"]).unwrap(), "openblas libgfortran", "another name for it");
        assert_eq!(resolved(&["eigen3"]).unwrap(), "eigen3", "what nobody has is for something else");
        for name in ["crypto++", "cryptopp", "Crypto++"] {
            assert_eq!(resolved(&[name]).unwrap(), "crypto++");
        }
        for wanted in ["gmp>=6", "gmp==6.3.0", "gmp==6.3.*", "eigen3>=5", "eigen3<6,>4", "old"] {
            assert!(resolved(&[wanted]).is_ok(), "{wanted}");
        }
        assert_eq!(resolved(&["libgcc"]).unwrap(), "");
    }

    #[test]
    fn what_cannot_be_had_says_why() {
        for (wanted, why) in [
            (&["gmp>=7"][..], "library_unfit: There is gmp 6.3.0 and no other version, and not gmp>=7."),
            (&["old>=1"], "library_unfit: There is old 2024.r7.gabcdef and no other version, and not old>=1."),
            (&["eigen"], "library_unknown: There is no `eigen`. There are these: eigen3."),
            (&["libgmp"], "library_unknown: There is no `libgmp`. There are these: gmp."),
            (&["nothing"], "library_unknown: There is no `nothing`."),
            (
                &["blis", "flint"],
                "library_unfit: blis and openblas cannot be used together, and these libraries need both.",
            ),
            (
                &["gettext", "gettext-runtime"],
                "library_unfit: gettext-runtime and gettext cannot be used together, and these libraries need both.",
            ),
            (&["huge"], "library_large: 1 belong together, with 314 MB to download and 4.2 MB once unpacked."),
        ] {
            assert_eq!(resolved(wanted).unwrap_err(), why);
        }
    }

    #[test]
    fn nothing_on_a_list_can_be_a_path_or_another_address() {
        assert!(some().iter().all(Package::is_sound));
        let odd: [fn(&mut Package); 8] = [
            |one| one.name = "../x".into(),
            |one| one.name = String::new(),
            |one| one.version = "1/2".into(),
            |one| one.version = "1:2".into(),
            |one| one.file = "https://example.org/x-any.pkg.tar.zst".into(),
            |one| one.file = "..-any.pkg.tar.zst".into(),
            |one| one.file = "x.exe".into(),
            |one| one.sha256 = "g".repeat(64),
        ];
        for change in odd {
            let mut one = package("gmp", "6.3.0-3", &[]);
            change(&mut one);
            assert!(!one.is_sound(), "{one:?}");
        }
    }

    /// A signature as OpenPGP writes it, and the key that has made it.
    fn sign(text: &[u8], when: u32, print: [u8; 20]) -> (Vec<u8>, Vec<u8>) {
        use aws_lc_rs::rand::SystemRandom;
        use aws_lc_rs::rsa::KeySize;
        use aws_lc_rs::signature::{KeyPair, RSA_PKCS1_SHA512, RsaKeyPair};
        let key = RsaKeyPair::generate(KeySize::Rsa4096).unwrap();
        let mut body = vec![4, 0, 1, 10, 0, 29, 22, 33, 4];
        body.extend(print);
        body.extend([5, 2]);
        body.extend(when.to_be_bytes());
        let mut signed = [text, &body, &[4, 0xff]].concat();
        signed.extend((body.len() as u32).to_be_bytes());
        let mut value = vec![0; key.public_modulus_len()];
        key.sign(&RSA_PKCS1_SHA512, &SystemRandom::new(), &signed, &mut value).unwrap();
        let first = value.iter().position(|byte| *byte != 0).unwrap();
        let bits = (value.len() - first) as u32 * 8 - value[first].leading_zeros();
        body.extend([0, 0, 0xab, 0xcd]);
        body.extend((bits as u16).to_be_bytes());
        body.extend(&value[first..]);
        let mut signature = vec![0x89];
        signature.extend((body.len() as u16).to_be_bytes());
        signature.extend(body);
        (signature, key.public_key().as_ref().to_vec())
    }

    #[test]
    fn only_what_the_right_key_has_signed_counts() {
        let text = b"what is on the list".as_slice();
        let (signature, key) = sign(text, 1_700_000_000, FINGERPRINT);
        assert_eq!(when_signed(text, &signature, &key), Some(1_700_000_000));
        assert_eq!(when_signed(b"what is on the lisp", &signature, &key), None);
        assert_eq!(when_signed(text, &signature, &from_hex(SIGNER.trim())), None, "another key");
        // Each byte counts, but for the four that are not signed: how much of that there is, and a hint for the hurried.
        let body = usize::from(u16::from_be_bytes([signature[1], signature[2]]));
        // The number at its end begins with its first byte that is not zero, so it is not always as long as the key.
        let unsigned = 3 + 9 + FINGERPRINT.len() + 2 + 4;
        assert!((508..=512).contains(&(3 + body - unsigned - 6)));
        for at in (0..signature.len()).filter(|at| !(unsigned + 2..unsigned + 4).contains(at)) {
            let mut odd = signature.clone();
            odd[at] ^= 1;
            assert_eq!(when_signed(text, &odd, &key), None, "{at}");
        }
        for length in 0..signature.len() {
            assert_eq!(when_signed(text, &signature[..length], &key), None);
        }
        assert_eq!(when_signed(text, &[&*signature, b"x"].concat(), &key), None);
        let (other, key) = sign(text, 1, [7; 20]);
        assert_eq!(when_signed(text, &other, &key), None, "it says that somebody else has made it");
    }

    /// With `LEMMA_TOOLS`, this is the list that MSYS2 had on one day.
    #[test]
    fn the_real_list_is_signed_by_whom_lemma_knows() {
        let Some(folder) = std::env::var_os("LEMMA_TOOLS").map(PathBuf::from) else { return };
        let [text, signature] =
            [LIST.to_owned(), format!("{LIST}.sig")].map(|name| fs::read(folder.join(name)).unwrap());
        let key = from_hex(SIGNER.trim());
        assert_eq!(key.len(), 526);
        assert!(when_signed(&text, &signature, &key).is_some_and(|when| when > 1_790_000_000));
        assert_eq!(when_signed(&text[1..], &signature, &key), None);
    }
}
