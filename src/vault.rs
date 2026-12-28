//! Secrets on disk that only the user who saved them can read.
//!
//! A record is encrypted by the operating system for the current user and tied to its name. Where the system offers
//! no such protection, nothing is stored.

use std::fs::{self, File, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::os;

pub type Secret = Zeroizing<Vec<u8>>;

/// Named secrets. A name has two parts, the application it belongs to and the record, such as `cli/openai`.
pub trait Vault: Send + Sync {
    /// Fails if secrets cannot be protected here. Nobody should enter one only to have it refused.
    fn check(&self) -> io::Result<()>;
    fn read(&self, name: &str) -> io::Result<Option<Secret>>;
    /// The names of all records of one application.
    fn list(&self, application: &str) -> io::Result<Vec<String>>;
    /// Waits for whoever is changing this record. Reading needs no lock.
    fn lock(&self, name: &str, patience: Duration) -> io::Result<Locked>;
    fn write(&self, record: &Locked, secret: &[u8]) -> io::Result<()>;
    fn remove(&self, record: &Locked) -> io::Result<()>;
}

/// A record that nobody else can change until this is dropped.
pub struct Locked {
    name: String,
    _lock: File,
}

impl Locked {
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// The store used by the executable: one file per record.
pub struct Protected {
    directory: PathBuf,
}

const RECORD: &str = "secret";
/// How long to wait for a file that somebody needs for a moment, such as a virus scanner, a backup or another Lemma.
pub const MOMENT: Duration = Duration::from_secs(5);

impl Protected {
    pub fn at(directory: &Path) -> Self {
        Self { directory: directory.to_owned() }
    }

    fn path(&self, name: &str) -> io::Result<PathBuf> {
        match name.split_once('/') {
            Some((application, record)) if is_plain(application) && is_plain(record) => {
                Ok(self.directory.join(application).join(record).with_extension(RECORD))
            }
            _ => Err(ErrorKind::InvalidInput.into()),
        }
    }
}

/// A name that says nothing and that nobody else has: 128 random bits as 32 hexadecimal digits.
pub fn opaque() -> io::Result<String> {
    let mut bytes = [0; 16];
    os::random(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Part of a file name that is harmless on every system.
pub fn is_plain(part: &str) -> bool {
    (1..=100).contains(&part.len()) && part.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

fn purpose(name: &str) -> String {
    format!("Lemma 1 {name}")
}

impl Vault for Protected {
    fn check(&self) -> io::Result<()> {
        os::open_sealed(&os::seal(b"check", &purpose("check"))?, &purpose("check")).map(drop)
    }

    fn read(&self, name: &str) -> io::Result<Option<Secret>> {
        let sealed = match read(&self.path(name)?) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            sealed => sealed?,
        };
        os::open_sealed(&sealed, &purpose(name)).map(Some).map_err(|_| ErrorKind::InvalidData.into())
    }

    fn list(&self, application: &str) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(self.directory.join(application)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let mut names = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let record = path.file_stem().and_then(|stem| stem.to_str()).filter(|record| is_plain(record));
            if let Some(record) = record
                && path.extension().is_some_and(|extension| extension == RECORD)
            {
                names.push(format!("{application}/{record}"));
            }
        }
        Ok(names)
    }

    fn lock(&self, name: &str, patience: Duration) -> io::Result<Locked> {
        Ok(Locked { _lock: lock(&self.path(name)?, patience)?, name: name.to_owned() })
    }

    fn write(&self, record: &Locked, secret: &[u8]) -> io::Result<()> {
        replace(&self.path(&record.name)?, &os::seal(secret, &purpose(&record.name))?)
    }

    fn remove(&self, record: &Locked) -> io::Result<()> {
        remove(&self.path(&record.name)?)
    }
}

/// Keeps everybody else from changing this file until the result is dropped, even if this process dies.
pub fn lock(path: &Path, patience: Duration) -> io::Result<File> {
    fs::create_dir_all(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    let open = || File::options().create(true).truncate(false).read(true).write(true).open(path.with_extension("lock"));
    let file = patiently(&[SHARING_VIOLATION], open)?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::Error(error)) => return Err(error),
            Err(TryLockError::WouldBlock) if start.elapsed() >= patience => return Err(ErrorKind::TimedOut.into()),
            Err(TryLockError::WouldBlock) => std::thread::sleep(PAUSE),
        }
    }
    // Whoever began this did not get to its end.
    remove(&unfinished(path))?;
    Ok(file)
}

const ACCESS_DENIED: i32 = 5;
const SHARING_VIOLATION: i32 = 32;

/// How long to wait before trying again.
pub const PAUSE: Duration = Duration::from_millis(20);

/// Whether Windows says that another program has the file.
pub fn is_busy(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION))
}

/// Tries again for a moment as long as another program has the file.
pub fn insist<T>(attempt: impl Fn() -> io::Result<T>) -> io::Result<T> {
    patiently(&[ACCESS_DENIED, SHARING_VIOLATION], attempt)
}

/// Tries again as long as Windows reports one of these errors, because another program has the file.
fn patiently<T>(errors: &[i32], attempt: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let start = Instant::now();
    loop {
        match attempt() {
            Err(error)
                if cfg!(windows)
                    && error.raw_os_error().is_some_and(|code| errors.contains(&code))
                    && start.elapsed() < MOMENT =>
            {
                std::thread::sleep(PAUSE);
            }
            result => return result,
        }
    }
}

/// Reads a file that others may replace in the meantime.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let attempt = || patiently(&[SHARING_VIOLATION], || fs::read(path));
    match attempt() {
        // Windows replaces a file that is being read in two steps, and in between there is none. Whoever does that
        // holds the lock.
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let _lock = unfinished(path).exists().then(|| lock(path, MOMENT));
            attempt()
        }
        content => content,
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match patiently(&[SHARING_VIOLATION], || fs::remove_file(path)) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Where the new content of a file waits until it is complete.
fn unfinished(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

/// Replaces a file. [`read`] finds either the old content or the new one, also after a crash. Whoever shares the file
/// with others holds its lock.
pub fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let is_read_only = fs::metadata(path).is_ok_and(|old| old.permissions().readonly());
    fs::create_dir_all(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    let unfinished = unfinished(path);
    let written = patiently(&[SHARING_VIOLATION], || File::create(&unfinished))
        .and_then(|mut file| file.write_all(content).and_then(|()| file.sync_all()))
        // The new file is there, so a denial is about the old one. Unless it is meant to last, somebody is reading it.
        .and_then(|()| {
            let errors: &[i32] = if is_read_only { &[] } else { &[ACCESS_DENIED, SHARING_VIOLATION] };
            patiently(errors, || fs::rename(&unfinished, path))
        });
    if written.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    written
}
