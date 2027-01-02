//! Programs in C++ and C.
//!
//! A compiler reads what a model has written, so it never runs outside of the sandbox either. There are three steps, and each
//! gets only what it needs: every source becomes an object, the linker puts them together, and then the program runs in an empty
//! folder of its own. All that it can read are itself and the kept files that it has named. Which options the compiler and the
//! linker get is decided here. A model chooses among a few of them and never writes one.
//!
//! What was compiled stays as long as its question does, and nobody outside of it gets it. It is something that a model has
//! made, so before it runs again it has to be the same file, and it runs with no more rights than the first time.

#[path = "cpp/words.rs"]
pub mod words;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use lemma_exec::place::{Checked, remove, sum};
use lemma_exec::supervise::Exits;
use lemma_exec::{Status, system};
use serde::Deserialize;
use serde_json::{Value, json};

use super::depot::{Held, Making, Part, Piece, rename, storage};
use super::dll::{beside, image};
use super::ended::{self, Bounds, End, Printed, clip};
use super::lab::{Bench, Record};
use super::libraries::{Library, Ready, day};
use super::local::{Compute, DISK, FILES, PRINTED, PROCESSES, Work};
use super::project::Project;
use super::python::NO_FILES;
use super::sandbox::{self, Built, Errand, Limits, Place, Ran, folders_of, hex, list, write_list};
use super::sources::{Brought, LIBRARY, Origin, Way};
use super::{About, CODE_BYTES, CPP, Ceiling, Halt, Output, Requirement, Step, Trouble, Waiting, is_name, is_sound};
use crate::engine::Reply;
use words::Odd;

/// What every program is called here.
/// What is missing is often there, and only nobody has said so.
const NOT_NAMED: &str = "Note of Lemma: a header of the folder is only there if `files` names it, as in src/*.h.\n";
const PROGRAM: &str = "program.exe";
/// The files of the archive that are needed. The rest are editors, debuggers and the like.
const TREE: &str = include_str!("cpp/tree.txt");
/// SHA-256 of the list of these files once they are unpacked.
const LISTING: &str = "bcfbeea3da84ac3048dca064ba2bd82363ecddbc35d13ae73edc724fa533b22a";
/// Belongs to every program, and to those that are to be checked while they run.
pub const START: &str = include_str!("cpp/start.cpp");
pub const CHECKS: &str = include_str!("cpp/checks.cpp");
/// The mathematical functions that the compilers themselves do not have right.
pub const NUMBERS: &str = include_str!("cpp/numbers.cpp");
/// The compiler reads this before every source that is to be checked.
pub const CHECKED: &str = include_str!("cpp/checked.h");
const ARCHIVE: &str = "w64devkit-x64-2.12.1.7z.exe";
/// Where GCC keeps what belongs to its version.
const VERSIONS: &str = "lib/gcc/x86_64-w64-mingw32";

/// One of two compilers, and what the linker gets with it.
pub struct Kind {
    /// Where everything is, below the folder of the tool.
    pub folder: &'static str,
    mode: &'static str,
    libraries: &'static str,
}

/// Comes with nothing but itself, and what it makes needs nothing but Windows.
const PLAIN: Kind = Kind {
    folder: "w64devkit",
    mode: "-Bstatic",
    libraries: "-lstdc++exp -lstdc++ -lgomp -lnumbers -lquadmath -latomic -lmingwthrd -lmingw32 -lgcc -lmingwex -lmsvcrt -lpthread \
        -lkernel32 -ladvapi32 -lpsapi",
};

/// The one that has built all the public libraries. It has another C library than the first one, so what one of them has made
/// cannot be put together with what the other one has made. Most libraries are DLLs, and so is what they share.
pub const LINKED: Kind = Kind {
    folder: "ucrt64",
    mode: "",
    libraries: "-lstdc++exp -lstdc++ -lgomp -lnumbers -lquadmath -latomic -lmingwthrd -lmingw32 -lgcc_s -lgcc -lmingwex -lmsvcrt \
        -lpthread \
        -lkernel32 -ladvapi32 -lpsapi",
};

/// The compiler in there.
pub const GCC: &str = "16.2.0";

pub const COMPILER: Part<'static> = Part {
    name: "cpp",
    title: "C++ compiler (GCC 16.2.0 of w64devkit 2.12.1)",
    version: "2.12.1",
    terms: "GCC and binutils are under the GPL, version 3 or later. What a program gets from them has other terms: that of GCC is \
        under its Runtime Library Exception, that of MinGW-w64 under the terms in its own licenses, such as those of MIT and BSD, \
        and libquadmath, for __float128 and some functions, under the LGPL, version 2.1 or later. The source is at \
        https://github.com/skeeto/w64devkit/releases/tag/v2.12.1",
    from: "github.com",
    pieces: &[Piece {
        file: ARCHIVE,
        url: "https://github.com/skeeto/w64devkit/releases/download/v2.12.1/w64devkit-x64-2.12.1.7z.exe",
        onward: &["https://release-assets.githubusercontent.com/", "https://objects.githubusercontent.com/"],
        bytes: 69_548_888,
        sha256: Some("4b83a2d99084cd47a63d7845cfcf6cb21423a2b941ef59f7b17d152d82e3333a"),
    }],
    recipe: &[LISTING, START, CHECKS, CHECKED, NUMBERS],
    make: &make,
    unpacked: 147 << 20,
    is_vast: false,
    is_layer: false,
};

const UNREADABLE: &str = "Not run. This takes 1 to 16 `files`, together not longer than 256 KiB, each with a plain name that ends in \
    .cpp, .cc, .cxx, .c, .h or .hpp, at least one of them no header. `standard` is c++17, c++20 or c++23, `build` is fast, native \
    or checked, `memory_gb` is at least 1. `libraries` are names such as gmp or eigen3>=3.4, at most 16. `sources` are at most 4, \
    each with a `repository` such as arminbiere/cadical, a tag or a whole commit as `revision`, and `files`, `include` and `defines` \
    without absolute paths, `..` or options.";

const TWO_VALUES: &str = "Not run. Two of the `defines` have the same name and different values. The program gets those of all `sources`, \
    and it can have only one of them. Give both the same value, or leave one out and put it into a file of your own that has \
    #define and then includes the source.";

/// Lets `printf` have a `long double` as this compiler does. The one of Windows would print another number, without a word.
const PRINTF: &str = "-D__USE_MINGW_ANSI_STDIO=1";

const SOURCES: [&str; 4] = [".cpp", ".cc", ".cxx", ".c"];
const HEADERS: [&str; 2] = [".h", ".hpp"];

/// What OpenBLAS says if it does not get the memory that it wants.
const BLAS: &[u8] = b"OpenBLAS error: Memory allocation";
/// So much may the programs of one question take that are kept in case one of them runs again.
const BUILT: u64 = 1 << 30;

/// Windows does not start a program that is larger than this, with everything that is there from the beginning.
const LARGEST: u64 = 1_900 << 20;
/// From this size on, the file of a program says that it is smaller, because it has 32 bits for that.
const ROUND: u64 = 1 << 32;
/// The compiler tells of every variable from this size on.
const LARGE: u64 = 64 << 20;

/// How long one source may take, and what the compiler may use for that.
const COMPILING: Limits = Limits {
    wall_ms: 120_000,
    cpu_ms: 240_000,
    memory: 2 << 30,
    // The driver, the compiler and the assembler, and the console of Windows.
    processes: 4,
    output: 1 << 20,
    disk: 512 << 20,
    files: 1_000,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Build {
    Fast,
    Native,
    Checked,
}

impl Build {
    fn options(self) -> &'static [&'static str] {
        match self {
            // Every processor that can run this Windows has what this takes.
            Self::Fast => &["-O2", "-march=x86-64-v2"],
            Self::Native => &["-O3", "-march=native"],
            Self::Checked => &[
                "-O1",
                "-march=x86-64-v2",
                "-fsanitize=undefined,float-cast-overflow",
                "-fno-sanitize=vptr",
                "-fno-sanitize-recover=all",
            ],
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Native => "native",
            Self::Checked => "checked",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    name: String,
    text: String,
}

/// A program as a model has asked for it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wanted {
    files: Vec<Source>,
    standard: String,
    build: Build,
    /// Missing in what was asked for before there were any.
    #[serde(default)]
    libraries: Vec<String>,
    #[serde(default)]
    pub sources: Vec<Origin>,
    pub inputs: Vec<String>,
    pub outputs: Vec<Output>,
    memory_gb: u64,
    seconds: u64,
    /// What it could have asked for.
    #[serde(skip)]
    most_gb: u64,
    /// Its files are in somebody's folder.
    #[serde(skip)]
    pub project: Option<Project>,
}

pub fn is_source(name: &str) -> bool {
    SOURCES.iter().any(|end| name.ends_with(end))
}

impl Wanted {
    /// It never gets more than the ceiling, whatever the model has asked for.
    pub fn read(arguments: &str, ceiling: Ceiling) -> Result<Self, &'static str> {
        let wanted: Self = serde_json::from_str(arguments).map_err(|_| UNREADABLE)?;
        let mut names: Vec<_> = wanted.files.iter().map(|file| file.name.to_ascii_lowercase()).collect();
        names.sort();
        names.dedup();
        let has_place =
            |name: &str| is_name(name) && (is_source(name) || HEADERS.iter().any(|end| name.ends_with(end)));
        let is_readable = (1..=16).contains(&wanted.files.len())
            && names.len() == wanted.files.len()
            && wanted.files.iter().all(|file| has_place(&file.name))
            && wanted.files.iter().any(|file| is_source(&file.name))
            && wanted.files.iter().map(|file| file.text.len()).sum::<usize>() <= CODE_BYTES
            && ["c++17", "c++20", "c++23"].contains(&&*wanted.standard)
            && wanted.memory_gb > 0
            && wanted.libraries.len() <= 16
            && Requirement::read_libraries(&wanted.libraries).is_some()
            && wanted.sources.len() <= 4
            && wanted.sources.iter().all(Origin::is_sound)
            && wanted.seconds > 0;
        if !is_readable {
            return Err(UNREADABLE);
        }
        if !is_sound(&wanted.inputs, &wanted.outputs) {
            return Err(NO_FILES);
        }
        let mut values = BTreeMap::new();
        let mut is_other = |define: &String| {
            let (name, value) = define.split_once('=').unwrap_or((define, "1"));
            values.insert(name.to_owned(), value.to_owned()).is_some_and(|before| before != value)
        };
        if wanted.sources.iter().flat_map(|one| &one.defines).any(&mut is_other) {
            return Err(TWO_VALUES);
        }
        let (seconds, most_gb) = (wanted.seconds.min(ceiling.seconds), ceiling.cpp_gb());
        Ok(Self { seconds, memory_gb: wanted.memory_gb.min(most_gb), most_gb, ..wanted })
    }

    /// The same for files of somebody's folder, each with its way from there and what is in it.
    pub fn of_files(
        files: Vec<(String, String)>,
        build: &str,
        libraries: Vec<String>,
        outputs: Vec<Output>,
        (memory_gb, seconds): (u64, u64),
        ceiling: Ceiling,
        project: Project,
    ) -> Result<Self, String> {
        let build = match build {
            "native" => Build::Native,
            "checked" => Build::Checked,
            _ => Build::Fast,
        };
        if Requirement::read_libraries(&libraries).is_none() {
            return Err("Not run. `libraries` are names such as gmp or eigen3>=3.4, at most 16.".into());
        }
        let files = files.into_iter().map(|(name, text)| Source { name, text }).collect();
        let (seconds, most_gb) = (seconds.min(ceiling.seconds), ceiling.cpp_gb());
        Ok(Self {
            files,
            standard: "c++23".into(),
            build,
            libraries,
            sources: Vec::new(),
            inputs: Vec::new(),
            outputs,
            memory_gb: memory_gb.clamp(1, most_gb),
            seconds,
            most_gb,
            project: Some(project),
        })
    }

    /// What an object is called. Its source can have any name that a file of a user has.
    fn object(&self, at: usize) -> String {
        if self.project.is_some() { format!("file{at}.o") } else { format!("{}.o", self.files[at].name) }
    }

    /// Where the headers of a folder are found: from its top, and beside each other.
    fn around(&self) -> Vec<String> {
        if self.project.is_none() {
            return Vec::new();
        }
        let headers = self.files.iter().filter(|file| !is_source(&file.name.to_ascii_lowercase()));
        // A project can name a header by its way from any folder above it.
        let above = |file: &'_ Source| {
            let ends: Vec<_> = file.name.match_indices('/').map(|(end, _)| file.name[..end].to_owned()).collect();
            ends
        };
        let folders: BTreeSet<_> = headers.flat_map(above).collect();
        let mut options = vec!["-iquote../in".to_owned()];
        for folder in folders {
            options.push(format!("-iquote../in/{folder}"));
            if folder.rsplit('/').next() == Some("include") {
                // With -I the driver would write a file of its own, and it has no place for that.
                options.extend(["-isystem".into(), format!("../in/{folder}")]);
            }
        }
        options
    }

    /// The public libraries that it uses.
    pub fn libraries(&self) -> Vec<Requirement> {
        Requirement::read_libraries(&self.libraries).unwrap_or_default()
    }

    /// All of it as one text, for whoever has to look at it.
    pub fn code(&self) -> String {
        if let [file] = &*self.files {
            return file.text.clone();
        }
        let mut code = String::new();
        for file in &self.files {
            let _ = writeln!(code, "// {}\n{}\n", file.name, file.text.trim_end());
        }
        code.trim_end().to_owned()
    }

    /// What somebody has to know who relies on its numbers, because most of what is written about C++ is about Linux.
    fn notes(&self) -> String {
        let all: Vec<_> = self.files.iter().map(|file| Odd::of(&file.text)).collect();
        let long: BTreeSet<_> = all.iter().flat_map(|odd| &odd.long).map(String::as_str).collect();
        let mut notes = String::new();
        if !long.is_empty() {
            let others: Vec<_> = long.into_iter().filter(|word| *word != "long").take(5).collect();
            let others = if others.is_empty() { String::new() } else { format!(" ({})", others.join(", ")) };
            let _ = writeln!(
                notes,
                "Note of Lemma: this uses `long`{others}, which has 32 bits here and 64 on Linux. long long and std::int64_t have 64."
            );
        }
        if all.iter().any(|odd| odd.has_rand) {
            notes += "Note of Lemma: rand() gives at most 32767 here, and 2147483647 on Linux. std::mt19937 gives the \
                same numbers everywhere.\n";
        }
        if all.iter().any(|odd| odd.has_twister) {
            notes += "Note of Lemma: what std::mt19937 gives has the type unsigned int here and 64 bits on Linux, so g() * g() and \
                g() % 9 - 4 wrap around at 2^32. Convert it to long long first.\n";
        }
        notes
    }

    /// The same files in a form that says exactly what was in which.
    fn texts(&self) -> Value {
        self.files.iter().map(|file| json!({"name": file.name, "text": file.text})).collect()
    }

    /// What the compiler gets for one source, but for its name.
    fn options(&self, name: &str) -> Vec<String> {
        let standard = if name.ends_with(".c") { "c23" } else { &self.standard };
        let mut options = vec![format!("-std={standard}")];
        options.extend(self.build.options().iter().map(|option| (*option).to_owned()));
        if self.build == Build::Checked {
            // The first of these finds more, but with it a vector is something else than it was when a library was compiled.
            let is_alone = self.libraries.is_empty() && self.sources.is_empty();
            options.push(if is_alone { "-D_GLIBCXX_DEBUG" } else { "-D_GLIBCXX_ASSERTIONS" }.into());
        }
        // The last one lets the same program say the same on every computer, also if it can add and multiply in one go.
        options.extend([PRINTF, "-fopenmp", "-ffp-contract=off"].map(str::to_owned));
        if !name.ends_with(".c") {
            // Numbers such as 1.5Q for __float128, which C and GNU C++ have anyway.
            options.push("-fext-numeric-literals".into());
        }
        // Without the first of these the compiler would need a place for temporary files, and Windows names one that is not there.
        options
            .extend(["-pipe", "-c", "-Wall", "-Wextra", "-fmax-errors=5", "-fno-diagnostics-color"].map(str::to_owned));
        options.push("-ffile-prefix-map=../in/=".into());
        options.extend(self.around());
        options
    }

    /// What it gets for public source code, for C and for C++. That was written for other compilers, and what it does wrong is no
    /// error of this program. So nothing watches it while it runs. NDEBUG is not among these: a class can be larger without it,
    /// and then the program has to know that as well.
    fn way(&self) -> [Vec<String>; 2] {
        let build = if self.build == Build::Native { self.build } else { Build::Fast };
        ["gnu17".to_owned(), self.standard.replace("c++", "gnu++")].map(|standard| {
            let options = [
                &*format!("-std={standard}"),
                PRINTF,
                "-fopenmp",
                "-ffp-contract=off",
                "-pipe",
                "-c",
                // See `Doubts` in sources.rs.
                "-Wformat",
                "-Wtype-limits",
            ];
            let more = ["-fmax-errors=3", "-fno-diagnostics-color"];
            [&options[..], &more, build.options()].concat().into_iter().map(str::to_owned).collect()
        })
    }

    fn bounds(&self) -> Bounds {
        Bounds { seconds: self.seconds, memory: self.memory_gb << 30, leaves: !self.outputs.is_empty(), flushes: false }
    }

    fn limits(&self) -> Limits {
        let limits = Limits {
            wall_ms: self.seconds * 1_000,
            cpu_ms: self.seconds * 2_000,
            memory: self.memory_gb << 30,
            processes: PROCESSES,
            output: PRINTED,
            disk: DISK,
            files: FILES,
        };
        self.project.as_ref().map_or(limits, |project| project.widened(limits))
    }
}

/// The way from one folder to something else, if both are on the same drive. Whoever gets this and nothing more does not learn
/// where on this computer it is, and the linker has no trouble with letters that the older parts of Windows do not know. The
/// compiler knows all letters, and gets whole paths: one of the two asks for every folder on such a way, and may not see them.
pub fn relative(from: &Path, to: &Path) -> Option<String> {
    let (from, to): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let common = from.iter().zip(&to).take_while(|(one, other)| one == other).count();
    let has_drive = from.first().is_some_and(|first| matches!(first, Component::Prefix(_)));
    if common == 0 || !has_drive {
        return None;
    }
    let up = from[common..].iter().map(|_| "..");
    let down = to[common..].iter().map(|part| part.as_os_str().to_str()).collect::<Option<Vec<_>>>()?;
    Some(up.chain(down).collect::<Vec<_>>().join("/"))
}

pub(super) fn unpacked() -> Trouble {
    Trouble::new("tool_unpacked")
}

/// Whether something that belongs to Lemma has done what it should.
pub fn has_done(ran: &Ran, halt: &Halt) -> Result<(), Trouble> {
    if !ran.is_clean {
        return Err(Trouble::new("cleanup"));
    }
    halt.check()?;
    match ran.status {
        Status::Exited if ran.code == Some(0) => Ok(()),
        Status::Refused => Err(Trouble::new(ran.why.unwrap_or("sandbox_failed"))),
        Status::DiskLimit if ran.why == Some("disk_low") => Err(Trouble::new("disk_low")),
        _ => Err(unpacked()),
    }
}

/// Unpacks the compiler and compiles what belongs to every program.
fn make(making: &Making<'_>) -> Result<(), Trouble> {
    let Making { install, input, files, scratch, halt, .. } = *making;
    // Windows comes with a program that can read this. A copy of it is something that a plan can name.
    let windows = Path::new(&system()).join("System32");
    for name in ["tar.exe", "archiveint.dll"] {
        fs::copy(windows.join(name), input.join(name)).map_err(|_| unpacked())?;
    }
    fs::write(input.join("tree.txt"), TREE).map_err(storage)?;
    // It opens such a list only if its whole path has no letters that the older parts of Windows do not know.
    let [archive, tree] = [ARCHIVE, "tree.txt"].map(|name| relative(files, &input.join(name)).ok_or_else(unpacked));
    let words = ["-n".to_owned(), "-xf".to_owned(), archive?, "-T".to_owned(), tree?];
    let limits = Limits {
        wall_ms: 600_000,
        cpu_ms: 600_000,
        memory: 1 << 30,
        processes: 4,
        output: 64 << 10,
        disk: 512 << 20,
        files: 5_000,
    };
    let errand = Errand {
        id: "compiler",
        program: &input.join("tar.exe"),
        words: words.into(),
        readable: vec![input],
        writable: vec![files, scratch],
        limits,
    };
    has_done(&sandbox::carry(install, errand, halt, Exits::default()).map_err(storage)?, halt)?;
    // It is exactly what somebody has looked at before this Lemma was built.
    let kit = files.join(PLAIN.folder);
    let found = list(&kit, "", &|| halt.is_over()).map_err(|_| unpacked());
    halt.check()?;
    if hex(&sum(&mut write_list(&found?).as_bytes()).map_err(storage)?) != LISTING {
        return Err(unpacked());
    }
    add_own(making, &PLAIN)
}

/// The functions of a library, each with the name of the part that has it. The library begins with a table of them.
fn table(library: &[u8]) -> Option<Vec<(String, String)>> {
    let part = |at: usize| {
        let head = std::str::from_utf8(library.get(at..at.checked_add(60)?)?).ok()?;
        let size = head.get(48..58)?.trim_end().parse::<usize>().ok()?;
        Some((head.get(..16)?.trim_end(), library.get(at + 60..(at + 60).checked_add(size)?)?))
    };
    let until =
        |bytes: &[u8], end: u8| Some(String::from_utf8_lossy(bytes.split(|byte| *byte == end).next()?).into_owned());
    let (_, all) = part(8).filter(|(name, _)| *name == "/")?;
    // What is too long for the place of a name stands together in the second part.
    let long =
        part((68 + all.len()).next_multiple_of(2)).filter(|(name, _)| *name == "//").map_or(&[][..], |(_, long)| long);
    let number = |at: usize| Some(u32::from_be_bytes(all.get(at..at + 4)?.try_into().ok()?) as usize);
    let count = number(0)?;
    let functions = all.get(4 + 4 * count..)?.split(|byte| *byte == 0);
    let found = functions.take(count).enumerate().map(|(at, function)| {
        let (name, _) = part(number(4 + 4 * at)?)?;
        let name = match name.strip_prefix('/') {
            Some(place) => until(long.get(place.parse::<usize>().ok()?..)?, b'\n')?,
            None => name.to_owned(),
        };
        Some((String::from_utf8_lossy(function).into_owned(), name.trim_end_matches('/').to_owned()))
    });
    found.collect()
}

/// Compiles what belongs to every program, with this compiler, which is already there.
pub fn add_own(making: &Making<'_>, kind: &Kind) -> Result<(), Trouble> {
    let Making { install, files, scratch, halt, .. } = *making;
    let (kit, own) = (&files.join(kind.folder), files.join("own"));
    let sources = scratch.join("in");
    for folder in [&own, &sources] {
        fs::create_dir(folder).map_err(storage)?;
    }
    fs::write(sources.join("start.cpp"), START).map_err(storage)?;
    fs::write(sources.join("checks.cpp"), CHECKS).map_err(storage)?;
    fs::write(own.join("checked.h"), CHECKED).map_err(storage)?;
    // Each line of the last part becomes an object of its own.
    let (shared, lines) = NUMBERS.trim_end().rsplit_once("\n\n").unwrap_or_default();
    let lines = lines.lines().filter(|line| !line.starts_with("//"));
    let numbers: Vec<_> = lines.enumerate().map(|(at, line)| (format!("numbers-{at}"), line)).collect();
    for (name, line) in &numbers {
        fs::write(sources.join(format!("{name}.cpp")), format!("{shared}\n\n{line}\n")).map_err(storage)?;
    }
    let sources = lemma_exec::place::real(&sources).map_err(storage)?;
    let run = |program: &str, words: Vec<String>| {
        // There are more of them than a plan may have.
        let list = sources.join("words.txt");
        // A whole path can have a blank in it, such as one between the two names of a person.
        let words: Vec<_> = words.iter().map(|word| format!("\"{word}\"")).collect();
        fs::write(&list, words.join("\n")).map_err(storage)?;
        let errand = Errand {
            id: "compiler",
            program: &kit.join("bin").join(program),
            words: vec![format!("@{}", relative(&own, &list).ok_or_else(unpacked)?)],
            readable: vec![kit, &sources],
            writable: vec![&own],
            limits: COMPILING,
        };
        has_done(&sandbox::carry(install, errand, halt, Exits::default()).map_err(storage)?, halt)
    };
    let text = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
    let mut words = text(&["-std=c++20", "-O2", "-march=x86-64-v2", "-pipe", "-c", "-Wall", "-Wextra", "-Werror"]);
    let names = ["start", "checks"].into_iter().chain(numbers.iter().map(|(name, _)| &**name));
    words.extend(names.map(|name| slashes(&sources.join(format!("{name}.cpp")))));
    run("g++.exe", words)?;
    let mut words = text(&["qcsD", "libnumbers.a"]);
    words.extend(numbers.iter().map(|(name, _)| format!("{name}.o")));
    run("ar.exe", words)?;
    for (name, _) in &numbers {
        fs::remove_file(own.join(format!("{name}.o"))).map_err(|_| unpacked())?;
    }
    // The linker takes the first function with a name that it finds, and it goes through these libraries more than once. So the
    // old ones must not be in there any more.
    let table = |path: &Path| table(&fs::read(path).map_err(storage)?).ok_or_else(unpacked);
    let new: BTreeSet<_> = table(&own.join("libnumbers.a"))?.into_iter().map(|(function, _)| function).collect();
    for library in ["libmingwex.a", "libmsvcrt.a"] {
        let whole = kit.join("lib").join(library);
        let old = table(&whole)?.into_iter().filter(|(function, _)| new.contains(function));
        let old: BTreeSet<_> = old.map(|(_, part)| part).collect();
        if !old.is_empty() {
            fs::copy(whole, own.join(library)).map_err(storage)?;
            run("ar.exe", text(&["dD", library]).into_iter().chain(old).collect())?;
        }
    }
    let is_there = |name: &str| own.join(name).is_file();
    if is_there("start.o") && is_there("checks.o") { Ok(()) } else { Err(unpacked()) }
}

/// What one program is made with.
pub enum Tools {
    Plain(Held),
    Linked(Ready),
}

impl Tools {
    fn kind(&self) -> &'static Kind {
        match self {
            Self::Plain(_) => &PLAIN,
            Self::Linked(_) => &LINKED,
        }
    }

    fn compiler(&self) -> &Held {
        match self {
            Self::Plain(held) => held,
            Self::Linked(ready) => &ready.compiler,
        }
    }

    fn libraries(&self) -> &[Library] {
        match self {
            Self::Plain(_) => &[],
            Self::Linked(ready) => &ready.libraries,
        }
    }

    /// Everything about them that a program depends on.
    pub fn about(&self) -> Value {
        let libraries: Vec<_> = self.libraries().iter().map(|one| (&*one.package.name, one.list())).collect();
        json!([self.compiler().list, libraries])
    }

    /// The same for the record of a program.
    fn record(&self) -> Value {
        let mut record = json!({"python": null, "compiler": COMPILER.title, "tools": self.compiler().list});
        if let Self::Linked(ready) = self {
            record["compiler"] = ready.title.clone().into();
            record["libraries"] = ready.libraries.iter().map(Library::record).collect();
            record["library_list"] = json!({"sha256": ready.list, "signed": day(ready.signed)});
        }
        record
    }
}

/// What the compiler sees besides the program, and what everybody else sees instead of where that is.
pub struct Around {
    /// Where the compiler itself is.
    pub kit: PathBuf,
    /// One option in each line.
    pub options: String,
    /// What a path begins with, and the words for it.
    pub hidden: Vec<(String, String)>,
    pub readable: Vec<PathBuf>,
}

pub fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// What is defined for something that has these itself. Of two values for one name the compiler would take the last one.
fn defines<'a>(own: &'a [String], given: impl Iterator<Item = &'a String>) -> impl Iterator<Item = &'a String> {
    let name = |define: &'a String| define.split('=').next();
    own.iter().chain(given.filter(move |define| own.iter().all(|one| name(one) != name(define))))
}

impl Around {
    /// For a compiler that works in this folder. If it compiles public source code, that is `own`.
    pub fn new(tools: &Tools, own: Option<&Brought>, others: &[Brought], folder: &Path) -> Self {
        let kit = tools.compiler().folder.join(tools.kind().folder);
        let way = |path: &Path| relative(folder, path).unwrap_or_else(|| slashes(path));
        let gcc = |path: String| (path + "/", "gcc/".to_owned());
        let mut hidden = vec![gcc(slashes(&kit)), gcc(way(&kit))];
        let ours = tools.compiler().folder.join("own");
        hidden.extend([slashes(&ours), way(&ours)].map(|path| (path, "own".into())));
        // What a program says about itself later has no way of this computer in it either.
        let mut options = vec![format!("\"-ffile-prefix-map={}/=gcc/\"", slashes(&kit))];
        let mut readable = vec![kit.clone()];
        let mut add = |place: &Path, name: &str, include: Vec<PathBuf>, folder: &Path| {
            options.push(format!("\"-ffile-prefix-map={}/={name}/\"", slashes(place)));
            options.extend(include.iter().map(|path| format!("-isystem \"{}\"", slashes(path))));
            hidden.extend([slashes(place), way(place)].map(|path| (path, name.to_owned())));
            readable.push(folder.to_owned());
        };
        // The compiler takes the first header with a name, and names such as config.h are in many of them. What somebody has
        // chosen file by file comes before what a list has brought.
        for one in own.into_iter().chain(others) {
            // The compiler looks at a folder from the one above it, so it has to see that as well.
            add(&one.tree(), &one.origin().repository, one.include().collect(), one.folder());
        }
        for one in tools.libraries() {
            add(&one.folder, &one.package.name, one.include.clone(), &one.folder);
        }
        let given = others.iter().flat_map(|one| &one.origin().defines);
        let given = given.chain(tools.libraries().iter().flat_map(|one| &one.defines));
        let defines = defines(own.map_or(&[], |own| &own.origin().defines), given);
        options.extend(defines.map(|define| format!("\"-D{}\"", define.replace('"', "\\\""))));
        Self { kit, options: options.join("\n"), hidden, readable }
    }

    /// The options as they stand in a record.
    pub fn told(&self) -> String {
        String::from_utf8_lossy(&hide(self.options.clone().into_bytes(), &self.hidden)).into_owned()
    }
}

/// What has come of compiling something.
struct Made {
    warnings: String,
    told: Value,
    time: Duration,
    /// The names of what has to stay beside the program.
    beside: Vec<String>,
}

/// Why there is no program.
pub enum Miss {
    Trouble(Trouble),
    /// The compiler or the linker does not make one out of this, or did not get to the end.
    End(Box<End>, Vec<u8>),
}

impl From<Trouble> for Miss {
    fn from(trouble: Trouble) -> Self {
        Self::Trouble(trouble)
    }
}

/// A program that is ready to run, and what has to lie beside it.
struct Program {
    file: Checked,
    sha256: String,
    _beside: Vec<Checked>,
    /// What the compiler has said although it has made one.
    warnings: String,
    told: Value,
    /// How long that took, or nothing if it was there.
    time: Option<Duration>,
}

/// What has become of one step.
pub fn step(ran: Ran, hidden: &[(String, String)], is_linking: bool, halt: &Halt) -> Result<Vec<u8>, Miss> {
    if !ran.is_clean {
        return Err(Trouble::new("cleanup").into());
    }
    halt.check()?;
    let said = hide(if ran.stderr.is_empty() { ran.stdout } else { ran.stderr }, hidden);
    let said = if is_linking { unnamed(&said) } else { said };
    let end = |outcome, about: &str| Err(Miss::End(Box::new(End::new(outcome, about, ran.time)), said.clone()));
    match ran.status {
        Status::Exited if ran.code == Some(0) => Ok(said),
        Status::Exited if is_linking => end(
            "not_compiled",
            "Each file compiles, but together they are no program. See stderr. Nothing of it has run.",
        ),
        Status::Exited => end("not_compiled", "This does not compile. See stderr. Nothing of it has run."),
        Status::WallLimit | Status::CpuLimit => {
            end("time_limit", "Compiling this has taken too long, so it was ended. Nothing of the program has run.")
        }
        Status::OutputLimit => {
            end("not_compiled", "The compiler had far too much to say about this. Nothing of it has run.")
        }
        Status::DiskLimit if ran.why == Some("disk_low") => Err(Trouble::new("disk_low").into()),
        Status::DiskLimit => {
            end("disk_limit", "What the compiler makes of this is larger than 512 MiB. Nothing of the program has run.")
        }
        Status::Refused => Err(Trouble::new(ran.why.unwrap_or("sandbox_failed")).into()),
        Status::Cancelled | Status::Lost => Err(Trouble::new("sandbox_failed").into()),
    }
}

/// What a compiler has said, each remark with the lines that belong to it.
pub fn remarks(said: &[u8]) -> Vec<String> {
    let (mut all, mut before) = (Vec::<String>::new(), String::new());
    for line in String::from_utf8_lossy(said).lines() {
        let is_new = [": warning: ", ": error: ", ": fatal error: "].iter().any(|word| line.contains(word));
        let is_more = line.starts_with(' ') || line.contains(": note: ");
        match all.last_mut() {
            _ if is_new => all.push(std::mem::take(&mut before) + line + "\n"),
            Some(last) if is_more && before.is_empty() => *last += &format!("{line}\n"),
            // Such as the function that the next one is about.
            _ => before += &format!("{line}\n"),
        }
    }
    all.extend(Some(before).filter(|before| !before.is_empty()));
    all
}

/// The files below this folder that the compiler has read for the objects in the other one. It has written them down for `make`.
pub fn has_read(objects: &Path, tree: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(objects).into_iter().flatten().flatten() {
        if entry.path().extension().is_none_or(|end| end != "d") {
            continue;
        }
        let text = fs::read_to_string(entry.path()).unwrap_or_default().replace("\r\n", "\n");
        let text = text.replace("\\\n", " ").replace("\\ ", "\0").replace("$$", "$").replace("\\#", "#");
        for path in text.split_whitespace() {
            let path = path.replace('\0', " ");
            let Some(path) = path.strip_prefix(tree) else { continue };
            let mut parts = Vec::new();
            for part in path.split('/').filter(|part| !matches!(*part, "" | ".")) {
                if part == ".." {
                    parts.pop();
                } else {
                    parts.push(part);
                }
            }
            found.insert(parts.join("/"));
        }
    }
    found
}

/// Whether the assembler or the linker says that something is too far away for the 32 bits that every address has here.
fn has_no_room(said: &str) -> bool {
    ["too large for field of 4 bytes", "relocation truncated to fit"].iter().any(|words| said.contains(words))
}

/// Why a program that is this large does not even start.
fn too_large(time: Duration) -> Miss {
    let about = "Nothing of it has run. Its global and static variables take more than about 1.9 GiB, and Windows starts no program \
        with that, whatever `memory_gb` is. Put large tables into a std::vector.";
    Miss::End(Box::new(End::new("memory_limit", about, time)), Vec::new())
}

/// A program with everything beside it, if all of that is what it was.
fn open(home: &Path, built: &Built, time: Option<Duration>) -> Option<Program> {
    let Built { files, warnings, told, .. } = built.clone();
    let file = |(name, sha256): &(String, String)| Checked::open(&home.join(name), &sandbox::digest(sha256)?).ok();
    let mut all = files.iter().map(file).collect::<Option<Vec<_>>>()?;
    let sha256 = files.first()?.1.clone();
    Some(Program { file: all.remove(0), sha256, _beside: all, warnings, told, time })
}

/// The linker begins its lines with where it is itself, and spells letters that the older parts of Windows do not know in its
/// own way.
fn unnamed(said: &[u8]) -> Vec<u8> {
    const NAME: &str = "\\bin\\ld.exe: ";
    let said = String::from_utf8_lossy(said);
    let lines = said.split_inclusive('\n').map(|line| match line.split_once(NAME) {
        Some((_, rest)) => format!("gcc{NAME}{rest}"),
        None => line.to_owned(),
    });
    lines.collect::<String>().into_bytes()
}

/// What was said, with other words for these paths, whichever way their slashes lean.
fn hide(said: Vec<u8>, paths: &[(String, String)]) -> Vec<u8> {
    let mut text = String::from_utf8_lossy(&said).into_owned();
    for (path, name) in paths {
        text = text.replace(path, name).replace(&path.replace('/', "\\"), name);
    }
    text.into_bytes()
}

impl Compute {
    /// Returns nothing if the program has not begun and somebody has to look at it again.
    pub(super) fn cpp(&self, work: &Work<'_>, wanted: &Wanted) -> Option<Reply> {
        let (run, halt, operation) = (work.run(), &work.halt, work.ask.operation);
        let code = wanted.code();
        let served = |end, printed| Some(self.served(CPP.name, &code, end, printed));
        let before = |trouble: &Trouble| End::before(trouble, self.is_withdrawn(), work.control.cancel().tripped());
        let mut printed = Printed { file: wanted.project.as_ref().map(|one| one.main.clone()), ..Printed::default() };
        let tell = |step| self.tell(step);
        let tools = match &*wanted.libraries() {
            [] => self.depot.prepare(&COMPILER, halt, &tell).map(Tools::Plain),
            libraries => self.libraries.prepare(libraries, &work.leave, halt, &tell).map(Tools::Linked),
        };
        let ready = tools.and_then(|tools| Ok((tools, self.lab.prepare(&wanted.inputs, &wanted.outputs, halt)?)));
        // Somebody can put this off as long as nothing of the program itself has run.
        let missed = |miss, printed| match miss {
            Miss::Trouble(trouble) if trouble.code == "stopped" && work.is_put_off() => None,
            Miss::Trouble(trouble) if self.asks_again(work, &trouble) => None,
            Miss::Trouble(trouble) => {
                self.heed(trouble.code);
                served(before(&trouble), printed)
            }
            Miss::End(end, said) => served(*end, Printed { stderr: said, ..printed }),
        };
        let (tools, mut bench) = match ready {
            Ok(ready) => ready,
            Err(trouble) => return missed(trouble.into(), printed),
        };
        if let Tools::Linked(ready) = &tools {
            printed.packages = Some((ready.names.clone(), ready.got));
        }
        let way = Way { tools: &tools, options: wanted.way() };
        let is_agreed = work.is_agreed && !self.allowed().acquire.is_planned() || work.leave.is_agreed();
        let (sources, cost) = match self.sources.prepare(&wanted.sources, is_agreed, &way, halt, &tell) {
            Ok(ready) => ready,
            Err(miss) => return missed(miss, printed),
        };
        if !sources.is_empty() {
            let (names, (count, bytes)) = printed.packages.take().unwrap_or_default();
            let names = [names].into_iter().filter(|names| !names.is_empty()).chain(sources.iter().map(Brought::title));
            let got = (count + cost.got.0, bytes + cost.got.1);
            printed.packages = Some((names.collect::<Vec<_>>().join(", "), got));
        }
        self.tell(Step::Compiling("C++"));
        let program = self
            .at_place(&run, |place| self.build(place, &tools, &sources, wanted, operation, halt))
            .unwrap_or_else(|| Err(Trouble::new("storage").into()));
        // Nobody needs the compiler any more.
        let mut environment = tools.record();
        environment["own"] = own().into();
        if !sources.is_empty() {
            environment["sources"] = sources.iter().map(Brought::record).collect();
        }
        // A checked program has the whole way to a header in it if something can be undefined there. No option changes that.
        let hidden = Around::new(&tools, None, &sources, Path::new("")).hidden;
        drop((tools, sources));
        let program = match program {
            Ok(program) => program,
            Err(miss) => return missed(miss, printed),
        };
        // That can have taken minutes, and nothing of the program has run.
        self.begun();
        if self.is_withdrawn() {
            return served(End::before(&Trouble::new("stopped"), true, false), printed);
        }
        if !work.is_wanted() {
            return None;
        }
        // Nobody has waited for what was there.
        let time = program.time.map(|time| time + cost.time);
        printed.built = Some(ended::Built { time, warnings: program.warnings.clone() });
        self.tell(Step::Running("C++"));
        let done = self.at_place(&run, |place| {
            let limits = Limits { wall_ms: work.wall_ms(wanted.seconds), ..wanted.limits() };
            let sources = wanted.texts().to_string();
            environment["executable"] = program.sha256.clone().into();
            if wanted.build == Build::Native {
                environment["processor"] = processor().into();
            }
            let options: Vec<_> = wanted.files.iter().filter(|file| is_source(&file.name)).collect();
            let options = options.iter().map(|file| (file.name.clone(), json!(wanted.options(&file.name))));
            let mut parameters = json!({"standard": wanted.standard, "build": wanted.build.word(),
                "options": Value::Object(options.collect()), "around": program.told["around"], "link": program.told["link"]});
            if let Some(project) = &wanted.project {
                parameters["project"] = project.told();
            }
            let record = Record {
                kind: "cpp",
                program: Some(&sources),
                parameters,
                environment,
            };
            self.lab.begin(&mut bench, &self.whence(work), record, &limits)?;
            self.start(place, (&program, &hidden), &bench, (operation, limits), wanted.project.as_ref(), halt)
        });
        let ran = match done.unwrap_or_else(|| Err(Trouble::new("storage"))) {
            Ok((ran, others)) => {
                printed.others = others;
                ran
            }
            Err(trouble) => return served(End::before(&trouble, false, false), printed),
        };
        let bounds = wanted.bounds();
        let mut end = End::of(&ran, &bounds, |_| "", || self.is_withdrawn());
        if end.outcome != "completed"
            && ran.stderr.windows(BLAS.len()).any(|words| words == BLAS)
            && wanted.memory_gb < 4
        {
            let help = match wanted.most_gb {
                4.. => "Set `memory_gb` to 3 or 4.",
                _ => "The user does not allow a program that much, and can change that with /compute.",
            };
            // Lemma cannot tell it how much there is, and its own words do not help anybody.
            end.about +=
                " One of its libraries uses OpenBLAS, which wants more than 2 GiB as soon as the program starts. ";
            end.about += help;
        }
        end.memory = (ran.peak_memory > 0).then_some(ran.peak_memory.min(bounds.memory));
        ran.trouble().into_iter().for_each(|code| self.heed(code));
        printed.unrecorded = bench.unrecorded;
        let code = end.code.as_ref().map(ToString::to_string);
        let said = json!({"stdout": clip(&ran.stdout).0, "stderr": clip(&ran.stderr).0});
        (printed.kept, printed.missing) = self.lab.end(bench, &ran, end.outcome, code, said);
        printed.plots = self.plots(&printed.kept);
        self.count(work, &printed.kept);
        self.bring_home(work, wanted.project.as_ref(), &mut printed, &ran);
        served(end, Printed { is_short: ran.is_short(), stdout: ran.stdout, stderr: ran.stderr, ..printed })
    }

    /// Finds the program that was made of exactly this for the same question, or makes it.
    fn build(
        &self,
        place: &mut Place,
        tools: &Tools,
        brought: &[Brought],
        wanted: &Wanted,
        operation: u32,
        halt: &Halt,
    ) -> Result<Program, Miss> {
        let about = json!({"files": wanted.texts(), "standard": wanted.standard, "build": wanted.build.word(),
            "options": wanted.options(""), "tools": tools.about(),
            "sources": brought.iter().map(Brought::about).collect::<Vec<_>>()});
        let key = hex(&sum(&mut about.to_string().as_bytes()).map_err(storage)?);
        let home = place.within(&format!("built-{}", &key[..16]));
        if let Some(built) = place.built.iter().find(|built| built.key == key) {
            // It lies where only this Lemma writes. If any of it is something else by now, it is made again.
            if let Some(program) = open(&home, built, None) {
                return Ok(program);
            }
        }
        place.built.retain(|built| built.key != key);
        let new = place.fresh(&format!("cpp{operation}")).map_err(storage)?;
        let made = self.compile(&new, tools, brought, wanted, halt);
        let done = made.and_then(|Made { warnings, told, time, beside }| {
            remove(&home);
            fs::create_dir(&home).map_err(storage)?;
            let (mut files, mut bytes) = (Vec::new(), 0);
            for name in [PROGRAM.to_owned()].into_iter().chain(beside) {
                let (from, to) = (new.join("out").join(&name), home.join(&name));
                rename(&from, &to).map_err(storage)?;
                // The linker has said that it is done. Something in this computer can have taken it away, such as a scanner for
                // viruses.
                let mut file = fs::File::open(&to).map_err(storage)?;
                bytes += file.metadata().map_err(storage)?.len();
                files.push((name, hex(&sum(&mut file).map_err(storage)?)));
            }
            let warnings = clip(warnings.as_bytes()).0;
            let built = Built { key: key.clone(), files, warnings, told, bytes };
            let program = open(&home, &built, Some(time)).ok_or_else(|| Trouble::new("storage"))?;
            Ok((program, built))
        });
        remove(&new);
        let (program, built) = done?;
        place.built.push(built);
        // The libraries beside it can be much larger than a program.
        while place.built.len() > 1 && place.built.iter().map(|built| built.bytes).sum::<u64>() > BUILT {
            let first = place.built.remove(0);
            remove(&place.within(&format!("built-{}", &first.key[..16])));
        }
        Ok(program)
    }

    /// Every source becomes an object, and then the linker puts them together.
    fn compile(
        &self,
        new: &Path,
        tools: &Tools,
        brought: &[Brought],
        wanted: &Wanted,
        halt: &Halt,
    ) -> Result<Made, Miss> {
        let [sources, objects, link, out] = ["in", "obj", "link", "out"].map(|name| new.join(name));
        for folder in [&sources, &objects, &link, &out] {
            fs::create_dir(folder).map_err(storage)?;
        }
        for file in &wanted.files {
            let path = sources.join(&file.name);
            fs::create_dir_all(path.parent().unwrap_or(&sources)).map_err(storage)?;
            fs::write(path, &file.text).map_err(storage)?;
        }
        let (kind, tool) = (tools.kind(), &tools.compiler().folder);
        // From one of these folders to anything else it is as far as from the others.
        let Around { kit, mut options, mut hidden, mut readable } = Around::new(tools, None, brought, &out);
        // Once a path gets long, the compiler writes it out in full.
        let whole = [&sources, &objects].map(|folder| slashes(folder) + "/");
        hidden.extend(
            whole.into_iter().chain(["../in/", "../obj/"].map(str::to_owned)).map(|path| (path, String::new())),
        );
        let way = |path: &Path| relative(&out, path).unwrap_or_else(|| slashes(path));
        if wanted.build == Build::Checked {
            let own = tool.join("own");
            options += &format!("\n-include \"{}\"", slashes(&own.join("checked.h")));
            readable.push(own);
        }
        let (mut archives, mut windows) = (Vec::new(), Vec::new());
        // What comes first can need what comes later, and the linker looks at all of them until nothing is missing.
        archives.extend(brought.iter().filter_map(|one| Some(format!("\"{}\"", way(&one.library()?.join(LIBRARY))))));
        for one in brought {
            // The linker says in which part of it something is missing.
            hidden.extend(
                one.library()
                    .into_iter()
                    .flat_map(|path| [slashes(path), way(path)].map(|path| (path, one.origin().repository.clone()))),
            );
        }
        for one in tools.libraries() {
            archives.extend(one.archives.iter().map(|path| format!("\"{}\"", way(path))));
            let is_here = |name: &&String| kit.join("lib").join(format!("lib{name}.a")).is_file();
            windows.extend(one.system.iter().filter(is_here).map(|name| format!("-l{name}")));
        }
        let around = String::from_utf8_lossy(&hide(options.clone().into_bytes(), &hidden)).into_owned();
        fs::write(link.join("compile.txt"), options).map_err(storage)?;
        let (mut said, mut time, mut all, mut large) = (wanted.notes(), Duration::ZERO, Vec::new(), 0);
        for (at, file) in wanted.files.iter().enumerate().filter(|(_, file)| is_source(&file.name.to_ascii_lowercase()))
        {
            let object = wanted.object(at);
            let driver = if file.name.ends_with(".c") { "gcc.exe" } else { "g++.exe" };
            let mut words = wanted.options(&file.name);
            words.extend([format!("-Wlarger-than={LARGE}"), "-MD".into(), "@../link/compile.txt".into(), "-o".into()]);
            words.extend([object.clone(), format!("../in/{}", file.name)]);
            let errand = Errand {
                id: "compile",
                program: &kit.join("bin").join(driver),
                words,
                readable: readable.iter().map(PathBuf::as_path).chain([&*sources, &link]).collect(),
                writable: vec![&objects],
                limits: COMPILING,
            };
            let ran = sandbox::carry(&self.install, errand, halt, Exits::default()).map_err(storage)?;
            time += ran.time;
            // Nobody hears of the size of one variable. Two files can have the same one, so the sum can be more than there is.
            let mut heard = |said: Vec<u8>| {
                let (sizes, others): (Vec<_>, Vec<_>) =
                    remarks(&said).into_iter().partition(|remark| remark.contains("[-Wlarger-than=]"));
                let size =
                    |remark: &String| remark.split_once(" bytes exceeds")?.0.rsplit(' ').next()?.parse::<u64>().ok();
                large += sizes.iter().filter_map(size).sum::<u64>();
                others.concat()
            };
            match step(ran, &hidden, false, halt) {
                Ok(words) => said += &heard(words),
                Err(Miss::End(end, words)) => {
                    let words = heard(words);
                    let is_large = has_no_room(&words);
                    let is_missing = wanted.project.is_some() && words.contains("No such file or directory");
                    let words = words + if is_missing { NOT_NAMED } else { "" };
                    return Err(if is_large { too_large(time) } else { Miss::End(end, words.into_bytes()) });
                }
                Err(miss) => return Err(miss),
            }
            all.push(format!("../obj/{object}"));
        }
        if large >= ROUND {
            return Err(too_large(time));
        }
        for one in brought {
            said += &one.notes(has_read(&objects, &slashes(&one.tree())));
            if wanted.build == Build::Checked {
                let name = &one.origin().repository;
                said +=
                    &format!("Note of Lemma: the source code {name} was not checked. It was compiled as in `fast`.\n");
            }
        }
        // Everything that this needs, in the order in which the driver of GCC names it. Whatever is not used is left out.
        let (kit_from_here, own_from_here) = (way(&kit), way(&tool.join("own")));
        let version =
            fs::read_dir(kit.join(VERSIONS)).ok().and_then(|mut all| all.next()?.ok()?.file_name().into_string().ok());
        let gcc = format!("{kit_from_here}/{VERSIONS}/{}", version.ok_or_else(unpacked)?);
        let Kind { mode, libraries, .. } = kind;
        let mut words = vec![
            // Without the time in it, the same sources always become the same program.
            format!(
                "-m i386pep {mode} -s --no-insert-timestamp --stack 268435456 --wrap=pthread_num_processors_np -o {PROGRAM}"
            ),
            format!(
                "{kit_from_here}/lib/crt2.o {gcc}/crtbegin.o -L{own_from_here} -L{gcc} -L{kit_from_here}/lib {own_from_here}/start.o"
            ),
        ];
        words.extend(all);
        if wanted.build == Build::Checked {
            words.push(format!("{own_from_here}/checks.o"));
        }
        words.push("--start-group".into());
        words.extend(archives);
        words.extend(windows);
        words.push(format!("{libraries} --end-group"));
        words.push(format!("{gcc}/crtend.o"));
        let words = words.join("\n");
        let told =
            json!({"around": around, "link": String::from_utf8_lossy(&hide(words.clone().into_bytes(), &hidden))});
        fs::write(link.join("words.txt"), words).map_err(storage)?;
        let folders = || tools.libraries().iter().map(|one| &*one.folder);
        let built = brought.iter().filter_map(Brought::library);
        let errand = Errand {
            id: "link",
            program: &kit.join("bin").join("ld.exe"),
            words: vec!["@../link/words.txt".to_owned()],
            readable: [&**tool, &objects, &link].into_iter().chain(folders()).chain(built).collect(),
            writable: vec![&out],
            limits: COMPILING,
        };
        let ran = sandbox::carry(&self.install, errand, halt, Exits::default()).map_err(storage)?;
        time += ran.time;
        said += &String::from_utf8_lossy(&step(ran, &hidden, true, halt).map_err(|miss| match miss {
            Miss::End(_, said) if has_no_room(&String::from_utf8_lossy(&said)) => too_large(time),
            miss => miss,
        })?);
        // Windows would not even start it, and could not say why.
        let (image, memory) = (image(&out.join(PROGRAM)).unwrap_or(0), wanted.memory_gb << 30);
        if image > LARGEST {
            return Err(too_large(time));
        }
        if image >= memory {
            let help = match wanted.most_gb {
                most if most > wanted.memory_gb => {
                    format!("Set `memory_gb` higher, up to {most}, or make them smaller.")
                }
                _ => "Make them smaller.".into(),
            };
            let about = format!(
                "Nothing of it has run. Its global and static variables alone take {} MiB, and it may use {} GiB. {help}",
                image >> 20,
                wanted.memory_gb
            );
            return Err(Miss::End(Box::new(End::new("memory_limit", about, time)), Vec::new()));
        }
        let mut made = Made { warnings: said, told, time, beside: Vec::new() };
        if !tools.libraries().is_empty() {
            let places: Vec<_> = folders().map(|folder| folder.join("bin")).chain([kit.join("bin")]).collect();
            let found = beside(&out.join(PROGRAM), &places).map_err(|name| {
                let about = format!(
                    "It needs {name}, which neither these libraries nor Windows have, so it could not start. Nothing of it has run."
                );
                Miss::End(Box::new(End::new("not_compiled", about, time)), Vec::new())
            })?;
            for (name, from) in found {
                fs::copy(from, out.join(&name)).map_err(storage)?;
                made.beside.push(name);
            }
        }
        Ok(made)
    }

    /// Runs it where there is nothing of anybody else, not even of an earlier program about the same question. Also returns which files it
    /// has left that nobody has asked for.
    fn start(
        &self,
        place: &mut Place,
        (program, around): (&Program, &[(String, String)]),
        bench: &Bench,
        (operation, limits): (u32, Limits),
        project: Option<&Project>,
        halt: &Halt,
    ) -> Result<(Ran, Vec<String>), Trouble> {
        let folder = place.fresh(&format!("run{operation}")).map_err(storage)?;
        if let Some(project) = project {
            project.lay(&folder)?;
        }
        let way = |path: &Path| relative(&folder, path).unwrap_or_else(|| path.to_string_lossy().into_owned());
        let inputs: Vec<_> = bench.inputs().iter().map(|(path, id)| (way(path), id.clone())).collect();
        // What leaves something for a folder writes it where that belongs, and Lemma takes it from there.
        let exit = bench.exit().filter(|_| project.is_none());
        let mut words: Vec<_> = inputs.iter().map(|(path, _)| path.clone()).collect();
        words.extend(exit.iter().flat_map(|(left, _)| bench.names().map(|name| way(&left.join(name)))));
        words.extend(project.iter().flat_map(|project| project.arguments.iter().cloned()));
        let mut readable: Vec<_> = program.file.path().parent().into_iter().collect();
        readable.extend(folders_of(bench.inputs().iter().map(|(path, _)| &**path)));
        let errand = Errand {
            id: &place.id(operation),
            program: program.file.path(),
            words,
            readable,
            writable: [&*folder].into_iter().chain(exit.map(|(left, _)| left)).collect(),
            limits,
        };
        const LEFT: u64 = 100;
        let exits = Exits { place: exit.map(|(folder, bytes)| (folder, bytes, LEFT)), stream: None };
        let mut ran = sandbox::carry(&self.install, errand, halt, exits).map_err(storage)?;
        if let Some(project) = project {
            project.collect(&folder, bench.exit().map(|(exit, _)| exit));
        }
        let others = project.map(|project| project.others(&folder)).unwrap_or_default();
        remove(&folder);
        ran.is_full = folder.exists();
        // The model is told which file it was, and not where that is on this computer.
        let mut hidden = inputs.clone();
        hidden.extend(exit.map(|(left, _)| (way(left) + "/", String::new())));
        hidden.push(("../in/".into(), String::new()));
        hidden.extend_from_slice(around);
        // It has not heard where that is, but it can ask Windows.
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let names: Vec<_> = bench.inputs().iter().map(|(path, id)| (text(path), &**id)).collect();
        let folders = [Some(&*folder), exit.map(|(left, _)| left), program.file.path().parent()];
        let folders: Vec<_> = folders.into_iter().flatten().map(text).collect();
        [ran.stdout, ran.stderr] =
            [ran.stdout, ran.stderr].map(|said| sandbox::without(hide(said, &hidden), &names, &folders));
        Ok((ran, others))
    }

    /// What somebody has to know who decides about this program.
    pub(super) fn show_cpp(&self, about: About, wanted: &Wanted) -> Waiting {
        let mut notes = Vec::new();
        let libraries = wanted.libraries();
        if !libraries.is_empty() {
            notes.push(self.libraries.note(&libraries));
        } else if !self.depot.has(&COMPILER) {
            notes.push(format!(
                "It needs the {}, which is not on this computer yet. If you say yes, Lemma downloads {} MB from {} first.",
                COMPILER.title,
                COMPILER.download() / 1_000_000,
                COMPILER.from
            ));
        }
        for origin in &wanted.sources {
            notes.push(match self.sources.has(origin) {
                true => format!("It uses public source code that is here: {origin}."),
                false => format!(
                    "It uses public source code: {origin}. If you say yes, Lemma downloads it from {} first and compiles it in the same \
                        isolation.{}",
                    super::sources::FROM,
                    // Everybody can have a copy of a repository there, and a commit of a copy is found under this name too.
                    if origin.is_commit() { " GitHub also finds commits like this that only a copy of it has." } else { "" }
                ),
            });
        }
        notes.extend(match &wanted.project {
            Some(project) => project.notes(&wanted.outputs),
            None => self.files(&wanted.inputs, &wanted.outputs),
        });
        let has_inputs = !wanted.inputs.is_empty() || wanted.project.is_some();
        let (seconds, memory) = (wanted.seconds, wanted.memory_gb << 30);
        Waiting {
            who: None,
            about,
            language: "C++",
            code: wanted.code(),
            seconds,
            memory,
            has_inputs,
            is_own: false,
            notes,
            getting: super::Getting::default(),
        }
    }
}

/// What Lemma adds to every program, and to those that are to be checked.
pub const OWN: [(&str, &str); 4] =
    [("start.cpp", START), ("checks.cpp", CHECKS), ("checked.h", CHECKED), ("numbers.cpp", NUMBERS)];

/// SHA-256 of all that, so that somebody can tell whether another Lemma has the same.
pub fn own() -> String {
    let all = OWN.map(|(name, text)| format!("{name}\n{text}\n")).concat();
    sum(&mut all.as_bytes()).map(|sum| hex(&sum)).unwrap_or_default()
}

/// What the processor calls itself. A program for it alone can be of no use elsewhere.
pub fn processor() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        if __cpuid(0x8000_0000).eax < 0x8000_0004 {
            return String::new();
        }
        let parts = (0x8000_0002..=0x8000_0004).map(__cpuid);
        let bytes: Vec<u8> = parts
            .flat_map(|part| [part.eax, part.ebx, part.ecx, part.edx])
            .flat_map(u32::to_le_bytes)
            .take_while(|byte| *byte != 0)
            .collect();
        String::from_utf8_lossy(&bytes).trim().to_owned()
    }
    #[cfg(not(target_arch = "x86_64"))]
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_gets_another_value_for_a_name_than_its_own() {
        let all = |own: &[&str], given: &[&str]| {
            let [own, given] = [own, given].map(|all| all.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>());
            defines(&own, given.iter()).cloned().collect::<Vec<_>>()
        };
        assert_eq!(all(&["A=2", "B"], &["A=1", "AB=1", "B=0", "C"]), ["A=2", "B", "AB=1", "C"]);
        assert_eq!(all(&[], &["A=1", "C"]), ["A=1", "C"]);
        let read = |sources: [&[&str]; 2]| {
            let sources = sources.map(|defines| json!({"repository": "a/b", "revision": "v1", "files": [], "include": [], "defines": defines}));
            let call = json!({"files": [{"name": "main.cpp", "text": "int main() {}"}], "standard": "c++20", "build": "fast",
                "sources": sources, "inputs": [], "outputs": [], "memory_gb": 1, "seconds": 9});
            Wanted::read(&call.to_string(), Ceiling::default()).map(|_| ())
        };
        assert_eq!(read([&["A=1", "B"], &["A=1", "B=1", "C=2"]]), Ok(()));
        for (one, other) in [("A=1", "A=2"), ("A", "A=0"), ("A=", "A"), ("A=\"x\"", "A=x")] {
            assert_eq!(read([&[one], &["Z", other]]), Err(TWO_VALUES), "{one} {other}");
        }
    }

    /// Whoever asks for more than the user allows gets what there is, and whoever asks for less gets that.
    #[test]
    fn a_program_has_no_more_than_the_user_allows() {
        let has = |memory_gb: u64, seconds: u64, ceiling: Ceiling| {
            let call = json!({"files": [{"name": "a.cpp", "text": "int main() {}"}], "standard": "c++20", "build": "fast",
                "inputs": [], "outputs": [], "memory_gb": memory_gb, "seconds": seconds});
            Wanted::read(&call.to_string(), ceiling).map(|wanted| {
                let Limits { wall_ms, cpu_ms, memory, .. } = wanted.limits();
                (wall_ms, cpu_ms, memory >> 30)
            })
        };
        let ceiling = |seconds, memory_gb| Ceiling { seconds, memory_gb };
        let usual = Ceiling::default();
        assert_eq!(has(3, 60, usual), Ok((60_000, 120_000, 3)));
        assert_eq!(has(8, 301, usual), Ok((300_000, 600_000, 4)));
        assert_eq!(has(8, 86_400, ceiling(86_400, Some(8))), Ok((86_400_000, 172_800_000, 8)));
        assert_eq!(has(4, u64::MAX, ceiling(3_600, Some(1))), Ok((3_600_000, 7_200_000, 1)));
        assert_eq!(has(1, 1, ceiling(86_400, Some(8))), Ok((1_000, 2_000, 1)));
        assert!(has(0, 60, usual).is_err() && has(1, 0, usual).is_err());
    }

    /// Git gives some people another end of each line. Their Lemma would build other programs from the same text.
    #[test]
    fn our_own_texts_are_the_same_wherever_lemma_is_built() {
        for (name, text) in [("tree.txt", TREE), ("start.cpp", START), ("checks.cpp", CHECKS)] {
            assert!(!text.contains('\r'), "{name}");
        }
    }

    #[test]
    fn what_the_compiler_has_read_is_found_whatever_the_user_is_called() {
        let folder = std::env::temp_dir().join(format!("lemma-read-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // As GCC writes it for a home with a blank and signs that mean something to `make`.
        let text =
            "a.o: ../in/a.cpp C:/a\\ $$b\\#c/tree/x/../y.h \\\n C:/a\\ $$b\\#c/other/z.h C:/a\\ $$b\\#c/tree/z\\ z.h\n";
        fs::write(folder.join("a.d"), text).unwrap();
        let found = has_read(&folder, "C:/a $b#c/tree");
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found.into_iter().collect::<Vec<_>>(), ["y.h", "z z.h"]);
    }

    #[test]
    fn a_library_says_which_part_has_which_function() {
        let part = |name: &str, text: &[u8]| {
            let mut all = format!("{name:<48}{:<10}`\n", text.len()).into_bytes();
            all.extend(text);
            all.resize(all.len().next_multiple_of(2), b'\n');
            all
        };
        let long = part("//", b"a-very-long-name-for-a-part.o/\nanother.o/\n");
        let names = b"sin\0sincos\0cos\0";
        let first = 8 + part("/", &vec![0; 4 + 12 + names.len()]).len() + long.len();
        let second = first + part("x", b"odd").len();
        let all: Vec<u8> =
            [3, first, first, second].iter().flat_map(|at| (*at as u32).to_be_bytes()).chain(*names).collect();
        let library = [b"!<arch>\n".to_vec(), part("/", &all), long, part("/0", b"odd"), part("cos.o/", b"")].concat();
        let is = |function: &str, part: &str| (function.to_owned(), part.to_owned());
        let first = "a-very-long-name-for-a-part.o";
        assert_eq!(table(&library), Some(vec![is("sin", first), is("sincos", first), is("cos", "cos.o")]));
        // Whatever is not a library does no harm.
        for end in 0..library.len() {
            let _ = table(&library[..end]);
        }
        assert_eq!(table(b"!<arch>\n"), None);
    }

    #[test]
    fn a_remark_of_the_compiler_keeps_its_lines() {
        let said = "In file included from a.h:1,\n                 from main.cpp:2:\nb.h:3:4: warning: one [-Wx]\n    3 | int a;\n      | ^\n\
            b.h:9:9: note: here\nmain.cpp: In function 'int main()':\nmain.cpp:5:6: error: two\nmain.cpp:7:8: warning: three [-Wy]\n\
            compilation terminated.\n";
        let all = remarks(said.as_bytes());
        assert_eq!(all.concat(), said);
        let starts: Vec<_> = all.iter().map(|one| one.split([' ', ':']).next().unwrap()).collect();
        assert_eq!(starts, ["In", "main.cpp", "main.cpp", "compilation"], "{all:?}");
        assert!(all[0].ends_with("note: here\n") && all[1].ends_with("error: two\n"), "{all:?}");
    }
}
