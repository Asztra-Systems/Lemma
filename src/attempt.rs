//! The file in which a script finds the last attempt.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::vault;

/// Whoever reads this file finds one whole attempt, also after this process has died. For a moment between two attempts
/// there can be no file with this name. If the process dies just then, both attempts are next to it under names of their
/// own. None of this says anything about a computer that loses its power.
///
/// Nothing ever goes over a file that is there, not even one that somebody has only just put there: each step moves
/// something to a name that nobody has.
pub struct AttemptFile {
    path: PathBuf,
    /// What this has put there last.
    text: String,
    /// While this is open, Windows lets others read the file, but not change, move or replace it.
    held: Option<File>,
    /// The latest attempt, as long as it could not be put in its place.
    spare: Option<PathBuf>,
}

impl AttemptFile {
    /// Makes a file that has not been there. Nothing that somebody has is ever written over.
    pub fn new(path: &Path) -> io::Result<Self> {
        let file = shared(File::options().write(true).create_new(true)).open(path)?;
        // A device such as NUL takes everything and keeps nothing.
        if !file.metadata()?.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut new = Self { path: path.to_owned(), text: String::new(), held: Some(file), spare: None };
        // Not every place lets a file be replaced. Whoever pays for an attempt has to know that before.
        match new.replace("") {
            Ok(()) => Ok(new),
            Err(error) => {
                new.take_back();
                Err(error)
            }
        }
    }

    /// Where the latest attempt is if it is not in the file.
    pub fn spare(&self) -> Option<&Path> {
        self.spare.as_deref()
    }

    /// Replaces what is there. If that fails, it stays, and the new attempt is next to it.
    pub fn put(&mut self, text: &str) -> io::Result<()> {
        if text != self.text || self.hold().is_err() {
            return self.replace(text);
        }
        if let Some(spare) = self.spare.take() {
            let _ = fs::remove_file(spare);
        }
        Ok(())
    }

    fn replace(&mut self, text: &str) -> io::Result<()> {
        let put = self.swap(text);
        // An empty one is of no use to anybody.
        if put.is_err()
            && text.is_empty()
            && let Some(spare) = self.spare.take()
        {
            let _ = fs::remove_file(spare);
        }
        put
    }

    fn swap(&mut self, text: &str) -> io::Result<()> {
        // Only within one folder is moving a file a single step.
        let new = self.path.with_file_name(format!("lemma-{}.tmp", vault::opaque()?));
        let mut file = File::create_new(&new)?;
        let written = file.write_all(text.as_bytes()).and_then(|()| file.sync_all());
        drop(file);
        let old = new.with_extension("old");
        if let Err(error) = written {
            let _ = fs::remove_file(&new);
            return Err(error);
        }
        // Whatever becomes of it, this one is newer than what has not found its place before.
        if let Some(spare) = self.spare.replace(new.clone()) {
            let _ = fs::remove_file(spare);
        }
        if let Err(error) = self.set_aside(&old) {
            self.held = self.hold().ok();
            return Err(error);
        }
        // From here on, one of the two is always there. If somebody has taken the name by now, that is the new one.
        let put = give(&new, &self.path);
        match &put {
            Ok(()) => {
                let _ = fs::remove_file(&old);
                self.spare = None;
                text.clone_into(&mut self.text);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => drop(fs::remove_file(&old)),
            Err(_) => drop(give(&old, &self.path)),
        }
        self.held = self.hold().ok();
        put
    }

    /// Gives the file another name if it still is what this has put there.
    fn set_aside(&mut self, old: &Path) -> io::Result<()> {
        let start = Instant::now();
        loop {
            // Whatever else is there by now belongs to somebody.
            let moved = self.hold().and_then(|held| {
                // Windows does not move what is held like this, not even for whoever holds it.
                self.held = None;
                drop(held);
                fs::rename(&self.path, old)
            });
            match moved {
                Ok(()) => break,
                // Somebody is reading it.
                Err(error) if vault::is_busy(&error) && start.elapsed() < vault::MOMENT => {
                    self.held = self.hold().ok();
                    std::thread::sleep(vault::PAUSE);
                }
                Err(error) => return Err(error),
            }
        }
        // In that moment somebody could have put something else there.
        self.own(old).map(drop).or_else(|error| give(old, &self.path).and(Err(error)))
    }

    /// Holds the file, but only if there is nothing else in it than what this has put there.
    fn hold(&self) -> io::Result<File> {
        self.own(&self.path)
    }

    fn own(&self, path: &Path) -> io::Result<File> {
        let mut file = shared(File::options().read(true)).open(path)?;
        let mut found = Vec::new();
        (&mut file).take(self.text.len() as u64 + 1).read_to_end(&mut found)?;
        if found == self.text.as_bytes() { Ok(file) } else { Err(ErrorKind::AlreadyExists.into()) }
    }

    /// Removes the file, unless there is something in it.
    pub fn take_back(mut self) {
        let Some(name) = vault::opaque().ok().filter(|_| self.text.is_empty()) else { return };
        let old = self.path.with_file_name(format!("lemma-{name}.old"));
        if self.set_aside(&old).is_ok() {
            let _ = fs::remove_file(old);
        } else if self.hold().is_ok() {
            // Where nothing can be moved, it can at least be removed.
            self.held = None;
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Moves a file to a name that nothing has yet. If something has it, both stay as they are.
fn give(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(error),
        // A folder has no second name, and nothing can be moved over one that is not empty.
        Err(_) if fs::symlink_metadata(from).is_ok_and(|from| from.is_dir()) => {
            return match fs::symlink_metadata(to) {
                Err(error) if error.kind() == ErrorKind::NotFound => fs::rename(from, to),
                _ => Err(ErrorKind::AlreadyExists.into()),
            };
        }
        // Some file systems have no second names. Then whoever reads it at once can find only the beginning. If that is
        // all there will ever be, it stays: by now it could be the file of somebody else.
        Err(_) => {
            let content = fs::read(from)?;
            let mut file = File::create_new(to)?;
            file.write_all(&content).and_then(|()| file.sync_all())?;
        }
    }
    let _ = fs::remove_file(from);
    Ok(())
}

/// Opens a file only for reading, and lets others do no more than that.
#[cfg(windows)]
fn shared(options: &mut OpenOptions) -> &mut OpenOptions {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Foundation::GENERIC_READ;
    const FILE_SHARE_READ: u32 = 1;
    options.access_mode(GENERIC_READ).share_mode(FILE_SHARE_READ)
}

#[cfg(not(windows))]
fn shared(options: &mut OpenOptions) -> &mut OpenOptions {
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As if somebody had been there in the moment in which nobody holds it.
    #[test]
    fn a_file_of_somebody_else_in_its_place_is_left_alone() {
        let folder = std::env::temp_dir().join(format!("lemma-attempt-{}", vault::opaque().unwrap()));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("attempt.txt");
        for theirs in ["", "First.", "First.\nand more\n", "Something else.\n"] {
            let mut file = AttemptFile::new(&path).unwrap();
            file.put("First.\n").unwrap();
            file.held = None;
            fs::remove_file(&path).unwrap();
            fs::write(&path, theirs).unwrap();
            assert!(file.put("Second.\n").is_err());
            // Not even if it has been there before.
            assert!(theirs == "First.\n" || file.put("First.\n").is_err());
            assert!(file.put("Third.\n").is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
            assert_eq!(fs::read_to_string(file.spare().unwrap()).unwrap(), "Third.\n");
            file.take_back();
            // The latest attempt is next to it, and nothing else.
            let kept = |extension: &str| {
                let all = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path());
                all.filter(|path| path.extension().is_some_and(|its| its == extension)).collect::<Vec<_>>()
            };
            let ([spare], []) = (&kept("tmp")[..], &kept("old")[..]) else { panic!("{theirs:?}") };
            assert_eq!(fs::read_to_string(spare).unwrap(), "Third.\n");
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
            fs::remove_file(spare).unwrap();
            fs::remove_file(&path).unwrap();
        }
        // Nor does this make a new file where somebody has removed it.
        let mut file = AttemptFile::new(&path).unwrap();
        file.held = None;
        fs::remove_file(&path).unwrap();
        assert!(file.put("First.\n").is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Whatever was moved aside by mistake goes back, unless there is something new by then. Nothing is lost either way.
    #[test]
    fn nothing_is_put_over_something_else() {
        let folder = std::env::temp_dir().join(format!("lemma-attempt-{}", vault::opaque().unwrap()));
        let (from, to) = (folder.join("from"), folder.join("to"));
        for (is_folder, has_other) in [(false, false), (false, true), (true, false), (true, true)] {
            fs::create_dir(&folder).unwrap();
            let inside = if is_folder { from.join("inside") } else { from.clone() };
            if is_folder {
                fs::create_dir(&from).unwrap();
            }
            fs::write(inside, "theirs").unwrap();
            if has_other {
                fs::write(&to, "other").unwrap();
            }
            assert_eq!(give(&from, &to).is_ok(), !has_other, "{is_folder}");
            let place = if has_other { &from } else { &to };
            let inside = if is_folder { place.join("inside") } else { place.clone() };
            assert_eq!(fs::read_to_string(inside).unwrap(), "theirs");
            assert!(!has_other || fs::read_to_string(&to).unwrap() == "other");
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 1 + usize::from(has_other));
            fs::remove_dir_all(&folder).unwrap();
        }
    }
}
