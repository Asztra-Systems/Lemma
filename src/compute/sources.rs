//! Public source code that Lemma compiles for a program, for what nobody has built for Windows.
//!
//! A model names a repository at GitHub, a tag or a commit of it, and which of its files make up the library. No script of anybody
//! else has anything to do with that: Lemma downloads one archive, the sandbox unpacks it, and the compiler gets the files as if
//! the model had written them. What comes of it is only ever used in programs that run in the sandbox themselves.
//!
//! What a tag means is looked up once. From then on it means the same commit here, also if the files have to come again, and the
//! record of every program says which one that is. Since nobody at GitHub has heard of such a name before, somebody has to agree
//! first.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use lemma_exec::Limits;
use lemma_exec::place::sum;
use lemma_exec::supervise::Exits;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::cpp::words::Odd;
use super::cpp::{Around, Miss, Tools, has_done, has_read, is_source, processor, relative, remarks, slashes, step};
use super::depot::{Depot, Held, Kept, Making, Part, Piece, Tell, read_json, rename, storage};
use super::libraries::script;
use super::plan::{Kind, Missing, Size};
use super::sandbox::{self, Errand, Install, hex};
use super::{Halt, MEMORY, Step, Trouble, size};
use crate::cancel::lock;

/// What runs in the sandbox to unpack it.
const SOURCE: &str = include_str!("source.py");
/// How people know the place.
pub const FROM: &str = "github.com";
const SITE: &str = "https://codeload.github.com/";

/// How large one archive may be, and what is in it, and how many files that may be.
pub const DOWNLOAD: u64 = 100_000_000;
const UNPACKED: u64 = 512 << 20;
const FILES: usize = 20_000;
/// So much may all of them take, with what was compiled.
const KEPT: u64 = 4 << 30;
/// So many files of one library are compiled at most, so many with one start of the compiler, and so many of these at a time.
const COMPILED: usize = 400;
const TOGETHER: usize = 5;
const LANES: usize = 3;
/// So much may the compiler make of all of them.
const OBJECTS: u64 = 1 << 30;
/// How long one library may take.
const PATIENCE: Duration = Duration::from_secs(900);

/// What `source.py` says if there is too much of it, or if it is another commit.
const LARGE: i32 = 3;
const OTHER: i32 = 4;

/// Which source code somebody wants, and what of it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub repository: String,
    /// A tag, or all 40 digits of a commit.
    revision: String,
    /// Which sources to compile. A `*` stands for any part of one name, and with `!` in front these are left out.
    files: Vec<String>,
    /// The folders with the headers.
    include: Vec<String>,
    pub defines: Vec<String>,
}

impl fmt::Display for Origin {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "{} {}", self.repository, self.revision)
    }
}

/// Whether this can be the way to something in an archive.
fn is_way(text: &str, more: &str) -> bool {
    (1..=200).contains(&text.len())
        && text.chars().all(|part| part.is_ascii_alphanumeric() || "._+-/ ".contains(part) || more.contains(part))
        && text.split('/').all(|part| !part.is_empty() && part != ".." && (part != "." || text == "."))
}

fn is_define(text: &str) -> bool {
    let (name, value) = text.split_once('=').unwrap_or((text, ""));
    let is_plain = |text: &str, more: &str| text.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
    let quoted = value.strip_prefix('"').and_then(|value| value.strip_suffix('"'));
    text.len() <= 120
        && name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
        && is_plain(name, "_")
        && quoted.map_or_else(|| is_plain(value, "_.+-"), |value| is_plain(value, "_.+- "))
}

/// Whether this name is meant. A `*` stands for any part of one name, but never for a slash.
fn is_like(pattern: &str, name: &str) -> bool {
    // The first place where something fits is as good as any other one, so nobody has to go back.
    fn fits(pattern: &str, part: &str) -> bool {
        let Some((start, rest)) = pattern.split_once('*') else { return pattern == part };
        let Some(mut left) = part.strip_prefix(start) else { return false };
        let (middle, end) = rest.rsplit_once('*').unwrap_or(("", rest));
        for piece in middle.split('*') {
            let Some(at) = left.find(piece) else { return false };
            left = &left[at + piece.len()..];
        }
        left.ends_with(end)
    }
    let (patterns, parts) = (pattern.split('/'), name.split('/'));
    patterns.clone().count() == parts.clone().count() && patterns.zip(parts).all(|(pattern, part)| fits(pattern, part))
}

impl Origin {
    /// As people write it: `arminbiere/cadical@rel-2.2.1`.
    pub fn read(text: &str) -> Option<Self> {
        let (repository, revision) = text.split_once('@')?;
        let (repository, revision) = (repository.to_owned(), revision.to_owned());
        let origin = Self { repository, revision, files: Vec::new(), include: Vec::new(), defines: Vec::new() };
        origin.is_sound().then_some(origin)
    }

    pub fn is_sound(&self) -> bool {
        let is_plain = |text: &str, more: &str| {
            !text.is_empty() && text.chars().all(|part| part.is_ascii_alphanumeric() || more.contains(part))
        };
        let Some((owner, name)) = self.repository.split_once('/') else { return false };
        let is_repository = owner.len() <= 39
            && is_plain(owner, "-")
            && !owner.starts_with('-')
            && name.len() <= 100
            && is_plain(name, "._-")
            && name.starts_with(|first: char| first.is_ascii_alphanumeric());
        let revision = &*self.revision;
        let is_revision = is_way(revision, "") && !revision.contains([' ']) && !revision.starts_with(['-', '.']);
        is_repository
            && is_revision
            && self.files.len() <= 64
            && self.files.iter().all(|one| is_way(one.strip_prefix('!').unwrap_or(one), "*"))
            && self.include.len() <= 16
            && self.include.iter().all(|one| is_way(one, ""))
            && self.defines.len() <= 32
            && self.defines.iter().all(|one| is_define(one))
    }

    /// What it is called here. The name of whoever has it at GitHub has no dot, so there is only one way to read this.
    fn name(&self) -> String {
        self.repository.replace('/', ".").to_ascii_lowercase()
    }

    fn version(&self) -> String {
        self.revision.replace('/', "+")
    }

    /// The same as a part of what somebody has to agree to. Nobody here has heard of it before.
    pub fn component(&self) -> Missing {
        Missing {
            kind: Kind::Library,
            name: self.repository.clone(),
            version: Some(self.revision.clone()),
            from: FROM,
            is_familiar: false,
            download: Size::UpTo(DOWNLOAD),
            disk: Size::UpTo(UNPACKED),
        }
    }

    pub fn is_commit(&self) -> bool {
        Self::is_whole_commit(&self.revision)
    }

    fn is_whole_commit(text: &str) -> bool {
        text.len() == 40 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    fn url(&self) -> String {
        let place = if self.is_commit() { "" } else { "refs/tags/" };
        format!("{SITE}{}/tar.gz/{place}{}", self.repository, self.revision)
    }

    fn unfit(&self, why: &str, files: &[&str]) -> Trouble {
        let mut folders = BTreeMap::<&str, (usize, usize)>::new();
        for file in files {
            let folder = file.rsplit_once('/').map_or(".", |(folder, _)| folder);
            let is_header = [".h", ".hpp", ".hh", ".hxx", ".inc", ".ipp"].iter().any(|end| file.ends_with(end));
            let count = folders.entry(folder).or_default();
            count.0 += usize::from(is_source(file));
            count.1 += usize::from(is_header);
        }
        let mut folders: Vec<_> = folders.into_iter().filter(|(_, count)| *count != (0, 0)).collect();
        folders.sort_by_key(|(folder, count)| (std::cmp::Reverse(count.0 + count.1), *folder));
        let folders =
            folders.iter().take(30).map(|(folder, (sources, headers))| format!("{folder} {sources}/{headers}"));
        let folders = folders.collect::<Vec<_>>().join(", ");
        Trouble::new("source_unfit")
            .with(format!("{why} {self} has these folders, with how many sources and headers: {folders}."))
    }

    /// The files that are to be compiled, out of all that there are.
    fn choose(&self, files: &[&str]) -> Result<Vec<String>, Trouble> {
        for folder in self.include.iter().filter(|folder| *folder != ".") {
            if !files.iter().any(|file| file.strip_prefix(&**folder).is_some_and(|rest| rest.starts_with('/'))) {
                return Err(self.unfit(&format!("There is no folder {folder}."), files));
            }
        }
        let sources: Vec<_> = files.iter().filter(|file| is_source(file)).collect();
        let mut chosen = BTreeSet::new();
        for pattern in self.files.iter().filter(|pattern| !pattern.starts_with('!')) {
            let before = chosen.len();
            let mut found = sources.iter().filter(|file| is_like(pattern, file)).peekable();
            if found.peek().is_none() {
                return Err(self.unfit(&format!("No source is called like {pattern}."), files));
            }
            chosen.extend(found.map(|file| (**file).to_owned()));
            debug_assert!(chosen.len() >= before);
        }
        for pattern in self.files.iter().filter_map(|pattern| pattern.strip_prefix('!')) {
            chosen.retain(|file| !is_like(pattern, file));
        }
        if chosen.len() > COMPILED {
            let why = format!("These are {} sources, and at most {COMPILED} are compiled.", chosen.len());
            return Err(self.unfit(&why, files));
        }
        if chosen.is_empty() && !self.files.is_empty() {
            return Err(self.unfit("Nothing is left to compile.", files));
        }
        Ok(chosen.into_iter().collect())
    }
}

/// What `source.py` has found out about it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Facts {
    commit: String,
    /// The files with the terms that it comes under.
    terms: Vec<String>,
    left_out: usize,
}

/// How the remarks of the compiler end that are about numbers. Another `long` is behind most of them. Whatever else it says is about
/// how people like to write.
const REMARKS: [&str; 7] = [
    "[-Wformat=]",
    "[-Wshift-count-overflow]",
    "[-Wshift-count-negative]",
    "[-Woverflow]",
    "[-Wpointer-to-int-cast]",
    "[-Wint-to-pointer-cast]",
    "due to limited range of data type [-Wtype-limits]",
];
/// So many of them are told.
const TOLD: usize = 5;

/// What gives other numbers here than where most of this source code was written.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Doubts {
    /// The files that use `long`, and those that use rand().
    long: BTreeSet<String>,
    rand: BTreeSet<String>,
    remarks: Vec<String>,
    /// How many remarks there were in all.
    all: usize,
}

impl Doubts {
    fn look(&mut self, tree: &Path, files: BTreeSet<String>) {
        for file in files {
            let Ok(text) = fs::read(tree.join(&file)) else { continue };
            let odd = Odd::of(&String::from_utf8_lossy(&text));
            if odd.has_rand {
                self.rand.insert(file.clone());
            }
            if !odd.long.is_empty() {
                self.long.insert(file);
            }
        }
    }
}

/// One library that is ready for a program. Nobody removes it as long as this exists.
pub struct Brought {
    origin: Origin,
    facts: Facts,
    /// SHA-256 and size of what GitHub has handed out.
    archive: (String, u64),
    tree: Held,
    files: Vec<String>,
    built: Option<Held>,
    doubts: Doubts,
    /// What the compiler was told about it, for the record.
    told: Value,
}

impl Brought {
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Where the source code is.
    pub fn tree(&self) -> PathBuf {
        self.tree.folder.join("tree")
    }

    /// That is in here, with what Lemma knows about it.
    pub fn folder(&self) -> &Path {
        &self.tree.folder
    }

    pub fn include(&self) -> impl Iterator<Item = PathBuf> {
        let tree = self.tree();
        self.origin.include.iter().map(move |folder| if folder == "." { tree.clone() } else { tree.join(folder) })
    }

    /// What was compiled. There is nothing if it is headers and no more.
    pub fn library(&self) -> Option<&Path> {
        self.built.as_ref().map(|built| &*built.folder)
    }

    /// Everything about it that a program depends on.
    pub fn about(&self) -> Value {
        json!([self.tree.list, self.origin.include, self.origin.defines, self.built.as_ref().map(|built| &built.list)])
    }

    /// The same for the record of a program that has used it.
    pub fn record(&self) -> Value {
        json!({"repository": self.origin.repository, "revision": self.origin.revision, "commit": self.facts.commit,
            "archive": self.archive.0, "files": self.files, "include": self.origin.include, "defines": self.origin.defines,
            "terms": self.facts.terms, "left_out": self.facts.left_out, "compiled": self.told})
    }

    /// What somebody has to know who relies on its numbers. The program has read these files of it.
    pub fn notes(&self, read: BTreeSet<String>) -> String {
        let (name, mut doubts, mut notes) = (&self.origin.repository, self.doubts.clone(), String::new());
        doubts.look(&self.tree(), read);
        if let Some(first) = doubts.long.first() {
            let count = match doubts.long.len() {
                1 => format!("in its file {first}"),
                count => format!("in {count} of its files, such as {first}"),
            };
            notes += &format!(
                "Note of Lemma: the source code {name} uses `long` {count}. That has 32 bits here and 64 on Linux, so its large numbers \
                    can be wrong.\n"
            );
        }
        if !doubts.rand.is_empty() {
            notes += &format!(
                "Note of Lemma: the source code {name} uses rand(), which gives at most 32767 here and 2147483647 on Linux.\n"
            );
        }
        if doubts.all > 0 {
            let count = match doubts.all - doubts.remarks.len() {
                0 => String::new(),
                more => format!(", and {more} more like these"),
            };
            notes += &format!("The compiler about {name}{count}:\n{}\n", doubts.remarks.join("\n"));
        }
        notes
    }

    /// With the beginning of the commit. The record of a program has all of it.
    pub fn title(&self) -> String {
        let commit = self.facts.commit.get(..12).unwrap_or_default();
        if self.origin.is_commit() { self.origin.to_string() } else { format!("{} (commit {commit})", self.origin) }
    }

    /// Under which terms it comes, as far as Lemma can tell.
    pub fn terms(&self) -> String {
        match &*self.facts.terms {
            [] => "Lemma has found no file with its terms.".into(),
            terms => format!("Its terms are in {}, in {}", terms.join(", "), self.tree().display()),
        }
    }
}

/// How all of them are compiled for one program.
pub struct Way<'a> {
    pub tools: &'a Tools,
    /// What the compiler gets for C, and for C++.
    pub options: [Vec<String>; 2],
}

/// What was downloaded and compiled for a program.
#[derive(Default)]
pub struct Cost {
    pub got: (usize, u64),
    pub time: Duration,
}

pub struct Sources {
    depot: Depot,
}

impl Sources {
    /// Reads nothing yet.
    pub fn new(install: Arc<Install>, home: &Path) -> Self {
        Self { depot: Depot::shelf(install, home.join("tools").join("sources")) }
    }

    /// Whether it is here, so that nobody at GitHub hears of it.
    pub fn has(&self, origin: &Origin) -> bool {
        with_tree(origin, None, |part| self.depot.has(part))
    }

    /// The same as [`Depot::sort_out`] for this repository.
    pub fn sort_out(&self, origin: &Origin, halt: &Halt) -> Result<(), Trouble> {
        self.depot.sort_out(&origin.name(), halt)
    }

    pub fn kept(&self) -> Vec<Kept> {
        self.depot.kept()
    }

    pub fn folder(&self) -> &Path {
        self.depot.folder()
    }

    /// Removes everything of this repository, or of all of them, and what their tags have meant. See [`Depot::remove`].
    pub fn remove(&self, repository: Option<&str>) -> std::io::Result<Option<bool>> {
        let name = repository.map(|repository| repository.replace('/', ".").to_ascii_lowercase());
        let mut done = self.depot.remove(name.as_deref())?;
        for entry in fs::read_dir(self.tags()).into_iter().flatten().flatten() {
            let is_it = || read_json::<Tag>(&entry.path()).is_none_or(|tag| Some(&tag.name) == name.as_ref());
            if done.is_some() && (name.is_none() || is_it()) {
                fs::remove_file(entry.path())?;
                done = Some(true);
            }
        }
        Ok(done)
    }

    /// The commits that tags have meant here.
    fn tags(&self) -> PathBuf {
        self.folder().join("tags")
    }

    /// Finds these or gets them, and compiles what is not compiled yet. Each of them can use those before it. Whatever is not here
    /// is only downloaded if somebody has agreed to that.
    pub fn prepare(
        &self,
        wanted: &[Origin],
        is_agreed: bool,
        way: &Way<'_>,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<(Vec<Brought>, Cost), Miss> {
        let (mut all, mut cost) = (Vec::<Brought>::new(), Cost::default());
        for origin in wanted {
            let was_here = self.has(origin);
            // Whoever has agreed to something that is here has not agreed that GitHub hears of it.
            let mut one = self.get(origin, is_agreed && !was_here, halt, tell)?;
            if !was_here {
                cost.got = (cost.got.0 + 1, cost.got.1 + one.archive.1);
            }
            let files = one.tree.files().ok_or_else(|| Trouble::new("tool_unpacked"))?;
            let files: Vec<_> = files.keys().filter_map(|name| name.strip_prefix("tree/")).collect();
            one.files = origin.choose(&files)?;
            if !one.files.is_empty() {
                let (built, time) = self.compile(&one, &all, way, halt, tell)?;
                one.doubts = read_json(&built.folder.join(DOUBTS)).ok_or_else(|| Trouble::new("tool_unpacked"))?;
                let around = Around::new(way.tools, Some(&one), &all, one.folder()).told();
                one.told = json!({"c": way.options[0], "c++": way.options[1], "around": around, "list": built.list});
                (one.built, cost.time) = (Some(built), cost.time + time);
            }
            all.push(one);
        }
        Ok((all, cost))
    }

    /// The source code alone. Unless somebody has agreed to a download, it has to be here.
    pub fn get(&self, origin: &Origin, is_agreed: bool, halt: &Halt, tell: Tell<'_>) -> Result<Brought, Trouble> {
        // Nobody at GitHub tells capital letters from small ones in the name of a repository. In a tag they do.
        let tag = format!("{}@{}", origin.name(), origin.revision);
        let place = self.tags().join(format!("{}.json", hex(&sum(&mut tag.as_bytes()).map_err(storage)?[..12])));
        let known = if origin.is_commit() || matches!(place.try_exists(), Ok(false)) {
            None
        } else {
            // Without this file, Lemma would take whatever the tag means now for what it has always meant.
            let is_it = |tag: &Tag| {
                tag.name == origin.name() && tag.tag == origin.revision && Origin::is_whole_commit(&tag.commit)
            };
            let tag = read_json::<Tag>(&place).filter(is_it);
            Some(tag.ok_or_else(|| Trouble::new("tag_damaged").with(format!("It is {origin}.")))?.commit)
        };
        let tree = with_tree(origin, known.as_deref(), |part| match self.depot.find(part, halt)? {
            Some(held) => Ok(held),
            None if !is_agreed => Err(Trouble::new("source_changed")),
            None => self.has_room().and_then(|()| self.depot.prepare(part, halt, tell)),
        });
        let tree = tree.map_err(|trouble| {
            // Every other tool has to be where it was. Somebody can only have thought that this one is.
            let is_unknown = trouble.code == "tool_gone";
            if is_unknown { Trouble::new("source_unknown").with(format!("It is {origin}.")) } else { trouble }
        })?;
        let read = |name: &str| read_json(&tree.folder.join(name));
        let facts = read_json::<Facts>(&tree.folder.join("about.json"));
        let (Some(facts), Some(archive)) =
            (facts, read("archive.json").and_then(|it: Value| Some((it[0].as_str()?.to_owned(), it[1].as_u64()?))))
        else {
            return Err(Trouble::new("tool_unpacked"));
        };
        if !origin.is_commit() && known.is_none() {
            let tag = Tag { name: origin.name(), tag: origin.revision.clone(), commit: facts.commit.clone() };
            fs::create_dir_all(self.tags()).map_err(storage)?;
            let new = self.tags().join(format!("{}.new", std::process::id()));
            fs::write(&new, serde_json::to_vec_pretty(&tag).unwrap_or_default()).map_err(storage)?;
            rename(&new, &place).map_err(storage)?;
        }
        let (origin, doubts) = (origin.clone(), Doubts::default());
        Ok(Brought { origin, facts, archive, tree, files: Vec::new(), built: None, doubts, told: Value::Null })
    }

    fn has_room(&self) -> Result<(), Trouble> {
        let here: u64 = self.kept().iter().map(|one| one.bytes).sum();
        if here <= KEPT {
            return Ok(());
        }
        Err(Trouble::new("library_large").with(format!(
            "All source code with what was compiled of it takes more than {}. `lemma tools` shows it, and `lemma tools remove \
                OWNER/NAME` makes room.",
            size(KEPT)
        )))
    }

    /// Finds what was made of exactly these files in exactly this way, or makes it. Also says how long that has taken.
    fn compile(
        &self,
        one: &Brought,
        others: &[Brought],
        way: &Way<'_>,
        halt: &Halt,
        tell: Tell<'_>,
    ) -> Result<(Held, Duration), Miss> {
        let others_about: Vec<_> = others.iter().map(Brought::about).collect();
        // What was compiled for this processor stays, and the processor can be another one some day.
        let is_native = way.options[1].iter().any(|option| option == "-march=native");
        let about = json!({"tree": one.tree.list, "files": one.files, "include": one.origin.include,
            "defines": one.origin.defines, "options": way.options, "tools": way.tools.about(), "others": others_about,
            "processor": is_native.then(processor)});
        let (about, start) = (about.to_string(), Instant::now());
        let (why, title) = (Mutex::new(None), format!("{}, compiled", one.origin));
        let part = Part {
            name: &one.origin.name(),
            title: &title,
            version: &format!("{}-library", one.origin.version()),
            terms: "",
            from: FROM,
            pieces: &[],
            recipe: &[&about],
            make: &|making| {
                make(making, one, others, way).map_err(|miss| match miss {
                    Miss::Trouble(trouble) => trouble,
                    end => {
                        *lock(&why) = Some(end);
                        Trouble::new("tool_unpacked")
                    }
                })
            },
            unpacked: 256 << 20,
            is_vast: false,
            is_layer: false,
        };
        let is_there = self.depot.has(&part);
        if !is_there {
            self.has_room()?;
        }
        let done = self.depot.prepare(&part, halt, tell);
        let time = if is_there { Duration::ZERO } else { start.elapsed() };
        match (done, lock(&why).take()) {
            (Ok(held), _) => Ok((held, time)),
            (Err(_), Some(Miss::End(mut end, said))) => {
                if end.outcome == "not_compiled" {
                    end.about = format!(
                        "The source code of {} does not compile like this. See stderr. Nothing of the program has run.",
                        one.origin
                    );
                }
                end.time = time;
                Err(Miss::End(end, said))
            }
            (Err(trouble), _) => Err(trouble.into()),
        }
    }
}

/// What a tag has meant when somebody asked for it for the first time.
#[derive(Serialize, Deserialize)]
struct Tag {
    /// See [`Origin::name`].
    name: String,
    tag: String,
    commit: String,
}

/// The part of the depot that the source code itself is. Nobody knows its SHA-256 before it is here, but somebody can know which
/// commit the tag was.
fn with_tree<T>(origin: &Origin, known: Option<&str>, work: impl FnOnce(&Part<'_>) -> T) -> T {
    let (name, version, title) = (origin.name(), origin.version(), origin.to_string());
    let (file, url) = (format!("{name}-{version}.tar.gz"), origin.url());
    work(&Part {
        name: &name,
        title: &title,
        version: &version,
        terms: "",
        from: FROM,
        pieces: &[Piece { file: &file, url: &url, onward: &[], bytes: DOWNLOAD, sha256: None }],
        recipe: &[SOURCE],
        make: &|making| unpack(making, origin, known, &file),
        unpacked: UNPACKED,
        is_vast: false,
        is_layer: false,
    })
}

fn unpack(making: &Making<'_>, origin: &Origin, known: Option<&str>, file: &str) -> Result<(), Trouble> {
    let Making { install, input, files, scratch, halt, .. } = *making;
    let archive = input.join(file);
    let about = |archive: &Path| {
        let mut file = fs::File::open(archive)?;
        Ok(json!([hex(&sum(&mut file)?), file.metadata()?.len()]))
    };
    let about = about(&archive).map_err(storage)?;
    fs::write(input.join("source.py"), SOURCE).map_err(storage)?;
    let commit = if origin.is_commit() { &*origin.revision } else { "-" };
    let words = ["source.py", file].map(|name| input.join(name).to_string_lossy().into_owned());
    let more = [files.to_string_lossy().into_owned(), commit.into(), UNPACKED.to_string(), FILES.to_string()];
    let limits = Limits {
        wall_ms: 300_000,
        cpu_ms: 300_000,
        memory: MEMORY,
        processes: 2,
        output: 64 << 10,
        disk: UNPACKED + (64 << 20),
        files: 2 * FILES as u64,
    };
    let ran = script(install, "source", &[&words[..], &more].concat(), input, &[files, scratch], limits, halt)?;
    match ran.code {
        Some(LARGE) => Err(Trouble::new("library_large").with(format!("It is the source code of {origin}."))),
        Some(OTHER) => Err(Trouble::new("tool_damaged").with(format!("It is the source code of {origin}."))),
        _ => has_done(&ran, halt),
    }?;
    let found = read_json::<Facts>(&files.join("about.json")).ok_or_else(|| Trouble::new("tool_unpacked"))?.commit;
    if let Some(known) = known.filter(|known| **known != *found) {
        return Err(Trouble::new("source_moved").with(format!(
            "It was {origin}, which is commit {found} now and was {known} before. To go on with one of them, name that commit as \
                `revision`."
        )));
    }
    fs::write(files.join("archive.json"), about.to_string()).map_err(storage)
}

/// Some sources that the compiler gets at once. Each becomes an object in this folder, and no two have the same name.
struct Batch<'a> {
    folder: PathBuf,
    is_c: bool,
    files: Vec<&'a str>,
}

/// Which file is compiled with which others.
fn batches<'a>(files: &'a [String], root: &Path) -> Vec<Batch<'a>> {
    let mut left: Vec<_> = files.iter().map(|file| &**file).collect();
    let mut all = Vec::new();
    while !left.is_empty() {
        let (mut names, mut later) = (HashMap::<String, usize>::new(), Vec::new());
        let mut now: [Vec<&str>; 2] = Default::default();
        for file in left {
            match names.insert(object(file).to_ascii_lowercase(), 1) {
                None => now[usize::from(file.ends_with(".c"))].push(file),
                Some(_) => later.push(file),
            }
        }
        for (is_c, files) in [(false, &now[0]), (true, &now[1])] {
            for files in files.chunks(TOGETHER) {
                all.push(Batch { folder: root.join(all.len().to_string()), is_c, files: files.to_vec() });
            }
        }
        left = later;
    }
    all
}

/// What the compiler calls the object of this source.
fn object(file: &str) -> String {
    let name = file.rsplit_once('/').map_or(file, |(_, name)| name);
    format!("{}.o", name.rsplit_once('.').map_or(name, |(name, _)| name))
}

/// Compiles all of its sources and puts them into one library.
fn make(making: &Making<'_>, one: &Brought, others: &[Brought], way: &Way<'_>) -> Result<(), Miss> {
    let Making { install, files, scratch, halt, tell, .. } = *making;
    let (link, objects) = (scratch.join("link"), scratch.join("objects"));
    for folder in [&link, &objects] {
        fs::create_dir(folder).map_err(storage)?;
    }
    let batches = batches(&one.files, &objects);
    for batch in &batches {
        fs::create_dir(&batch.folder).map_err(storage)?;
    }
    let Some(first) = batches.first() else { return Ok(()) };
    // From each of these folders to anything else it is as far as from the first one.
    let around = Around::new(way.tools, Some(one), others, &first.folder);
    let from_here = |path: &Path| relative(&first.folder, path).unwrap_or_else(|| path.to_string_lossy().into_owned());
    fs::write(link.join("compile.txt"), &around.options).map_err(storage)?;
    let (options, tree) = (format!("@{}", from_here(&link.join("compile.txt"))), slashes(&one.tree()));
    let (next, bytes, end) = (AtomicUsize::new(0), AtomicU64::new(0), Instant::now() + PATIENCE);
    let heard = Mutex::new(BTreeSet::new());
    // As soon as one of them fails, the others are of no use any more.
    let ((halt, _both), first) = (halt.child(), Mutex::new(None));
    let halt = &halt;
    let compile = |batch: &Batch<'_>| {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u64;
        let mut words = way.options[usize::from(!batch.is_c)].clone();
        words.extend([options.clone(), "-MD".into()]);
        words.extend(batch.files.iter().map(|file| format!("{tree}/{file}")));
        let limits = Limits {
            wall_ms: left.max(1),
            cpu_ms: 2 * left.max(1),
            memory: 2 << 30,
            processes: 4,
            output: 16 << 20,
            disk: 512 << 20,
            files: 1_000,
        };
        let errand = Errand {
            id: "compile",
            program: &around.kit.join("bin").join(if batch.is_c { "gcc.exe" } else { "g++.exe" }),
            words,
            readable: around.readable.iter().map(PathBuf::as_path).chain([&*link]).collect(),
            writable: vec![&batch.folder],
            limits,
        };
        let ran = sandbox::carry(install, errand, halt, Exits::default()).map_err(storage)?;
        let is_warning = |remark: &String| remark.contains(": warning: ");
        match step(ran, &around.hidden, false, halt) {
            Ok(said) => {
                let lines = remarks(&said).into_iter().filter(is_warning);
                let lines = lines
                    .filter_map(|remark| remark.lines().find(|line| line.contains(": warning: ")).map(str::to_owned));
                lock(&heard).extend(lines.filter(|line| REMARKS.iter().any(|end| line.ends_with(end))));
            }
            // Only what is an error helps anybody then.
            Err(Miss::End(end, said)) => {
                let errors = remarks(&said).into_iter().filter(|remark| !is_warning(remark));
                return Err(Miss::End(end, errors.collect::<String>().into_bytes()));
            }
            Err(miss) => return Err(miss),
        }
        let made =
            fs::read_dir(&batch.folder).map_err(storage)?.flatten().filter_map(|one| Some(one.metadata().ok()?.len()));
        let made = made.sum::<u64>();
        if bytes.fetch_add(made, Ordering::Relaxed) + made > OBJECTS {
            let about = format!("What the compiler makes of {} has more than {}.", one.origin, size(OBJECTS));
            return Err(Trouble::new("library_large").with(about).into());
        }
        Ok(())
    };
    let lane = |said: mpsc::Sender<usize>| {
        while let Some(batch) = batches.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(miss) = compile(batch) {
                next.store(batches.len(), Ordering::Relaxed);
                // The first one says why. But if something could not be ended, everybody has to hear of it.
                let is_grave = matches!(&miss, Miss::Trouble(trouble) if trouble.code == "cleanup");
                let mut first = lock(&first);
                if first.is_none() || is_grave {
                    *first = Some(miss);
                }
                halt.cancel.trip();
                return;
            }
            let _ = said.send(batch.files.len());
        }
    };
    let say = |done| tell(Step::Building { name: one.origin.repository.clone(), done, all: one.files.len() });
    say(0);
    let lanes = std::thread::available_parallelism().map_or(1, |all| all.get() / 2).clamp(1, LANES);
    std::thread::scope(|scope| {
        let (said, news) = mpsc::channel();
        for _ in 0..lanes {
            let (said, lane) = (said.clone(), &lane);
            scope.spawn(move || lane(said));
        }
        drop(said);
        let mut done = 0;
        for count in news {
            done += count;
            say(done);
        }
    });
    if let Some(miss) = lock(&first).take() {
        return Err(miss);
    }
    let mut doubts = Doubts::default();
    let mut read: BTreeSet<_> = one.files.iter().cloned().collect();
    read.extend(batches.iter().flat_map(|batch| has_read(&batch.folder, &tree)));
    doubts.look(&one.tree(), read);
    let heard = std::mem::take(&mut *lock(&heard));
    doubts.all = heard.len();
    doubts.remarks = heard.into_iter().take(TOLD).map(|line| line.chars().take(300).collect()).collect();
    fs::write(files.join(DOUBTS), serde_json::to_vec(&doubts).unwrap_or_default()).map_err(storage)?;
    let mut all = String::new();
    for batch in &batches {
        for file in &batch.files {
            let object = batch.folder.join(object(file));
            let way = relative(files, &object).filter(|_| object.is_file()).ok_or_else(|| Trouble::new("storage"))?;
            all += &format!("\"{way}\"\n");
        }
    }
    fs::write(link.join("objects.txt"), all).map_err(storage)?;
    let list = relative(files, &link.join("objects.txt")).ok_or_else(|| Trouble::new("storage"))?;
    let errand = Errand {
        id: "archive",
        program: &around.kit.join("bin").join("ar.exe"),
        // Nothing in it says when or by whom it was made.
        words: vec!["qcsD".into(), LIBRARY.into(), format!("@{list}")],
        readable: vec![&around.kit, &link, &objects],
        writable: vec![files],
        limits: Limits {
            wall_ms: 120_000,
            cpu_ms: 120_000,
            memory: MEMORY,
            processes: 2,
            output: 64 << 10,
            disk: 1 << 30,
            files: 100,
        },
    };
    Ok(has_done(&sandbox::carry(install, errand, halt, Exits::default()).map_err(storage)?, halt)?)
}

/// What the library is called in its folder, and what is told about it.
pub const LIBRARY: &str = "library.a";
const DOUBTS: &str = "doubts.json";

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(files: &[&str], include: &[&str], defines: &[&str]) -> Origin {
        let text = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect();
        let (repository, revision) = ("arminbiere/cadical".into(), "rel-2.2.1".into());
        Origin { repository, revision, files: text(files), include: text(include), defines: text(defines) }
    }

    #[test]
    fn nobody_can_ask_for_anything_but_a_repository_and_files_in_it() {
        for text in ["arminbiere/cadical@rel-2.2.1", "a/b.c_d-e@v1/2", "A-1/x@4198d817d0dcde5b1240eefbff70b555b7df2af9"]
        {
            assert!(Origin::read(text).is_some(), "{text}");
        }
        for text in [
            "cadical@1",
            "a/b",
            "a/b@",
            "a/b/c@1",
            "a/..@1",
            "-a/b@1",
            "a/b@../x",
            "a/b@-x",
            "a/b@x y",
            "a/b@x?y=1",
            "a/b@x#y",
            "https://example.org/a@1",
            "a.b/c@1",
            "a/b@/x",
            "a/b@x//y",
            "a/b@x/",
            "a/b%2f@x",
            "a/b@é",
            "a\\b/c@1",
            "a/b@.x",
        ] {
            assert_eq!(Origin::read(text), None, "{text}");
        }
        assert_eq!(Origin::read("A/B@v1").unwrap().url(), "https://codeload.github.com/A/B/tar.gz/refs/tags/v1");
        let commit = "4198d817d0dcde5b1240eefbff70b555b7df2af9";
        let url = Origin::read(&format!("a/b@{commit}")).unwrap().url();
        assert_eq!(url, format!("https://codeload.github.com/a/b/tar.gz/{commit}"));
        for (files, include, defines) in [
            (
                &["src/*.cpp", "!src/main.cpp"][..],
                &["."][..],
                &["A", "_B=1", "V=\"1.2 beta\"", "C=-3", "D=", "E=1.5e+3"][..],
            ),
            (&["a b/c.c"], &["src", "a/b"], &[]),
        ] {
            assert!(origin(files, include, defines).is_sound());
        }
        for (files, include, defines) in [
            (&["../x.c"][..], &[][..], &[][..]),
            (&["/x.c"], &[], &[]),
            (&["C:/x.c"], &[], &[]),
            (&["a\\b.c"], &[], &[]),
            (&["a\"b.c"], &[], &[]),
            (&["./x.c"], &[], &[]),
            (&[], &["../x"], &[]),
            (&[], &["*"], &[]),
            (&[], &[], &["1A"]),
            (&[], &[], &["A(x)=1"]),
            (&[], &[], &["A=\"x"]),
            (&[], &[], &["A=x\" -include \"y"]),
            (&[], &[], &["A=1\n-fplugin=x"]),
            (&[], &[], &["A=x y"]),
            (&[], &[], &["A=\"\\\\\""]),
            (&[], &[], &[""]),
        ] {
            assert!(!origin(files, include, defines).is_sound(), "{files:?} {include:?} {defines:?}");
        }
    }

    #[test]
    fn a_star_stands_for_a_part_of_one_name() {
        for (pattern, name, is_it) in [
            ("src/*.cpp", "src/a.cpp", true),
            ("src/*.cpp", "src/.cpp", true),
            ("src/*.cpp", "src/a/b.cpp", false),
            ("src/*.cpp", "src/a.cppx", false),
            ("*/*.c", "a/b.c", true),
            ("a*b*c.c", "aXbYbZc.c", true),
            ("a*b*c.c", "aXc.c", false),
            ("a.c", "a.c", true),
            ("a.c", "A.c", false),
            ("*", "ä.c", true),
            ("**x**.c", "axb.c", true),
            ("a*b*c.c", "abc.c", true),
            ("a*bc*c.c", "abc.c", false),
            ("*aba*aba", "ababa", false),
            ("*aba*aba", "xabaaba", true),
            ("a*a", "a", false),
        ] {
            assert_eq!(is_like(pattern, name), is_it, "{pattern} {name}");
        }
        // Whoever goes back at every star is still at it next year.
        assert!(!is_like(&("*a".repeat(90) + "x.c"), &("a".repeat(240) + ".c")));
    }

    #[test]
    fn whoever_names_the_wrong_files_hears_which_there_are() {
        let files = ["src/a.cpp", "src/b.cpp", "src/b.hpp", "src/main.cpp", "test/t.c", "LICENSE", "x/y/z.h"];
        let chosen = |files_of: &[&str], include: &[&str]| origin(files_of, include, &[]).choose(&files);
        assert_eq!(
            chosen(&["src/*.cpp", "!src/main.cpp", "src/a.cpp"], &["src", "x"]).unwrap(),
            ["src/a.cpp", "src/b.cpp"]
        );
        assert!(chosen(&[], &["x/y", "."]).unwrap().is_empty());
        for (files, include, why) in [
            (&["source/*.cpp"][..], &[][..], "No source is called like source/*.cpp."),
            (&["src/*.hpp"], &[], "No source is called like src/*.hpp."),
            (&["src/a.cpp", "!src/a.cpp"], &[], "Nothing is left to compile."),
            (&["src/a.cpp"], &["include"], "There is no folder include."),
        ] {
            let trouble = chosen(files, include).unwrap_err();
            let rest = " arminbiere/cadical rel-2.2.1 has these folders, with how many sources and headers: src 3/1, test 1/0, x/y 0/1.";
            assert_eq!((trouble.code, trouble.more), ("source_unfit", format!("{why}{rest}")));
        }
        let many: Vec<_> = (0..401).map(|at| format!("{at}.c")).collect();
        let many: Vec<_> = many.iter().map(String::as_str).collect();
        assert!(origin(&["*.c"], &[], &[]).choose(&many).unwrap_err().more.starts_with("These are 401 sources"));
        assert_eq!(origin(&["*.c"], &[], &[]).choose(&many[1..]).unwrap().len(), 400);
    }

    #[test]
    fn no_object_takes_the_place_of_another_one() {
        let files: Vec<_> = ["a/x.c", "a/y.c", "b/x.cpp", "b/X.c", "c/x.c", "z.cc", "1.c", "2.c", "3.c", "4.c", "5.c"]
            .map(str::to_owned)
            .into();
        let all = batches(&files, Path::new("o"));
        let mut seen = BTreeSet::new();
        for batch in &all {
            assert!(batch.files.len() <= TOGETHER && !batch.files.is_empty());
            for file in &batch.files {
                assert_eq!(batch.is_c, file.ends_with(".c"));
                assert!(seen.insert(batch.folder.join(object(file).to_ascii_lowercase())), "{file}");
            }
        }
        assert_eq!(seen.len(), files.len());
    }
}
