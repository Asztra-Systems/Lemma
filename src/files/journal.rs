//! What Lemma has changed in the folders of a user, for one conversation. It is written down before it happens, together with what
//! was there, so that somebody can see it, take it back, and find out after a crash how far it came. This is no history of a
//! folder: whatever anybody else does there is none of its business.
//!
//! All of it lies among the data of Lemma and never in the folder. It goes away with the conversation.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::place::same;

/// A larger file is not replaced or deleted, because nobody could bring it back.
pub const LARGEST: u64 = 512 << 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// There is a file now, or another content in it.
    #[default]
    Write,
    Folder,
    Move,
    Delete,
}

/// One change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    /// The question that it belongs to, and which of its steps.
    pub run: String,
    pub operation: u32,
    /// The folder that somebody works in.
    pub folder: String,
    pub act: Act,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// SHA-256 of the file before and after this. Missing if there was none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Lemma has kept the same bytes under this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(skip)]
    pub state: State,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Nobody has written down yet how it has ended.
    #[default]
    Begun,
    Done,
    /// It has not happened, or somebody has taken it back.
    Void,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Begin(Entry),
    Done(u64),
    Void(u64),
}

pub struct Journal {
    root: PathBuf,
    entries: Vec<Entry>,
}

/// Where the changes of a conversation are. Its ID comes from Lemma.
fn place(home: &Path, conversation: &str) -> Option<PathBuf> {
    let is_id = (1..=64).contains(&conversation.len()) && conversation.bytes().all(|byte| byte.is_ascii_alphanumeric());
    is_id.then(|| home.join("cli").join("changes").join(conversation))
}

/// Forgets what was changed in this conversation. Nothing in any folder of the user changes.
pub fn forget(home: &Path, conversation: &str) -> io::Result<()> {
    let Some(place) = place(home, conversation) else { return Ok(()) };
    match fs::remove_dir_all(place) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Journal {
    /// Reads what there is. Nothing is made before there is something to write down.
    pub fn open(home: &Path, conversation: &str) -> io::Result<Self> {
        let root = place(home, conversation).ok_or(io::ErrorKind::InvalidInput)?;
        let text = match fs::read_to_string(root.join("changes.jsonl")) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            text => text?,
        };
        let mut entries: Vec<Entry> = Vec::new();
        // The last line can be half of one.
        for line in text.lines().filter_map(|line| serde_json::from_str(line).ok()) {
            let (id, state) = match line {
                Line::Begin(entry) => {
                    entries.push(entry);
                    continue;
                }
                Line::Done(id) => (id, State::Done),
                Line::Void(id) => (id, State::Void),
            };
            entries.iter_mut().filter(|entry| entry.id == id).for_each(|entry| entry.state = state);
        }
        Ok(Self { root, entries })
    }

    fn write(&self, line: &Line) -> io::Result<()> {
        let mut text = serde_json::to_string(line)?;
        text.push('\n');
        let path = self.root.join("changes.jsonl");
        let mut file = File::options().create(true).read(true).append(true).open(path)?;
        // Half a line from before a crash must not take this one with it.
        if !ends_well(&mut file)? {
            text.insert(0, '\n');
        }
        file.write_all(text.as_bytes())?;
        file.sync_data()
    }

    fn blob(&self, hash: &str) -> PathBuf {
        self.root.join("before").join(hash)
    }

    /// Writes down what is about to happen. `before` is the file as it is now, if that goes away with this.
    pub fn begin(&mut self, entry: Entry, before: Option<&Path>) -> io::Result<u64> {
        fs::create_dir_all(self.root.join("before"))?;
        if let (Some(file), Some(hash)) = (before, &entry.before) {
            let (blob, new) = (self.blob(hash), self.root.join("before").join("new"));
            if !blob.exists() {
                fs::copy(file, &new)?;
                let mut options = File::options();
                // A copy of a file that nobody may change is one as well.
                let mut permissions = fs::metadata(&new)?.permissions();
                #[expect(clippy::permissions_set_readonly_false, reason = "nobody else gets at this folder")]
                permissions.set_readonly(false);
                fs::set_permissions(&new, permissions)?;
                options.write(true).open(&new)?.sync_data()?;
                if super::sum(&new)?.0 != *hash {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                fs::rename(&new, &blob)?;
            }
        }
        let id = self.entries.last().map_or(0, |last| last.id) + 1;
        let entry = Entry { id, state: State::Begun, ..entry };
        self.write(&Line::Begin(entry.clone()))?;
        self.entries.push(entry);
        Ok(id)
    }

    /// Writes down how it has ended, or that somebody has taken it back.
    pub fn end(&mut self, id: u64, happened: bool) -> io::Result<()> {
        let state = if happened { State::Done } else { State::Void };
        self.entries.iter_mut().filter(|entry| entry.id == id).for_each(|entry| entry.state = state);
        self.write(&if happened { Line::Done(id) } else { Line::Void(id) })
    }

    /// What has happened in this folder and still counts, the oldest first.
    pub fn standing(&self, folder: &str) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter().filter(move |entry| entry.state == State::Done && same(&entry.folder, folder))
    }

    /// The files and folders that one question has changed, by their names now.
    pub fn touched(&self, folder: &str, run: &str) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for entry in self.standing(folder).filter(|entry| entry.run == run) {
            let name = entry.to.as_ref().unwrap_or(&entry.path);
            names.retain(|one| one != name && (entry.to.is_none() || *one != entry.path));
            names.push(if entry.act == Act::Folder { format!("{name}/") } else { name.clone() });
        }
        names
    }

    /// The steps of one question that belong to this call.
    pub fn of(&self, run: &str, operation: u32) -> Vec<Entry> {
        self.entries.iter().filter(|entry| entry.run == run && entry.operation == operation).cloned().collect()
    }

    /// What Lemma has left at this path: the hash of it, and what the same bytes are called among the kept files. A file that was
    /// moved takes that along.
    pub fn left(&self, folder: &str, path: &str) -> Option<(&str, Option<&str>)> {
        let mut path = path.to_owned();
        for entry in self.standing(folder).rev() {
            match entry.act {
                Act::Write | Act::Delete if same(&entry.path, &path) => {
                    return Some((entry.after.as_deref()?, entry.artifact.as_deref()));
                }
                Act::Move => {
                    if let Some(before) = entry.to.as_deref().and_then(|to| moved(&path, to, &entry.path)) {
                        path = before;
                    } else if moved(&path, &entry.path, "").is_some() {
                        return None;
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Whether Lemma has made this file or folder, and nobody has to be told its name.
    pub fn has_made(&self, folder: &str, path: &str) -> bool {
        let is_made = |entry: &Entry| match entry.act {
            Act::Write => entry.before.is_none() && same(&entry.path, path),
            Act::Folder => same(&entry.path, path),
            _ => entry.to.as_deref().is_some_and(|to| same(to, path)),
        };
        self.standing(folder).any(is_made)
    }

    /// A file as it was before some change, if that is still here.
    pub fn earlier(&self, hash: &str) -> Option<PathBuf> {
        Some(self.blob(hash)).filter(|blob| blob.is_file())
    }

    /// Every file that Lemma has changed in this folder, by its name now, with what it was before the first of these changes.
    pub fn net(&self, folder: &str) -> Vec<Net> {
        let mut all: Vec<Net> = Vec::new();
        let find = |all: &[Net], path: &str| all.iter().position(|one| same(&one.path, path));
        for entry in self.standing(folder) {
            let (path, before, after) = (entry.path.clone(), entry.before.clone(), entry.after.clone());
            match entry.act {
                Act::Folder => {}
                Act::Write | Act::Delete => match find(&all, &path) {
                    Some(at) => (all[at].after, all[at].artifact) = (after, entry.artifact.clone()),
                    None => all.push(Net { was: path.clone(), path, before, after, artifact: entry.artifact.clone() }),
                },
                Act::Move => {
                    let to = entry.to.clone().unwrap_or_default();
                    let mut is_known = false;
                    for one in &mut all {
                        if let Some(now) = moved(&one.path, &path, &to) {
                            is_known |= one.path == path;
                            one.path = now;
                        }
                    }
                    // Of a folder only the folder itself is named.
                    if !is_known {
                        all.push(Net { path: to, was: path, before: after.clone(), after, artifact: None });
                    }
                }
            }
        }
        all.retain(|one| one.before != one.after || one.was != one.path);
        all
    }

    /// The questions that have changed something in this folder, the last one first.
    pub fn runs(&self, folder: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        self.standing(folder).rev().filter(|entry| seen.insert(&*entry.run)).map(|entry| entry.run.clone()).collect()
    }
}

/// What has become of one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Net {
    pub path: String,
    /// What it was called before.
    pub was: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub artifact: Option<String>,
}

/// What a path is called once something at it or above it was moved.
fn moved(path: &str, from: &str, to: &str) -> Option<String> {
    if same(path, from) {
        return Some(to.to_owned());
    }
    let (above, rest) = path.split_at_checked(from.len())?;
    (same(above, from) && rest.starts_with('/')).then(|| format!("{to}{rest}"))
}

fn ends_well(file: &mut File) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.seek(SeekFrom::End(0))? == 0 {
        return Ok(true);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last == *b"\n")
}

#[cfg(test)]
mod tests {
    use super::super::place::tests::Scratch;
    use super::*;

    fn entry(act: Act, path: &str, to: Option<&str>, before: Option<&str>, after: Option<&str>) -> Entry {
        let own = |text: Option<&str>| text.map(str::to_owned);
        Entry {
            id: 0,
            run: "r1".into(),
            operation: 1,
            folder: "F".into(),
            act,
            path: path.into(),
            to: own(to),
            before: own(before),
            after: own(after),
            artifact: None,
            state: State::Begun,
        }
    }

    #[test]
    fn what_has_changed_is_there_after_a_restart_even_if_the_last_line_is_half_of_one() {
        let scratch = Scratch::new();
        let mut journal = Journal::open(&scratch.0, "c1").unwrap();
        assert!(!scratch.0.join("cli").exists(), "nothing is made before there is something to write down");
        let steps = [
            (entry(Act::Write, "a/new.md", None, None, Some("1")), true),
            (entry(Act::Write, "a/new.md", None, Some("1"), Some("2")), true),
            (entry(Act::Write, "b.md", None, Some("7"), Some("8")), false),
            (entry(Act::Move, "a", Some("c"), None, None), true),
            (entry(Act::Delete, "old.md", None, Some("5"), None), true),
        ];
        for (step, happened) in steps {
            let id = journal.begin(step, None).unwrap();
            journal.end(id, happened).unwrap();
        }
        let path = scratch.0.join("cli/changes/c1/changes.jsonl");
        File::options().append(true).open(path).unwrap().write_all(b"{\"done\":").unwrap();
        let mut journal = Journal::open(&scratch.0, "c1").unwrap();
        let id = journal.begin(entry(Act::Write, "last.md", None, None, Some("9")), None).unwrap();
        let journal = Journal::open(&scratch.0, "c1").unwrap();
        assert_eq!((id, journal.of("r1", 1).len()), (6, 6));
        assert_eq!(journal.standing("F").count(), 4, "one has not happened, and one has no end yet");
        assert_eq!(journal.left("F", "c/new.md"), Some(("2", None)));
        assert_eq!((journal.left("F", "a/new.md"), journal.left("F", "old.md")), (None, None));
        let net: Vec<_> = journal.net("F").into_iter().map(|one| (one.was, one.path, one.before, one.after)).collect();
        let own = |text: &str| Some(text.to_owned());
        assert!(net.contains(&("a/new.md".into(), "c/new.md".into(), None, own("2"))), "{net:?}");
        assert!(net.contains(&("old.md".into(), "old.md".into(), own("5"), None)), "{net:?}");
        assert!(journal.standing("elsewhere").next().is_none());
        forget(&scratch.0, "c1").unwrap();
        assert!(!scratch.0.join("cli/changes/c1").exists());
        assert!(forget(&scratch.0, "../cli").is_ok() && scratch.0.join("cli").exists());
    }
}
