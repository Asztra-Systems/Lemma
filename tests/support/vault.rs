//! A store for tests. It keeps secrets in plain files, so that a test can look at them, and writes down every access.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lemma::vault::{self, Locked, MOMENT, Protected, Secret, Vault};
use zeroize::Zeroizing;

pub struct Open {
    directory: PathBuf,
    log: Option<PathBuf>,
    /// As on a system that cannot protect secrets.
    pub unprotected: AtomicBool,
    /// An operation that fails, and how.
    pub failing: Mutex<Option<(&'static str, ErrorKind)>>,
}

impl Open {
    pub fn at(directory: &Path, log: Option<PathBuf>) -> Self {
        Self { directory: directory.to_owned(), log, unprotected: AtomicBool::new(false), failing: Mutex::default() }
    }

    fn enter(&self, what: &str, name: &str) -> io::Result<PathBuf> {
        self.note(what, name)?;
        self.place(what, name)
    }

    fn note(&self, what: &str, name: &str) -> io::Result<()> {
        let Some(log) = &self.log else { return Ok(()) };
        File::options().create(true).append(true).open(log)?.write_all(format!("{what} {name}\n").as_bytes())
    }

    fn place(&self, what: &str, name: &str) -> io::Result<PathBuf> {
        self.check()?;
        if let Some((_, error)) = self.failing.lock().unwrap().filter(|(operation, _)| *operation == what) {
            return Err(error.into());
        }
        Ok(self.directory.join(name).with_extension("open"))
    }
}

/// Changes a record like another process would.
pub fn save(vault: &dyn Vault, name: &str, secret: &[u8]) {
    vault.write(&vault.lock(name, MOMENT).unwrap(), secret).unwrap();
}

pub fn forget(vault: &dyn Vault, name: &str) {
    vault.remove(&vault.lock(name, MOMENT).unwrap()).unwrap();
}

impl Vault for Open {
    fn check(&self) -> io::Result<()> {
        if self.unprotected.load(Ordering::SeqCst) { Err(ErrorKind::Unsupported.into()) } else { Ok(()) }
    }
    fn read(&self, name: &str) -> io::Result<Option<Secret>> {
        let content = self.place("read", name).and_then(|path| vault::read(&path));
        // Once this is in the log, a change comes too late for this access.
        self.note("read", name)?;
        match content {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            content => Ok(Some(Zeroizing::new(content?))),
        }
    }
    fn write(&self, record: &Locked, secret: &[u8]) -> io::Result<()> {
        vault::replace(&self.enter("write", record.name())?, secret)
    }
    fn remove(&self, record: &Locked) -> io::Result<()> {
        fs::remove_file(self.enter("remove", record.name())?)
    }
    fn list(&self, application: &str) -> io::Result<Vec<String>> {
        let Ok(entries) = fs::read_dir(self.enter("list", application)?.with_extension("")) else { return Ok(vec![]) };
        let records =
            entries.map(|entry| entry.unwrap().path()).filter(|path| path.extension().unwrap_or_default() == "open");
        Ok(records.map(|path| format!("{application}/{}", path.file_stem().unwrap().to_str().unwrap())).collect())
    }
    fn lock(&self, name: &str, patience: Duration) -> io::Result<Locked> {
        self.enter("lock", name)?;
        Protected::at(&self.directory).lock(name, patience)
    }
}
