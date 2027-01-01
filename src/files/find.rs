//! Looking for files and for words in them. Nothing is known about a folder before somebody asks, and nothing is remembered: each
//! look reads the folders that it is about, and no more than it takes for one answer.

use std::cmp::Ordering;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::place::{Refusal, Root, is_protected};

/// So many entries of folders are looked at for one answer, and for so long.
const ENTRIES: usize = 100_000;
const PATIENCE: Duration = Duration::from_secs(20);
/// Programs make these, and nobody looks for anything in there. Whoever names one gets to see it.
const MADE: [&str; 9] = [
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".lake",
    ".ipynb_checkpoints",
    ".mypy_cache",
    ".pytest_cache",
];

/// Which files somebody means.
#[derive(Debug)]
pub struct Pattern {
    /// The folder in which all of them are.
    within: String,
    /// What a path has to be like from there.
    parts: Vec<String>,
}

impl Pattern {
    /// Nothing but a folder means what lies directly in it, or everything below it if `is_deep`.
    pub fn read(root: &Root, text: &str, is_deep: bool) -> Result<Self, Refusal> {
        let text = text.trim().replace('\\', "/");
        let text = text.strip_prefix("./").unwrap_or(&text);
        let text = if text == "." { "" } else { text };
        let is_wild = |part: &str| part.contains(['*', '?']);
        let all: Vec<_> = text.split('/').filter(|part| !part.is_empty()).collect();
        let fixed = all.iter().take_while(|part| !is_wild(part)).count();
        let (mut within, mut parts) = (all[..fixed].join("/"), all[fixed..].to_vec());
        if text.starts_with('/') || parts.contains(&"..") {
            return Err(super::place::ODD);
        }
        if !within.is_empty() {
            let found = root.find(&within)?;
            if !found.is_there {
                return Err(super::place::ABSENT);
            }
            within = found.name;
            if !found.is_folder {
                // One file by its name.
                let (above, name) = within.rsplit_once('/').unwrap_or(("", &within));
                let name = name.to_owned();
                return Ok(Self { within: above.to_owned(), parts: vec![name] });
            }
        }
        if parts.is_empty() {
            parts = if is_deep { vec!["**", "*"] } else { vec!["*"] };
        }
        Ok(Self { within, parts: parts.into_iter().map(str::to_owned).collect() })
    }

    /// Whether something below the folder is meant, and whether anything further below can be.
    fn takes(&self, path: &[&str]) -> (bool, bool) {
        takes(&self.parts, path)
    }
}

fn takes(parts: &[String], path: &[&str]) -> (bool, bool) {
    match (parts.split_first(), path.split_first()) {
        (None, None) => (true, false),
        (None, Some(_)) => (false, false),
        (Some(_), None) => (parts.iter().all(|part| part == "**"), true),
        (Some((first, rest)), Some((_, below))) if first == "**" => {
            (takes(rest, path).0 || takes(parts, below).0, true)
        }
        (Some((first, rest)), Some((name, below))) => {
            if is_like(first, name) {
                takes(rest, below)
            } else {
                (false, false)
            }
        }
    }
}

/// `*` stands for anything and `?` for one letter.
fn is_like(pattern: &str, name: &str) -> bool {
    let fold = |text: &str| -> Vec<char> {
        if cfg!(windows) { text.to_lowercase().chars().collect() } else { text.chars().collect() }
    };
    let (pattern, name) = (fold(pattern), fold(name));
    let (mut p, mut n) = (0, 0);
    // Where the last star was, and how much it stands for so far.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, n));
            p += 1;
        } else if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            (p, n) = (p + 1, n + 1);
        } else if let Some((at, taken)) = star {
            star = Some((at, taken + 1));
            (p, n) = (at + 1, taken + 1);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|one| *one == '*')
}

/// Something that was found.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_folder: bool,
    pub bytes: u64,
}

/// Why a look has ended before everything was seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    All,
    /// Whoever takes what is found has enough.
    Enough,
    /// There is far more here than anybody looks at for one answer.
    TooMuch,
    Cancelled,
}

/// What was left out.
#[derive(Debug, Default)]
pub struct Left {
    pub made: Vec<String>,
    pub links: usize,
    pub closed: usize,
}

/// The order in which things are found. Going on after one of them finds exactly the others.
fn order(one: &str, other: &str) -> Ordering {
    let parts = |path: &str| path.split('/').map(str::to_owned).collect::<Vec<_>>();
    let (one, other) = (parts(one), parts(other));
    one.iter()
        .zip(&other)
        .map(|(a, b)| by_name(a, b))
        .find(|order| order.is_ne())
        .unwrap_or_else(|| one.len().cmp(&other.len()))
}

fn by_name(one: &str, other: &str) -> Ordering {
    one.to_lowercase().cmp(&other.to_lowercase()).then_with(|| one.cmp(other))
}

/// Hands out everything that is meant and comes after `after`, one after the other, until somebody has enough.
pub fn walk(
    root: &Root,
    pattern: &Pattern,
    after: &str,
    is_over: &dyn Fn() -> bool,
    take: &mut dyn FnMut(Entry) -> bool,
) -> (End, Left) {
    let begun = Instant::now();
    let (mut left, mut seen) = (Left::default(), 0);
    let start = match &*pattern.within {
        "" => root.path().to_owned(),
        within => root.path().join(within.replace('/', std::path::MAIN_SEPARATOR_STR)),
    };
    // What is still to be looked at, the next one last.
    let mut stack: Vec<Entry> = Vec::new();
    let mut open = Some(Entry { name: pattern.within.clone(), path: start, is_folder: true, bytes: 0 });
    loop {
        if let Some(folder) = open.take() {
            let mut all = Vec::new();
            for entry in fs::read_dir(&folder.path).into_iter().flatten().flatten() {
                seen += 1;
                if seen > ENTRIES || begun.elapsed() > PATIENCE {
                    return (End::TooMuch, left);
                }
                let (Ok(name), Ok(about)) = (entry.file_name().into_string(), entry.metadata()) else { continue };
                if is_protected(&name) || root.is_own(&entry.path()) {
                    left.closed += 1;
                    continue;
                }
                if about.file_type().is_symlink() {
                    left.links += 1;
                    continue;
                }
                let name = if folder.name.is_empty() { name } else { format!("{}/{name}", folder.name) };
                all.push(Entry { name, path: entry.path(), is_folder: about.is_dir(), bytes: about.len() });
            }
            all.sort_by(|one, other| by_name(&other.name, &one.name));
            stack.extend(all);
        }
        if is_over() {
            return (End::Cancelled, left);
        }
        let Some(entry) = stack.pop() else { return (End::All, left) };
        let below = entry.name.strip_prefix(&*pattern.within).unwrap_or(&entry.name).trim_start_matches('/').to_owned();
        let parts: Vec<_> = below.split('/').collect();
        let (is_meant, goes_on) = pattern.takes(&parts);
        let is_made = MADE.contains(&parts.last().copied().unwrap_or_default());
        let is_new = after.is_empty() || order(&entry.name, after).is_gt();
        // Everything in a folder comes after it, and before whatever follows it.
        let has_new = is_new || after.starts_with(&format!("{}/", entry.name)) || order(after, &entry.name).is_eq();
        if is_meant && is_new && !take(entry.clone()) {
            return (End::Enough, left);
        }
        if entry.is_folder && goes_on && has_new {
            if is_made {
                left.made.push(format!("{}/", entry.name));
            } else {
                open = Some(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::place::tests::Scratch;
    use super::*;

    fn all(root: &Root, pattern: &str, after: &str, most: usize) -> Vec<String> {
        let pattern = Pattern::read(root, pattern, false).unwrap();
        let mut found = Vec::new();
        walk(root, &pattern, after, &|| false, &mut |entry| {
            found.push(entry.name);
            found.len() < most
        });
        found
    }

    #[test]
    fn a_pattern_finds_what_it_says_and_going_on_finds_the_rest() {
        let scratch = Scratch::new();
        let root = scratch.root("work");
        for file in [
            "main.tex",
            "B.py",
            "src/a.py",
            "src/deep/b.py",
            "src/deep/c.txt",
            "src.md",
            "target/debug/x.py",
            ".git/config",
            ".env",
            "src-old/z.py",
        ] {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        let top = ["B.py", "main.tex", "src", "src-old", "src.md", "target"];
        for pattern in ["", "*", ".", "./"] {
            assert_eq!(all(&root, pattern, "", 99), top, "{pattern:?}");
        }
        for pattern in ["src", "src/", "src/*"] {
            assert_eq!(all(&root, pattern, "", 99), ["src/a.py", "src/deep"], "{pattern:?}");
        }
        assert_eq!(all(&root, "**/*.py", "", 99), ["B.py", "src/a.py", "src/deep/b.py", "src-old/z.py"]);
        assert_eq!(all(&root, "src/**/*.py", "", 99), ["src/a.py", "src/deep/b.py"]);
        assert_eq!(all(&root, "s??/a.*", "", 99), ["src/a.py"]);
        assert_eq!(all(&root, "src/deep/c.txt", "", 99), ["src/deep/c.txt"]);
        assert_eq!(all(&root, "target/**/*.py", "", 99), ["target/debug/x.py"], "somebody has named it");
        assert!(Pattern::read(&root, "../*", false).is_err() && Pattern::read(&root, "*/../..", false).is_err());
        assert_eq!(Pattern::read(&root, "none/*", false).unwrap_err().0, "not_found");
        assert_eq!(Pattern::read(&root, ".git/*", false).unwrap_err().0, "protected");
        // One after the other leads to the same as all at once.
        for pattern in ["**/*", "**/*.py", ""] {
            let (whole, mut parts, mut after) = (all(&root, pattern, "", 99), Vec::new(), String::new());
            while let Some(next) = all(&root, pattern, &after, 1).pop() {
                after.clone_from(&next);
                parts.push(next);
            }
            assert_eq!(whole, parts, "{pattern:?}");
        }
    }
}
