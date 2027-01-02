//! Lean and Mathlib: what they consist of, how somebody gets them, and what of them is here.
//!
//! Only `lemma tools add` ever downloads any of this. Mathlib is thousands of small files, one for each of its modules, and
//! whoever needs a few of them gets those and what they import. What is added later lies beside what is there, and Lean gets the
//! place of every single module, so nobody has to put them into one folder.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use lemma_exec::place::{Lock, real, remove, sum};
use lemma_exec::supervise::Exits;
use serde_json::{Map, Value, json};

use crate::compute::cpp::{has_done, unpacked};
use crate::compute::depot::{About, Depot, Held, Making, Part, Piece, State, Tell, storage, wait};
use crate::compute::sandbox::{self, Errand, Install, Limits, hex, measured, write_list};
use crate::compute::{Halt, Trouble, size};

const ARCHIVE: &str = "lean-4.37.1-windows.tar.zst";
/// SHA-256 of the list of what is taken out of it, with the hashes of its programs and the sizes of everything else.
const LISTING: &str = "9fc68cbff0d2450d148aee59d6a839fff3fb2812a90d17e39672a89f5b04acd7";
const TOOLCHAIN: &str = include_str!("toolchain.py");
const LIBRARY: &str = include_str!("library.py");

pub const LEAN: Part = Part {
    name: "lean",
    title: "Lean 4.37.1",
    version: "4.37.1",
    terms: "Lean is under the Apache License 2.0, and what comes with it under the terms in its files LICENSE and LICENSES, which stay \
        beside it. Lemma changes one file in its copy, bin/libInit_shared.dll, so that it works in the isolation. The source is at \
        https://github.com/leanprover/lean4/releases/tag/v4.37.1",
    from: "github.com",
    pieces: &[Piece {
        file: ARCHIVE,
        url: "https://github.com/leanprover/lean4/releases/download/v4.37.1/lean-4.37.1-windows.tar.zst",
        onward: &["https://release-assets.githubusercontent.com/", "https://objects.githubusercontent.com/"],
        bytes: 688_151_277,
        sha256: Some("a1e619c20898254ca487566410ff56fcaf896c8ce7e93a6dcd73119dcd66bdc1"),
    }],
    recipe: &[LISTING, TOOLCHAIN],
    make: &make_lean,
    unpacked: 2_633_285_986,
    is_vast: true,
    is_layer: false,
};

/// What people type for all of it or for a part of it.
pub const MATHLIB: &str = "mathlib";
/// The one that was built with this Lean.
pub const VERSION: &str = "4.37.1";
pub const COMMIT: &str = "58f6e1abecd1dd1ec62c854c5c1d0aa266502bcf";
/// How many modules it has with the packages that it needs, what they take to download, and what they take here.
pub const ALL: Size = Size { modules: 9_211, download: 482_608_812, unpacked: 6_492_508_408 };
const FROM: &str = "cache.mathlib.org";
const TERMS: &str = "Mathlib and the packages that come with it are under the Apache License 2.0. The source is at \
    https://github.com/leanprover-community/mathlib4/tree/v4.37.1";
/// So many modules get unpacked at once. Each is a dozen files, and no more than 50,000 may be in the sandbox.
const AT_ONCE: usize = 2_400;
/// The programs of Lean can open no file with a longer path, as most on Windows.
const PATH: usize = 259;
/// The longest name of a file of Lean, in its own folder.
const LONGEST: &str =
    r"lib\lean\Std\Tactic\BVDecide\Bitblast\BVExpr\Circuit\Lemmas\Operations\RotateRight.olean.private";
/// The longest paths of Mathlib are here while it is unpacked, and those of what comes with it have a folder more.
const BUILT: &str = r".lake\build\lib\lean";
const OTHERS: &str = r".lake\packages\LeanSearchClient";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub modules: usize,
    pub download: u64,
    pub unpacked: u64,
}

/// Whether this belongs to the Mathlib of this Lemma.
pub fn is_layer(about: &About) -> bool {
    about.name == MATHLIB && about.version == VERSION
}

/// One line of the list that comes with the Python of Lemma. `exec/known-mathlib.py` makes it and says what is in it.
#[derive(Debug, PartialEq, Eq)]
struct Module<'a> {
    name: &'a str,
    file: &'a str,
    bytes: u64,
    sha256: &'a str,
    unpacked: u64,
    /// Where in the list those are that it imports. They all come before it.
    imports: Vec<usize>,
}

/// `above` says how many lines come before this one.
fn read_module(above: usize, line: &str) -> Option<Module<'_>> {
    let mut words = line.split(' ');
    let (name, file) = (words.next()?, words.next()?);
    let (bytes, sha256, unpacked) = (words.next()?.parse().ok()?, words.next()?, words.next()?.parse().ok()?);
    let import = |word: &str| word.parse().ok().filter(|line| (1..=above).contains(line)).map(|line: usize| line - 1);
    Some(Module { name, file, bytes, sha256, unpacked, imports: words.map(import).collect::<Option<_>>()? })
}

fn read_modules(text: &str) -> Option<Vec<Module<'_>>> {
    text.lines().enumerate().map(|(above, line)| read_module(above, line)).collect()
}

/// Which modules somebody needs who imports these, or the first name that Mathlib does not have.
fn needed<'a>(modules: &[Module<'_>], names: &'a [String]) -> Result<Vec<usize>, &'a str> {
    let mut is_needed = vec![false; modules.len()];
    for name in names {
        let at = modules.iter().position(|module| module.name == name).ok_or(&**name)?;
        is_needed[at] = true;
    }
    for at in (0..modules.len()).rev() {
        if is_needed[at] {
            modules[at].imports.iter().for_each(|import| is_needed[*import] = true);
        }
    }
    Ok((0..modules.len()).filter(|at| is_needed[*at]).collect())
}

fn list(install: &Install) -> Result<String, Trouble> {
    install.whole().map_err(Trouble::new)?;
    fs::read_to_string(&install.modules).map_err(|_| Trouble::new("runtime_modified"))
}

/// What somebody would still have to download for these modules, or for all of Mathlib if there are none. Nothing if Mathlib has
/// no such module.
pub fn missing(depot: &Depot, install: &Install, names: &[String]) -> Option<Size> {
    let text = list(install).ok()?;
    let modules = read_modules(&text)?;
    let here = Library::layers(depot, &Halt::default()).ok()?;
    let needed = needed(&modules, &all_of(names)).ok()?;
    let mut size = Size::default();
    for module in needed.into_iter().map(|at| &modules[at]).filter(|module| !here.modules.contains_key(module.name)) {
        size.modules += 1;
        size.download += module.bytes;
        size.unpacked += module.unpacked;
    }
    Some(size)
}

fn all_of(names: &[String]) -> Vec<String> {
    if names.is_empty() { vec!["Mathlib".into()] } else { names.to_vec() }
}

/// Gets these modules of Mathlib and everything that they import, or all of it if there are none. Returns what is there now, for
/// people.
pub fn add(depot: &Depot, install: &Install, names: &[String], halt: &Halt, tell: Tell<'_>) -> Result<String, Trouble> {
    let lean = depot.hold(LEAN.name, &depot.home_of(&LEAN), LEAN.is_vast, halt)?;
    let Some(lean) = lean else { return Err(Trouble::new("lean_missing")) };
    let text = list(install)?;
    let modules = read_modules(&text).ok_or_else(|| Trouble::new("runtime_modified"))?;
    let names = all_of(names);
    let unknown = |name: &str| Trouble::new("module_unknown").with(format!("There is no {name} in it."));
    let needed = needed(&modules, &names).map_err(unknown)?;
    // Whoever comes later finds what the first one has got.
    let _alone = wait(halt, || Lock::new(&depot.folder().join("locks"), "add-mathlib"))?;
    depot.sort_out(MATHLIB, halt)?;
    let here = Library::layers(depot, halt)?;
    let absent: Vec<_> =
        needed.iter().map(|at| &modules[*at]).filter(|module| !here.modules.contains_key(module.name)).collect();
    fits(depot, beyond(depot.folder(), absent.iter().map(|module| module.name)))?;
    // Nobody else may be using them once these get their place.
    drop(here);
    if !absent.is_empty() {
        let files: Vec<_> = absent.iter().map(|module| format!("{}.ltar", module.file)).collect();
        let urls: Vec<_> = files.iter().map(|file| format!("https://{FROM}/mathlib4-master/f/{file}")).collect();
        let pieces: Vec<_> = absent
            .iter()
            .zip(files.iter().zip(&urls))
            .map(|(module, (file, url))| Piece {
                file,
                url,
                onward: &[],
                bytes: module.bytes,
                sha256: Some(module.sha256),
            })
            .collect();
        let part = Part {
            name: MATHLIB,
            title: &format!("Mathlib {VERSION}, {} modules", absent.len()),
            version: VERSION,
            terms: TERMS,
            from: FROM,
            pieces: &pieces,
            recipe: &[],
            make: &|making| make_mathlib(making, &lean.folder, absent.len()),
            unpacked: absent.iter().map(|module| module.unpacked).sum(),
            is_vast: true,
            is_layer: true,
        };
        drop(depot.prepare(&part, halt, tell)?);
    }
    let what = if names == ["Mathlib"] { format!("All of Mathlib {VERSION}") } else { names.join(", ") };
    Ok(format!("{what} is ready, {} modules in all.\n{TERMS}", needed.len()))
}

/// Gets Lean, or repairs it.
pub fn add_lean(depot: &Depot, halt: &Halt, tell: Tell<'_>) -> Result<(), Trouble> {
    fits(depot, over(&depot.home_of(&LEAN).join("files").join(LONGEST)))?;
    depot.sort_out(LEAN.name, halt)?;
    depot.prepare(&LEAN, halt, tell).map(drop)
}

fn fits(depot: &Depot, over: usize) -> Result<(), Trouble> {
    if over == 0 {
        return Ok(());
    }
    let folder = depot.folder().display();
    Err(Trouble::new("path_long").with(format!("{folder} would have to be {over} characters shorter.")))
}

/// By how many characters this path is too long.
fn over(path: &Path) -> usize {
    text(path).encode_utf16().count().saturating_sub(PATH)
}

/// The same for the longest one of these modules.
fn beyond<'a>(folder: &Path, names: impl Iterator<Item = &'a str>) -> usize {
    let scratch = folder.join("new").join(Depot::getting(MATHLIB)).join("scratch");
    let path = |name: &str| match name.split('.').next() == Some("Mathlib") {
        true => scratch.join(BUILT).join(name),
        false => scratch.join(OTHERS).join(BUILT).join(name),
    };
    names.map(|name| over(&path(&format!("{name}.olean.private.hash")))).max().unwrap_or_default()
}

/// Runs one of the two scripts beside this with the Python of Lemma. What it reads comes from somewhere else.
fn unpack(making: &Making<'_>, script: &str, words: Vec<String>, readable: &[&Path]) -> Result<(), Trouble> {
    let own = making.input.join("unpack.py");
    fs::write(&own, script).map_err(storage)?;
    let runtime = real(&making.install.runtime).map_err(storage)?;
    let options = ["-I", "-S", "-B", "-X", "utf8"].map(str::to_owned);
    let errand = Errand {
        id: "library",
        program: &runtime.join("python.exe"),
        words: options.into_iter().chain([text(&own)]).chain(words).collect(),
        readable: [&*runtime, making.input].into_iter().chain(readable.iter().copied()).collect(),
        writable: vec![making.scratch, making.files],
        limits: Limits {
            wall_ms: 1_800_000,
            cpu_ms: 3_600_000,
            memory: 1 << 30,
            processes: 4,
            output: 64 << 10,
            disk: (4 << 30) - 1,
            files: 50_000,
        },
    };
    let ran = sandbox::carry(making.install, errand, making.halt, Exits::default()).map_err(storage)?;
    has_done(&ran, making.halt)?;
    // The next one needs an empty one.
    remove(making.scratch);
    fs::create_dir(making.scratch).map_err(storage)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn make_lean(making: &Making<'_>) -> Result<(), Trouble> {
    let words = vec![text(&making.input.join(ARCHIVE)), text(making.files)];
    unpack(making, TOOLCHAIN, words, &[])?;
    // It is exactly what somebody has looked at before this Lemma was built.
    let found = measured(making.files, &|| making.halt.is_over()).map_err(|_| unpacked());
    making.halt.check()?;
    let listing = hex(&sum(&mut write_list(&found?).as_bytes()).map_err(storage)?);
    if listing != LISTING {
        return Err(unpacked());
    }
    // The two kernels need these, and not every Windows has them. They belong to the Python of Lemma.
    for name in ["vcruntime140.dll", "vcruntime140_1.dll"] {
        fs::copy(making.install.runtime.join(name), making.files.join("bin").join(name)).map_err(storage)?;
    }
    Ok(())
}

fn make_mathlib(making: &Making<'_>, lean: &Path, count: usize) -> Result<(), Trouble> {
    let programs = lean.join("bin");
    for (at, first) in (0..count).step_by(AT_ONCE).enumerate() {
        // Each run counts the files in its own folder only.
        let folder = making.files.join(at.to_string());
        fs::create_dir(&folder).map_err(storage)?;
        let [last, first] = [(first + AT_ONCE).min(count), first].map(|number| number.to_string());
        let making = Making { files: &folder, ..*making };
        let words = [&programs.join("leantar.exe"), making.input, &folder, making.scratch].map(text);
        unpack(&making, LIBRARY, words.into_iter().chain([first, last]).collect(), &[&programs])?;
    }
    let there = modules_in(making.files, &measured(making.files, &|| false).map_err(storage)?);
    if there.len() == count { Ok(()) } else { Err(unpacked()) }
}

/// Where a module is, but for how its files end, and which of them are there.
#[derive(Clone, Debug, Default)]
pub struct Files {
    stem: PathBuf,
    ends: BTreeSet<&'static str>,
}

/// What Lean calls the parts of a module: what everybody may know of it, what only editors need, and everything.
const PARTS: [&str; 3] = [".olean", ".olean.server", ".olean.private"];
/// What it takes to run something of it while something else is read.
const CODE: [&str; 2] = [".ir.sig", ".ir"];

impl Files {
    pub fn at(stem: PathBuf) -> Self {
        Self { stem, ends: PARTS.into_iter().chain(CODE).collect() }
    }

    /// Whether Lean has written all of it.
    pub fn is_whole(&self) -> bool {
        self.all(&PARTS).iter().chain(&self.all(&CODE)).all(|file| Path::new(file).is_file())
    }

    fn all(&self, ends: &[&str]) -> Vec<String> {
        ends.iter().filter(|end| self.ends.contains(**end)).map(|end| text(&self.stem) + end).collect()
    }
}

/// The modules in a folder with these files.
fn modules_in(folder: &Path, files: &sandbox::Files) -> BTreeMap<String, Files> {
    let mut modules = BTreeMap::<String, Files>::new();
    for name in files.keys() {
        // The first part says which run has made it, or that it belongs to Lean.
        let own = name.strip_prefix("lib/lean/").or_else(|| name.split_once('/').map(|(_, own)| own));
        let ends = PARTS.into_iter().chain(CODE);
        let Some((stem, end)) = own.and_then(|own| ends.filter_map(|end| Some((own.strip_suffix(end)?, end))).next())
        else {
            continue;
        };
        let module = modules.entry(stem.replace('/', ".")).or_default();
        module.stem = folder.join(name[..name.len() - end.len()].replace('/', "\\"));
        module.ends.insert(end);
    }
    modules
}

/// What is here. Nobody removes any of it as long as this exists.
#[derive(Default)]
pub struct Library {
    held: Vec<Held>,
    pub modules: BTreeMap<String, Files>,
}

impl Library {
    /// Only what is here of Mathlib.
    fn layers(depot: &Depot, halt: &Halt) -> Result<Self, Trouble> {
        let mut library = Self::default();
        for (home, _) in depot.all().into_iter().filter(|(_, about)| is_layer(about)) {
            // One that somebody has changed is as good as none.
            library.take(depot.hold(MATHLIB, &home, true, halt)?);
        }
        Ok(library)
    }

    /// Finds everything, or says that there is no Lean.
    pub fn open(depot: &Depot, halt: &Halt) -> Result<Self, Trouble> {
        let mut library = Self::default();
        if !library.take(depot.hold(LEAN.name, &depot.home_of(&LEAN), LEAN.is_vast, halt)?) {
            return Err(Trouble::new("lean_missing"));
        }
        let mut layers = Self::layers(depot, halt)?;
        library.held.append(&mut layers.held);
        library.modules.append(&mut layers.modules);
        Ok(library)
    }

    fn take(&mut self, held: Option<Held>) -> bool {
        let Some((held, files)) = held.and_then(|held| held.files().map(|files| (held, files))) else { return false };
        self.modules.append(&mut modules_in(&held.folder, &files));
        self.held.push(held);
        true
    }

    /// Where the programs of Lean are.
    pub fn programs(&self) -> PathBuf {
        self.held.first().map(|lean| lean.folder.join("bin")).unwrap_or_default()
    }

    /// Everything that a program needs to read of it.
    pub fn folders(&self) -> impl Iterator<Item = &Path> {
        self.held.iter().map(|held| &*held.folder)
    }

    /// The hashes of the lists of all of its files, for the record.
    pub fn lists(&self) -> (Option<&str>, Vec<&str>) {
        let mut lists = self.held.iter().map(|held| &*held.list);
        (lists.next(), lists.collect())
    }

    /// The names of what is here of Mathlib itself.
    pub fn mathlib(&self) -> impl Iterator<Item = &str> {
        self.modules.keys().map(|name| &**name).filter(|name| name.starts_with("Mathlib"))
    }

    /// Tells Lean where everything is, for a module with this name. `others` are those that are not in here. Whoever wants proofs
    /// `with_proofs` needs far more memory.
    pub fn setup(&self, name: &str, others: &[(&str, &Files)], with_proofs: bool, options: Value) -> String {
        let parts = if with_proofs { &PARTS[..] } else { &PARTS[..1] };
        let own = self.modules.iter().map(|(name, files)| (&**name, files));
        let all = own.chain(others.iter().copied());
        let all: Map<_, _> =
            all.map(|(name, files)| (name.to_owned(), json!([files.all(parts), files.all(&CODE)]))).collect();
        json!({"name": name, "isModule": true, "importArts": all, "dynlibs": [], "plugins": [], "options": options})
            .to_string()
    }
}

/// Something that is not here, and how somebody gets it.
pub struct Absent {
    pub name: &'static str,
    pub title: String,
    pub way: String,
    /// How people know the place that it comes from.
    pub from: &'static str,
    /// So many bytes come from there.
    pub download: u64,
    /// So many does it take here.
    pub unpacked: u64,
}

/// What is missing of all this. Nothing but `lemma tools add` ever gets any of it.
pub fn absent(depot: &Depot, install: &Install) -> Vec<Absent> {
    let mut absent = Vec::new();
    let way = |from: &str, download: u64, unpacked: u64, name: &str| {
        format!("{} to download from {from}, {} on the disk: `lemma tools add {name}`", size(download), size(unpacked))
    };
    if !depot.has(&LEAN) {
        let (from, download, unpacked) = (LEAN.from, LEAN.download(), LEAN.unpacked);
        let way = way(from, download, unpacked, LEAN.name);
        absent.push(Absent { name: LEAN.name, title: LEAN.title.into(), way, from, download, unpacked });
    }
    let has_some = depot.all().iter().any(|(_, about)| is_layer(about));
    // Without a part of it nobody has to look at the list.
    let left = if has_some { missing(depot, install, &[]).unwrap_or(ALL) } else { ALL };
    if left.modules > 0 {
        let title = match left.modules == ALL.modules {
            true => format!("Mathlib {VERSION}, all of its {} modules", left.modules),
            false => format!("The other {} modules of Mathlib {VERSION}", left.modules),
        };
        let way = way(FROM, left.download, left.unpacked, MATHLIB)
            + ". With names behind that, such as Mathlib.Tactic.Ring, it gets only those modules and what they need";
        let (download, unpacked) = (left.download, left.unpacked);
        absent.push(Absent { name: MATHLIB, title, way, from: FROM, download, unpacked });
    }
    absent
}

/// The same in sentences, with what is here.
pub fn state(depot: &Depot, install: &Install) -> String {
    let current = depot.kept().into_iter();
    let current = current.filter(|one| one.state == State::Current && [LEAN.name, MATHLIB].contains(&&*one.name));
    let here: Vec<_> = current.map(|one| format!("{} ({})", one.title, size(one.bytes))).collect();
    let mut text = if here.is_empty() { String::new() } else { format!("On this computer: {}.", here.join(", ")) };
    for one in absent(depot, install) {
        text += &format!("\nNot here: {}. {}.", one.title, one.way);
    }
    text.trim_start().to_owned() + "\nNothing of this ever comes by itself."
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = include_str!("../../../exec/known-mathlib.txt");

    #[test]
    fn the_list_has_everything_that_mathlib_needs_and_says_how_much_that_is() {
        let modules = read_modules(LIST).unwrap();
        let sum = |all: &[usize]| Size {
            modules: all.len(),
            download: all.iter().map(|at| modules[*at].bytes).sum(),
            unpacked: all.iter().map(|at| modules[*at].unpacked).sum(),
        };
        assert_eq!(sum(&needed(&modules, &["Mathlib".into()]).unwrap()), ALL);
        assert_eq!(sum(&(0..modules.len()).collect::<Vec<_>>()), ALL);
        let ring = sum(&needed(&modules, &["Mathlib.Tactic.Ring".into()]).unwrap());
        assert_eq!((ring.modules, ring.download / 1_000_000), (778, 71));
        assert_eq!(needed(&modules, &["Mathlib.Nothing".into()]), Err("Mathlib.Nothing"));
        for module in &modules {
            assert!(sandbox::digest(module.sha256).is_some() && u64::from_str_radix(module.file, 16).is_ok());
            assert!(module.file.len() == 16 && module.name.split('.').all(|part| !part.is_empty()));
        }
    }

    #[test]
    fn a_folder_with_a_long_path_has_no_room_for_long_names() {
        let folder = |length: usize| PathBuf::from(format!(r"C:\{}", "x".repeat(length - 3)));
        let longest = "Mathlib.Analysis.SpecialFunctions.ContinuousFunctionalCalculus.Rpow.IntegralRepresentation";
        assert_eq!(beyond(&folder(104), ["Mathlib", longest].into_iter()), 0);
        assert_eq!(beyond(&folder(106), ["Mathlib", longest].into_iter()), 2);
        assert_eq!(beyond(&folder(106), ["Mathlib"].into_iter()), 0);
        // What comes with Mathlib is in there with one more folder above it.
        let other = "x".repeat(longest.len());
        assert_eq!(beyond(&folder(104), [&*other].into_iter()), OTHERS.len() + 1);
    }

    #[test]
    fn a_list_that_makes_no_sense_is_none() {
        let line = |import: &str| format!("A 0 5 x 9\nB 1 6 y 8{import}\n");
        let modules = line(" 1");
        assert_eq!(read_modules(&modules).unwrap()[1].imports, [0]);
        // Nothing imports itself or what comes later.
        for import in [" 2", " 3", " 0", " x", "  1"] {
            assert_eq!(read_modules(&line(import)), None, "{import}");
        }
        assert_eq!(read_modules("A 0 5 x\n"), None);
    }

    #[test]
    fn the_modules_of_a_folder_are_known_by_the_names_of_its_files() {
        let names =
            ["lib/lean/Init.olean", "lib/lean/Init/Core.olean.server", "3/A/B.ir", "3/A/B.ir.sig", "bin/lean.exe"];
        let files = names.iter().map(|name| ((*name).to_owned(), ([0; 32], 1))).collect();
        let modules = modules_in(Path::new(r"C:\x"), &files);
        assert_eq!(modules.keys().collect::<Vec<_>>(), ["A.B", "Init", "Init.Core"]);
        assert_eq!(modules["A.B"].all(&CODE), [r"C:\x\3\A\B.ir.sig", r"C:\x\3\A\B.ir"]);
        assert_eq!(modules["Init.Core"].all(&PARTS), [r"C:\x\lib\lean\Init\Core.olean.server"]);
        assert!(modules["Init"].all(&CODE).is_empty());
    }
}
