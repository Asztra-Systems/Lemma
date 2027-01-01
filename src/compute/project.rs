//! Programs that are files of the folder in which somebody works. They run in the same isolation as every other program, so they
//! get copies: of themselves and of the files that the model names, each at the same place as in the folder. What they shall leave
//! there is kept first, as with every program, and what comes into the folder is an exact copy of that.

use std::fs;
use std::path::Path;

use lemma_exec::place::sum;
use serde::Deserialize;
use serde_json::{Value, json};

use super::local::{DISK, FILES, PROCESSES};
use super::sandbox::{Limits, hex};
use super::{CODE_BYTES, Ceiling, Output, Trouble, cpp, is_name, python, size};
use crate::engine::Call;
use crate::files::{Desk, Placed, Source, readable};

const UNREADABLE: &str = "Not run. This takes the `path` of a .py, .cpp, .cc, .cxx or .c file of the folder, `arguments`, `files`, `packages`, \
    `libraries`, `build`, `memory_gb`, `seconds`, and at most 16 `outputs`, together up to 2048 megabytes, each with a `path` in the folder.";
/// So much can come into a folder from one program.
const MOST: u64 = 2 << 30;
/// The sources of a program that is made of several.
const SOURCES: usize = 8 * CODE_BYTES;
/// What a compiler reads besides the sources.
const READ: [&str; 8] = [".h", ".hpp", ".hh", ".hxx", ".ipp", ".inl", ".tpp", ".inc"];

/// What makes a program one of the folder.
#[derive(Clone, Debug)]
pub struct Project {
    /// Its first file.
    pub main: String,
    pub sources: Vec<Source>,
    pub arguments: Vec<String>,
    /// What each output is called while it is kept, and where it belongs.
    outputs: Vec<(String, String)>,
    /// How much it may leave.
    leaves: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    path: String,
    arguments: Vec<String>,
    files: Vec<String>,
    outputs: Vec<Exit>,
    packages: Vec<String>,
    libraries: Vec<String>,
    build: String,
    memory_gb: u64,
    seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exit {
    path: String,
    megabytes: u64,
}

/// One of the two kinds of programs that a file can be.
pub enum Wanted {
    Python(python::Wanted),
    Cpp(cpp::Wanted),
}

/// What a file is called among the kept ones, where a name has few signs and no folders.
fn flat(path: &str, before: &[(String, String)]) -> String {
    let (stem, end) = path.rsplit_once('.').filter(|(_, end)| !end.contains('/')).unwrap_or((path, ""));
    let plain = |text: &str| -> String {
        let plain = text.chars().map(|one| if one.is_ascii_alphanumeric() || "._-".contains(one) { one } else { '-' });
        plain.collect::<String>().trim_start_matches(['.', '_', '-']).to_owned()
    };
    let (stem, end) = (plain(stem), plain(end));
    let stem = &stem[stem.len().saturating_sub(40)..];
    let stem = if stem.is_empty() { "file" } else { stem };
    let end = if end.is_empty() || end.len() > 12 { String::new() } else { format!(".{end}") };
    let is_free = |name: &String| is_name(name) && !before.iter().any(|(one, _)| one.eq_ignore_ascii_case(name));
    let first = format!("{}{end}", stem.trim_start_matches(['.', '_', '-']));
    let others = (2..).map(|number| format!("file{number}-{first}"));
    std::iter::once(first.clone())
        .chain(others)
        .take(40)
        .find(is_free)
        .unwrap_or_else(|| format!("file{}", before.len()))
}

pub fn read(call: &Call, ceiling: Ceiling, desk: &Desk) -> Result<Wanted, String> {
    let asked: Asked = serde_json::from_str(&call.arguments).map_err(|_| UNREADABLE)?;
    let Asked { path, arguments, files, outputs, packages, libraries, build, memory_gb, seconds } = asked;
    let mut exits: Vec<(String, String)> = Vec::new();
    let mut leaves = 0_u64;
    let mut kept = Vec::new();
    for Exit { path, megabytes } in &outputs {
        let path = desk.admits(path)?;
        if exits.iter().any(|(_, one)| one.eq_ignore_ascii_case(&path)) || *megabytes == 0 {
            return Err(UNREADABLE.into());
        }
        let name = flat(&path, &exits);
        leaves = leaves.saturating_add(megabytes.saturating_mul(1 << 20));
        kept.push(Output { name: name.clone(), megabytes: *megabytes });
        exits.push((name, path));
    }
    let is_sound = outputs.len() <= 16
        && leaves <= MOST
        && seconds > 0
        && arguments.len() <= 64
        && arguments.iter().map(String::len).sum::<usize>() <= 8_000
        && !arguments.iter().any(|one| one.contains('\0'))
        && files.len() <= 64;
    if !is_sound {
        return Err(UNREADABLE.into());
    }
    let sources = desk.gather(&path, &files, None)?;
    let main = sources.first().map(|one| one.name.clone()).ok_or(UNREADABLE)?;
    let text = |source: &Source| {
        let text = readable(&source.path)
            .ok_or_else(|| format!("Not run. `{}` is no text that could be a program.", source.name))?;
        // Somebody can be writing in it at this moment.
        Ok::<_, String>((source.name.clone(), text))
    };
    let project = Project { main: main.clone(), sources, arguments, outputs: exits, leaves };
    let lower = main.to_ascii_lowercase();
    if lower.ends_with(".py") {
        let (_, code) = text(&project.sources[0])?;
        let wanted = python::Wanted::of_file(code, seconds, packages, kept, ceiling, project)?;
        return Ok(Wanted::Python(wanted));
    }
    if !cpp::is_source(&lower) {
        return Err(
            "Not run. Only .py, .cpp, .cc, .cxx and .c files can run here. check_lean is for Lean, if it is offered."
                .into(),
        );
    }
    let is_code = |name: &str| {
        let name = name.to_ascii_lowercase();
        cpp::is_source(&name) || READ.iter().any(|end| name.ends_with(end))
    };
    let texts = project.sources.iter().filter(|one| is_code(&one.name)).map(text).collect::<Result<Vec<_>, _>>()?;
    if texts.iter().map(|(_, text)| text.len()).sum::<usize>() > SOURCES {
        return Err("Not run. The sources come to more than 2 MiB. Name fewer `files`.".into());
    }
    let wanted = cpp::Wanted::of_files(texts, &build, libraries, kept, (memory_gb, seconds), ceiling, project)?;
    Ok(Wanted::Cpp(wanted))
}

impl Project {
    /// Everything that it is made of, so that somebody only ever agrees to what they have seen.
    pub fn key(&self) -> String {
        let all: Vec<_> = self.sources.iter().map(|one| (&one.name, &one.hash)).collect();
        sum(&mut json!(all).to_string().as_bytes()).map(|sum| hex(&sum)).unwrap_or_default()
    }

    /// For the record of it.
    pub fn told(&self) -> Value {
        json!({
            "file": self.main, "arguments": self.arguments,
            "files": self.sources.iter().map(|one| json!([one.name, one.hash])).collect::<Vec<_>>(),
            "into": self.outputs,
        })
    }

    /// The copies take room as well, and so does what it leaves until that is where it belongs.
    pub fn widened(&self, limits: Limits) -> Limits {
        let bytes: u64 = self.sources.iter().map(|one| one.bytes).sum();
        debug_assert!(limits.processes == PROCESSES);
        Limits { disk: DISK + bytes + self.leaves, files: FILES + self.sources.len() as u64, ..limits }
    }

    /// Copies everything to where the program finds it. If somebody has changed a file since it was looked at, it is not what
    /// anybody has agreed to.
    pub fn lay(&self, room: &Path) -> Result<(), Trouble> {
        let storage = |_| Trouble::new("storage");
        for one in &self.sources {
            let to = room.join(&one.name);
            if let Some(above) = to.parent() {
                fs::create_dir_all(above).map_err(storage)?;
            }
            let changed = || Trouble::new("file_changed").with(format!("It is about {}.", one.name));
            fs::copy(&one.path, &to).map_err(|_| changed())?;
            let hash = fs::File::open(&to).and_then(|mut file| sum(&mut file)).map_err(storage)?;
            if hex(&hash) != one.hash {
                return Err(changed());
            }
            let mut rights = fs::metadata(&to).map_err(storage)?.permissions();
            #[expect(clippy::permissions_set_readonly_false, reason = "it is a copy, and it has to go away again")]
            rights.set_readonly(false);
            fs::set_permissions(&to, rights).map_err(storage)?;
        }
        // Whoever writes figures/plot.png expects that there is such a folder.
        for (_, path) in &self.outputs {
            if let Some(above) = room.join(path).parent() {
                fs::create_dir_all(above).map_err(storage)?;
            }
        }
        Ok(())
    }

    /// Brings what it has left to where that is kept. Nothing of it runs any more.
    pub fn collect(&self, room: &Path, exit: Option<&Path>) {
        let Some(exit) = exit else { return };
        for (name, path) in &self.outputs {
            // A program can turn a folder into a way to another one. Nobody goes there.
            let is_plain = |path: &Path| fs::symlink_metadata(path).is_ok_and(|about| !about.file_type().is_symlink());
            let mut at = room.to_owned();
            let is_here = path.split('/').all(|part| {
                at.push(part);
                is_plain(&at)
            });
            if is_here {
                let _ = fs::rename(&at, exit.join(name));
            }
        }
    }

    /// What it has written besides, by name. All of that is about to be gone.
    pub fn others(&self, room: &Path) -> Vec<String> {
        let (mut found, mut left) = (Vec::new(), vec![(room.to_owned(), String::new())]);
        while let Some((folder, above)) = left.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let (Ok(name), Ok(about)) = (entry.file_name().into_string(), entry.metadata()) else { continue };
                if name.starts_with('.') || name == "__pycache__" {
                    continue;
                }
                let name = format!("{above}{name}");
                if about.is_dir() {
                    left.push((entry.path(), format!("{name}/")));
                } else if about.is_file()
                    && !self.sources.iter().any(|one| one.name == name && one.bytes == about.len())
                {
                    found.push(name);
                }
                if found.len() >= 20 {
                    return found;
                }
            }
        }
        found.sort();
        found
    }

    /// Where something belongs that is kept under this name.
    pub fn path_of(&self, name: &str) -> &str {
        self.outputs.iter().find(|(one, _)| one == name).map_or("", |(_, path)| path)
    }

    /// What somebody has to know who decides about it.
    pub fn notes(&self, outputs: &[Output]) -> Vec<String> {
        let others: Vec<_> = self.sources.iter().skip(1).map(|one| &*one.name).collect();
        let bytes = self.sources.iter().map(|one| one.bytes).sum();
        let mut notes = vec![match others.len() {
            0 => format!("It is {} in your folder, and it gets a copy of nothing else there.", self.main),
            count => {
                let more = if count > 12 { format!(" and {} more", count - 12) } else { String::new() };
                let names = others.iter().take(12).copied().collect::<Vec<_>>().join(", ");
                format!(
                    "It is {} in your folder. It gets copies of {names}{more}, {} in all. What it prints of them goes to the model.",
                    self.main,
                    size(bytes)
                )
            }
        }];
        if !self.arguments.is_empty() {
            notes.push(format!("It gets these arguments: {}", json!(self.arguments)));
        }
        if !outputs.is_empty() {
            let names = outputs.iter().map(|one| format!("{} of up to {} MB", self.path_of(&one.name), one.megabytes));
            let names = names.collect::<Vec<_>>().join(", ");
            notes.push(format!(
                "If it completes, this comes into your folder, and Lemma keeps a copy for its records: {names}."
            ));
        }
        notes
    }
}

/// The same for the model, and for people.
pub fn say(placed: &[Placed]) -> (Value, Vec<Value>, Vec<String>) {
    let one = |one: &Placed| match &one.came {
        Ok(revision) => json!({"path": one.path, "revision": revision, "artifact": one.artifact, "bytes": one.bytes}),
        Err(why) => json!({"path": one.path, "artifact": one.artifact, "not_written": why}),
    };
    let (there, missing): (Vec<_>, Vec<_>) = placed.iter().partition(|one| one.came.is_ok());
    (
        placed.iter().map(one).collect(),
        there.iter().map(|one| json!([one.path, one.bytes])).collect(),
        missing.iter().map(|one| one.path.clone()).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_a_file_is_called_it_can_be_kept() {
        let mut all: Vec<(String, String)> = Vec::new();
        for path in [
            "results/candidates.csv",
            "results/Kandidaten für n.csv",
            "figures/∞.png",
            "a/∞.png",
            "README",
            ".hidden/x.tar.gz",
            "con.txt",
            "a/very/deep/way/with/many/folders/and/a/name/that/is/really/long/results-of-the-search-for-n-below-100.csv",
        ] {
            let name = flat(path, &all);
            assert!(is_name(&name) && !all.iter().any(|(one, _)| *one == name), "{path}: {name}");
            all.push((name, path.to_owned()));
        }
        assert_eq!(all[0].0, "results-candidates.csv");
    }
}
