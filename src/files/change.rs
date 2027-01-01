//! How a file of a user changes: all at once or not at all, never over something that nobody here has seen, and so that it can be
//! taken back.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use super::journal::{Act, Entry, Journal, LARGEST, State};
use super::place::{Found, OWN, Refusal, Root, UNREACHABLE};
use super::sum;
use crate::{os, vault};

pub const CONFLICT: Refusal = (
    "conflict",
    "Nothing was changed. Somebody has changed this file since you have read it, and what they have written stays. Read it again.",
);
pub const TAKEN: Refusal = (
    "exists",
    "Nothing was changed. There is such a file already. To replace it, read all of it first and name its revision, or use edit_file.",
);
const LOCKED: Refusal = ("read_only", "Nothing was changed. The user has marked this file as read-only.");
const LARGE: Refusal = (
    "too_large",
    "Nothing was done. Lemma could not bring back a file that is larger than 512 MiB, so only the user can do that.",
);
const UNSAVED: Refusal =
    ("storage", "Nothing was done. Lemma could not write down what was there before, so it does not touch it.");

/// What a file gets.
pub enum Content<'a> {
    Bytes(&'a [u8]),
    /// A file that was kept, with the ID that it has there.
    Kept(&'a mut File, &'a str),
}

/// Whose change it is.
#[derive(Clone, Copy)]
pub struct Whose<'a> {
    pub run: &'a str,
    pub operation: u32,
}

fn refusal(error: io::Error) -> Refusal {
    match error.kind() {
        io::ErrorKind::AlreadyExists => TAKEN,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            ("storage", "Nothing was changed. There is no room left on this drive.")
        }
        _ => UNREACHABLE,
    }
}

/// The names that a change has in the folder of its file while it happens.
fn aside(path: &Path, whose: &str, id: u64) -> [PathBuf; 2] {
    let run = whose.get(..8).unwrap_or(whose);
    ["new", "old"].map(|end| path.with_file_name(format!("{OWN}{run}-{id}.{end}")))
}

impl Journal {
    fn note(&mut self, root: &Root, whose: Whose<'_>, act: Act, path: &str, more: Entry) -> Entry {
        Entry {
            run: whose.run.to_owned(),
            operation: whose.operation,
            folder: root.shown.clone(),
            act,
            path: path.to_owned(),
            ..more
        }
    }

    /// Writes down what happens, lets it happen, and writes down whether it has.
    fn step(
        &mut self,
        entry: Entry,
        before: Option<&Path>,
        act: impl FnOnce(u64) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let id = self.begin(entry, before).map_err(|_| UNSAVED)?;
        let done = act(id);
        // If nobody can write this down, whoever looks later finds out by looking at the file.
        let _ = self.end(id, done.is_ok());
        done
    }

    /// Makes a folder and all that are missing on the way.
    pub fn make(&mut self, root: &Root, whose: Whose<'_>, folder: &str) -> Result<(), Refusal> {
        let mut way = String::new();
        for part in folder.split('/').filter(|part| !part.is_empty()) {
            way = if way.is_empty() { part.to_owned() } else { format!("{way}/{part}") };
            let found = root.find(&way)?;
            if found.is_there {
                if !found.is_folder {
                    return Err(("exists", "Nothing was changed. There is a file with the name of this folder."));
                }
                continue;
            }
            let entry = self.note(root, whose, Act::Folder, &way, Entry::default());
            self.step(entry, None, |_| fs::create_dir(&found.path).map_err(refusal))?;
        }
        Ok(())
    }

    /// Gives a file this content, if it still has the one with this hash, or none. Returns the hash and the size of the new one.
    pub fn put(
        &mut self,
        root: &Root,
        whose: Whose<'_>,
        found: &Found,
        before: Option<&str>,
        content: Content<'_>,
    ) -> Result<(String, u64), Refusal> {
        if let Some((above, _)) = found.name.rsplit_once('/') {
            self.make(root, whose, above)?;
        }
        if found.is_there != before.is_some() {
            return Err(if found.is_there { TAKEN } else { CONFLICT });
        }
        if found.is_there {
            let about = fs::metadata(&found.path).map_err(refusal)?;
            if about.permissions().readonly() {
                return Err(LOCKED);
            }
            if about.len() > LARGEST {
                return Err(LARGE);
            }
        }
        // What it becomes has to be known before it is written down, and a kept file can be larger than the memory.
        let draft = found.path.with_file_name(format!("{OWN}{}.tmp", vault::opaque().map_err(|_| UNSAVED)?));
        let artifact = match &content {
            Content::Kept(_, id) => Some((*id).to_owned()),
            Content::Bytes(_) => None,
        };
        let written = write(&draft, content).and_then(|()| sum(&draft)).map_err(refusal);
        let (after, bytes) = match written {
            Ok(written) => written,
            Err(why) => {
                let _ = fs::remove_file(&draft);
                return Err(why);
            }
        };
        let entry =
            Entry { before: before.map(str::to_owned), after: Some(after.clone()), artifact, ..Entry::default() };
        let entry = self.note(root, whose, Act::Write, &found.name, entry);
        let old = found.is_there.then_some(&*found.path);
        let done = self.step(entry, old, |id| {
            let [new, old] = aside(&found.path, whose.run, id);
            fs::rename(&draft, &new).map_err(refusal)?;
            let done = exchange(&new, &found.path, &old, before);
            let _ = fs::remove_file(&new);
            done
        });
        let _ = fs::remove_file(&draft);
        done.map(|()| (after, bytes))
    }

    pub fn shift(&mut self, root: &Root, whose: Whose<'_>, from: &Found, to: &Found) -> Result<(), Refusal> {
        // Only the letters of the name can be others then.
        let is_same = to.is_there && fs::canonicalize(&to.path).is_ok_and(|real| real == from.path);
        if to.is_there && !is_same {
            return Err(("exists", "Nothing was moved. There is something with this name already."));
        }
        if let Some((above, _)) = to.name.rsplit_once('/') {
            self.make(root, whose, above)?;
        }
        let is_small = !from.is_folder && fs::metadata(&from.path).is_ok_and(|about| about.len() <= LARGEST);
        let after = is_small.then(|| sum(&from.path)).transpose().map_err(refusal)?.map(|(hash, _)| hash);
        let entry = Entry { to: Some(to.name.clone()), after, ..Entry::default() };
        let entry = self.note(root, whose, Act::Move, &from.name, entry);
        self.step(entry, None, |_| {
            let done = if is_same { fs::rename(&from.path, &to.path) } else { os::move_new(&from.path, &to.path) };
            done.map_err(refusal)
        })
    }

    pub fn delete(&mut self, root: &Root, whose: Whose<'_>, found: &Found) -> Result<(), Refusal> {
        if found.is_folder {
            let entry = self.note(root, whose, Act::Delete, &found.name, Entry::default());
            return self.step(entry, None, |_| {
                fs::remove_dir(&found.path).map_err(|error| match error.kind() {
                    io::ErrorKind::DirectoryNotEmpty => (
                        "not_empty",
                        "Nothing was deleted. This folder is not empty. Delete or move what is in it first.",
                    ),
                    _ => UNREACHABLE,
                })
            });
        }
        let about = fs::metadata(&found.path).map_err(refusal)?;
        if about.permissions().readonly() {
            return Err(LOCKED);
        }
        if about.len() > LARGEST {
            return Err(LARGE);
        }
        let (before, _) = sum(&found.path).map_err(refusal)?;
        let entry = Entry { before: Some(before.clone()), ..Entry::default() };
        let entry = self.note(root, whose, Act::Delete, &found.name, entry);
        self.step(entry, Some(&found.path), |_| {
            if sum(&found.path).map_err(refusal)?.0 != before {
                return Err(CONFLICT);
            }
            fs::remove_file(&found.path).map_err(refusal)
        })
    }

    /// Finds out what has become of the steps of a call that nobody has seen the end of. Returns whether all of it is clear now.
    pub fn settle(&mut self, root: &Root, run: &str, operation: u32) -> bool {
        let mut is_clear = true;
        for entry in self.of(run, operation) {
            if entry.state != State::Begun {
                continue;
            }
            let path = root.path().join(&entry.path);
            for left in aside(&path, run, entry.id) {
                // The old file is only there if the new one has taken its place.
                let _ = fs::remove_file(left);
            }
            let is_there = |name: &str| root.find(name).is_ok_and(|found| found.is_there);
            let now = sum(&path).ok().map(|(hash, _)| hash);
            let happened = match entry.act {
                Act::Write if now == entry.after => Some(true),
                Act::Write if now == entry.before => Some(false),
                Act::Write => None,
                Act::Folder => Some(path.is_dir()),
                Act::Move => Some(entry.to.as_deref().is_some_and(is_there) && !is_there(&entry.path)),
                Act::Delete => Some(!is_there(&entry.path)),
            };
            match happened {
                Some(happened) => drop(self.end(entry.id, happened)),
                None => is_clear = false,
            }
        }
        is_clear
    }

    /// Takes back what Lemma has done in this folder, the last step first: for one question, or for one file. Only what is still as
    /// Lemma has left it goes back. Returns what came back and what did not, by name.
    pub fn undo(&mut self, root: &Root, what: &Undo<'_>) -> (Vec<String>, Vec<(String, &'static str)>) {
        let (mut back, mut not) = (Vec::new(), Vec::new());
        let mut path = match what {
            Undo::Run(_) => String::new(),
            Undo::File(path) => (*path).to_owned(),
        };
        let all: Vec<_> = self.standing(&root.shown).cloned().collect();
        for entry in all.into_iter().rev() {
            let is_meant = match what {
                Undo::Run(run) => entry.run == *run,
                // A file that was moved had another name before.
                Undo::File(_) => entry.act != Act::Folder && *entry.to.as_ref().unwrap_or(&entry.path) == path,
            };
            if !is_meant {
                continue;
            }
            match self.back(root, &entry) {
                Ok(()) => {
                    let _ = self.end(entry.id, false);
                    if matches!(what, Undo::File(_)) {
                        path.clone_from(&entry.path);
                    }
                    if entry.act != Act::Folder && !back.contains(&entry.path) {
                        back.push(entry.path);
                    }
                }
                // Somebody has put something in there. That is fine.
                Err(_) if entry.act == Act::Folder => {}
                Err((_, why)) => {
                    let name = entry.to.unwrap_or(entry.path);
                    if !not.iter().any(|(one, _)| *one == name) {
                        not.push((name, why));
                    }
                    if matches!(what, Undo::File(_)) {
                        break;
                    }
                }
            }
        }
        (back, not)
    }

    fn back(&self, root: &Root, entry: &Entry) -> Result<(), Refusal> {
        const OTHER: Refusal = ("conflict", "it has changed since");
        const LOST: Refusal = ("not_found", "Lemma no longer has what was there before");
        const ODD: Refusal = ("unavailable", "it cannot be changed right now");
        let found = root.find(entry.to.as_ref().unwrap_or(&entry.path)).map_err(|_| ODD)?;
        let now = || match found.is_there && !found.is_folder {
            true => sum(&found.path).map(|(hash, _)| Some(hash)).map_err(|_| ODD),
            false => Ok(None),
        };
        let restore = |hash: &str, now: Option<&str>| {
            let blob = self.earlier(hash).ok_or(LOST)?;
            let [new, old] = aside(&found.path, &entry.run, entry.id);
            fs::copy(blob, &new).map_err(|_| ODD)?;
            let done = exchange(&new, &found.path, &old, now).map_err(|why| if why == CONFLICT { OTHER } else { ODD });
            let _ = fs::remove_file(&new);
            done
        };
        match (entry.act, &entry.before) {
            (Act::Folder, _) => fs::remove_dir(&found.path).map_err(|_| OTHER),
            (Act::Move, _) => {
                let to = root.find(&entry.path).map_err(|_| ODD)?;
                if !found.is_there || entry.after.is_some() && now()? != entry.after {
                    return Err(OTHER);
                }
                match to.is_there && fs::canonicalize(&to.path).is_ok_and(|real| real == found.path) {
                    true => fs::rename(&found.path, root.path().join(&entry.path)),
                    false => os::move_new(&found.path, &to.path),
                }
                .map_err(|_| OTHER)
            }
            (Act::Write, before) => match (now()?, before) {
                (now, before) if now == *before => Ok(()),
                (now, _) if now != entry.after => Err(OTHER),
                (_, None) => fs::remove_file(&found.path).map_err(|_| ODD),
                (now, Some(before)) => restore(before, now.as_deref()),
            },
            (Act::Delete, _) if found.is_there => Err(OTHER),
            (Act::Delete, None) => fs::create_dir(&found.path).map_err(|_| ODD),
            (Act::Delete, Some(before)) => restore(before, None),
        }
    }
}

/// What somebody wants back.
pub enum Undo<'a> {
    Run(&'a str),
    File(&'a str),
}

fn write(path: &Path, content: Content<'_>) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    match content {
        Content::Bytes(bytes) => file.write_all(bytes)?,
        Content::Kept(from, _) => drop(io::copy(&mut from.take(u64::MAX), &mut file)?),
    }
    file.sync_all()
}

/// Puts the new file where the other one is, if that is still the one with this hash. Without one there must be nothing.
fn exchange(new: &Path, path: &Path, old: &Path, before: Option<&str>) -> Result<(), Refusal> {
    let Some(before) = before else {
        return os::move_new(new, path).map_err(|error| if path.exists() { TAKEN } else { refusal(error) });
    };
    let is_it = |path: &Path| sum(path).is_ok_and(|(hash, _)| hash == before);
    if !is_it(path) {
        return Err(CONFLICT);
    }
    vault::insist(|| os::swap(new, path, old)).map_err(refusal)?;
    if is_it(old) {
        let _ = fs::remove_file(old);
        return Ok(());
    }
    // Somebody has written between the two. What they have written goes back.
    match vault::insist(|| os::swap(old, path, new)) {
        Ok(()) => Err(CONFLICT),
        Err(_) => Err((
            "unavailable",
            "Another program has changed this file at the same moment. Look at it before anything else.",
        )),
    }
}
