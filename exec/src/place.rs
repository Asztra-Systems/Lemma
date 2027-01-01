//! Files and directories of an execution, and the check of what Lemma relies on.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetSecurityInfo};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData,
};
use windows_sys::Win32::Security::{
    ACL_REVISION, DACL_SECURITY_INFORMATION, InitializeAcl, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::*;

/// A file whose content is known. As long as this is open, nobody can change it, move it or put another one in its place.
pub struct Checked {
    file: File,
    path: PathBuf,
}

impl Checked {
    /// Fails with [`io::ErrorKind::InvalidData`] if it is not this content.
    pub fn open(path: &Path, sha256: &[u8; 32]) -> io::Result<Self> {
        // A link would show the content of one file and could start another one later.
        let mut file = plain(path)?;
        if sum(&mut file)? != *sha256 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let path = whole(&file)?;
        Ok(Self { file, path })
    }

    /// Where it really is, whatever it was called.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads all of it.
    pub fn text(&mut self) -> io::Result<String> {
        self.file.rewind()?;
        let mut text = String::new();
        self.file.read_to_string(&mut text).map(|_| text)
    }
}

fn plain(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).share_mode(FILE_SHARE_READ).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = options.open(path)?;
    let found = file.metadata()?;
    let is_plain =
        found.is_file() && found.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) == 0;
    if is_plain { Ok(file) } else { Err(io::ErrorKind::NotFound.into()) }
}

/// The name that Windows itself has for an open file, without the prefix that no plan accepts.
fn whole(file: &File) -> io::Result<PathBuf> {
    let mut name = [0_u16; 2_000];
    let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0) };
    if length == 0 || length as usize >= name.len() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let name = OsString::from_wide(&name[..length as usize]);
    let name = name.to_str().and_then(|name| name.strip_prefix(r"\\?\")).filter(|name| !name.starts_with("UNC"));
    name.map(PathBuf::from).ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// The same for a directory.
pub fn real(directory: &Path) -> io::Result<PathBuf> {
    let mut options = fs::OpenOptions::new();
    whole(&options.access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(directory)?)
}

/// What Windows calls a file or a directory itself. It keeps this wherever it goes, and as long as it is there nothing else has it.
pub(crate) fn number(path: &Path) -> io::Result<[u8; 24]> {
    let mut options = fs::OpenOptions::new();
    let file = options.access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let mut about: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    let (into, size) = ((&raw mut about).cast(), size_of::<FILE_ID_INFO>() as u32);
    if unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, into, size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // The drive, and the number that the file has there.
    let mut number = [0; 24];
    number[..8].copy_from_slice(&about.VolumeSerialNumber.to_le_bytes());
    number[8..].copy_from_slice(&about.FileId.Identifier);
    Ok(number)
}

/// SHA-256 of what is left of a file, or of whatever else somebody can read.
pub fn sum(file: &mut impl Read) -> io::Result<[u8; 32]> {
    struct Hash(BCRYPT_HASH_HANDLE);
    impl Drop for Hash {
        fn drop(&mut self) {
            unsafe { BCryptDestroyHash(self.0) };
        }
    }
    let check = |status: i32| if status < 0 { Err(io::Error::from(io::ErrorKind::Other)) } else { Ok(()) };
    let mut hash = null_mut();
    check(unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, null_mut(), 0, null(), 0, 0) })?;
    let hash = Hash(hash);
    let mut piece = vec![0; 256 << 10];
    loop {
        match file.read(&mut piece)? {
            0 => break,
            length => check(unsafe { BCryptHashData(hash.0, piece.as_ptr(), length as u32, 0) })?,
        }
    }
    let mut sum = [0; 32];
    check(unsafe { BCryptFinishHash(hash.0, sum.as_mut_ptr(), 32, 0) })?;
    Ok(sum)
}

/// How much of the disk with this directory is free for its user. Nothing if that is not known.
pub fn free(directory: &Path) -> Option<u64> {
    let name: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    let is_known = unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut free, null_mut(), null_mut()) } != 0;
    is_known.then_some(free)
}

/// Says that somebody is still working with a directory. Windows takes it away with the process, however that ends. Taken
/// before the directory is made.
pub struct Lock(#[expect(dead_code, reason = "only has to stay open")] File);

impl Lock {
    pub fn new(locks: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(locks)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        options.open(locks.join(name)).map(Self)
    }

    /// One of several at once. Together they keep out whoever wants it alone.
    pub fn shared(locks: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(locks)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).access_mode(FILE_GENERIC_READ).share_mode(FILE_SHARE_READ);
        options.open(locks.join(name)).map(Self)
    }
}

/// Removes the directories in here that nobody has a lock for. Nobody comes back to them. Returns the others.
pub fn sweep(root: &Path, locks: &Path) -> Vec<PathBuf> {
    let mut alive = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        match Lock::new(locks, &entry.file_name().to_string_lossy()) {
            Ok(_lock) => drop(fs::remove_dir_all(entry.path())),
            Err(_) => alive.push(entry.path()),
        }
    }
    alive
}

/// Removes a directory that a program has just worked in. Links in there are taken away, not followed.
pub fn remove(directory: &Path) {
    for _ in 0..200 {
        match fs::remove_dir_all(directory) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => break,
        }
    }
}

/// What is in a file that a program was asked for: a plain one of its own and not too long. Call this only once nothing runs
/// any more.
pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let odd = || io::Error::from(io::ErrorKind::InvalidData);
    let file = plain(path)?;
    let mut more: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let is_known = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut more) } != 0;
    if !is_known || more.nNumberOfLinks != 1 || streams(path.as_os_str()).is_none_or(|(count, _)| count != 1) {
        return Err(odd());
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most { Err(odd()) } else { Ok(bytes) }
}

/// Moves a file that a program has made to a place where no program can write, and says what is in it. Call this only once
/// nothing runs any more. Nobody can change it between this look at it and its new place: the file stays open, and this fails
/// if anybody else can write to it. If the same content is there already, that stays. The new place is `content` in a
/// directory below `root` with the name of the hash. Whoever has written down that it is there closes it, see [`seal`].
pub fn publish(path: &Path, most: u64, root: &Path) -> io::Result<([u8; 32], u64)> {
    let odd = || io::Error::from(io::ErrorKind::InvalidData);
    // A copy of a file that nobody may change is one as well.
    let _ = protect(path, false);
    let mut options = fs::OpenOptions::new();
    options.access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE | WRITE_DAC).share_mode(FILE_SHARE_READ);
    let mut file = options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let found = file.metadata()?;
    let mut more: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let is_known = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut more) } != 0;
    let is_plain =
        found.is_file() && found.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) == 0;
    if !is_plain
        || !is_known
        || more.nNumberOfLinks != 1
        || streams(path.as_os_str()).is_none_or(|(count, _)| count != 1)
    {
        return Err(odd());
    }
    let size = found.len();
    if size > most {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let hash = sum(&mut file)?;
    if file.stream_position()? != size {
        return Err(odd());
    }
    file.sync_all()?;
    let place = root.join(hash.map(|byte| format!("{byte:02x}")).concat());
    let to = place.join(CONTENT);
    let mut tries = 0;
    loop {
        let moved = match plain(&to) {
            Ok(mut there) => {
                if there.metadata()?.len() == size && sum(&mut there)? == hash {
                    drop(file);
                    fs::remove_file(path)?;
                    return Ok((hash, size));
                }
                // It was damaged, and this is what it should be. To read it again and again would take for ever.
                drop(there);
                for _ in 0..1_000 {
                    if forget(&place).is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                forget(&place)?;
                Ok(false)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(&place).and_then(|()| rename(&file, &to)).map(|()| true)
            }
            Err(error) => Err(error),
        };
        match moved {
            Ok(true) => break,
            Err(error) if tries == 1_000 => return Err(error),
            // Somebody else is putting the same content there or takes it away right now.
            Ok(false) | Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
        tries += 1;
    }
    inherit(&file)?;
    // Its new name has to last as well.
    file.sync_all()?;
    Ok((hash, size))
}

/// The name of the only file in a directory that [`publish`] makes.
pub const CONTENT: &str = "content";

fn protect(file: &Path, is_closed: bool) -> io::Result<()> {
    let mut permissions = fs::symlink_metadata(file)?.permissions();
    if permissions.readonly() != is_closed {
        permissions.set_readonly(is_closed);
        fs::set_permissions(file, permissions)?;
    }
    Ok(())
}

/// Says of such a directory whether somebody has written down that it is there. Windows then lets nobody change the content by
/// mistake, and whoever finds it without a record knows that the record was lost and not the other way round.
pub fn seal(place: &Path, is_known: bool) -> io::Result<()> {
    protect(&place.join(CONTENT), is_known)
}

/// Nothing if there is no content.
pub fn is_sealed(place: &Path) -> Option<bool> {
    fs::symlink_metadata(place.join(CONTENT)).ok().map(|found| found.permissions().readonly())
}

/// Removes the content of such a directory.
pub fn forget(place: &Path) -> io::Result<()> {
    let _ = seal(place, false);
    match fs::remove_file(place.join(CONTENT)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    // Somebody can work in this directory or have put something there. Without the content it does no harm.
    let _ = fs::remove_dir(place);
    Ok(())
}

/// From now on its directory says who may open it. What was allowed to a sandbox where it was made is over.
fn inherit(file: &File) -> io::Result<()> {
    let mut list = [0_u32; 2];
    // Nothing of its own. Windows adds what comes from the directory.
    let is_made = unsafe { InitializeAcl(list.as_mut_ptr().cast(), size_of_val(&list) as u32, ACL_REVISION) } != 0;
    let information = DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION;
    let status = unsafe {
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            information,
            null_mut(),
            null_mut(),
            list.as_ptr().cast(),
            null(),
        )
    };
    if is_made && status == 0 { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
}

fn rename(file: &File, to: &Path) -> io::Result<()> {
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    let start = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let mut about = vec![0_u64; (start + name.len() * 2 + 2).div_ceil(8)];
    let info = about.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let size = start + name.len() * 2 + 2;
    let is_done = unsafe {
        (*info).FileNameLength = name.len() as u32 * 2;
        std::ptr::copy_nonoverlapping(name.as_ptr(), (&raw mut (*info).FileName).cast(), name.len());
        SetFileInformationByHandle(file.as_raw_handle(), FileRenameInfo, info.cast(), size as u32)
    };
    if is_done != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// How many streams it has and how long they are together. Nothing if that is not known.
fn streams(path: &OsStr) -> Option<(u64, u64)> {
    let path: Vec<u16> = path.encode_wide().chain([0]).collect();
    let mut found: WIN32_FIND_STREAM_DATA = unsafe { std::mem::zeroed() };
    let search = unsafe { FindFirstStreamW(path.as_ptr(), FindStreamInfoStandard, (&raw mut found).cast(), 0) };
    if search == INVALID_HANDLE_VALUE {
        return None;
    }
    let (mut count, mut size) = (0, 0);
    loop {
        count += 1;
        size += found.StreamSize as u64;
        if unsafe { FindNextStreamW(search, (&raw mut found).cast()) } == 0 {
            break;
        }
    }
    unsafe { FindClose(search) };
    Some((count, size))
}

/// Bytes and entries, hidden streams too, without following any link. Stops once there are more than these.
/// What has been deleted and is still open does not show here. A directory that nobody may look into is too much as well.
pub fn measure<'a>(places: impl Iterator<Item = &'a Path>, bytes: u64, most: u64) -> (u64, u64) {
    let (mut size, mut count) = (0, 0);
    // In this form Windows changes nothing about a name, so none can hide behind a dot at its end.
    let verbatim = |place: &Path| match place.to_str() {
        Some(name) if !name.starts_with(r"\\") => PathBuf::from(format!(r"\\?\{name}")),
        _ => place.to_owned(),
    };
    let mut left: Vec<PathBuf> = places.map(verbatim).collect();
    // A directory has hidden streams of its own.
    size += left.iter().filter_map(|place| streams(place.as_os_str())).map(|(_, size)| size).sum::<u64>();
    while let Some(place) = left.pop() {
        // Somebody can just be deleting it.
        let mut entries = fs::read_dir(&place);
        for _ in 0..5 {
            if entries.as_ref().err().is_none_or(|error| error.kind() == io::ErrorKind::NotFound) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            entries = fs::read_dir(&place);
        }
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return (bytes.saturating_add(1), count),
        };
        for entry in entries.flatten() {
            count += 1;
            let path = entry.path();
            // The directory itself can know an old size of an open file.
            if let Ok(found) = fs::symlink_metadata(&path).or_else(|_| entry.metadata()) {
                size += streams(path.as_os_str()).map_or(0, |(_, size)| size).max(found.len());
                if found.is_dir() {
                    left.push(path);
                }
            }
            if count > most || size > bytes {
                return (size, count);
            }
        }
    }
    (size, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("lemma-place-{name}-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        directory
    }

    #[test]
    fn only_a_plain_file_of_its_own_is_read() {
        let under = directory("read");
        let (file, other) = (under.join("a.csv"), under.join("b"));
        let of = || read(&file, 4).ok();
        assert_eq!(of(), None);
        fs::write(&file, "1234").unwrap();
        assert_eq!(of(), Some(b"1234".to_vec()));
        fs::write(&file, "12345").unwrap();
        assert_eq!(of(), None, "too long");
        fs::write(&file, "1").unwrap();
        fs::write(under.join("a.csv:more"), "x").unwrap();
        assert_eq!(of(), None, "a hidden stream");
        assert_eq!(measure([&*under].into_iter(), 100, 100), (2, 1));
        fs::remove_file(&file).unwrap();
        fs::write(&other, "1").unwrap();
        fs::hard_link(&other, &file).unwrap();
        assert_eq!(of(), None, "a second name of another file");
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(of(), None, "a directory");
        remove(&under);
        assert!(!under.exists());
    }

    #[test]
    fn what_is_published_is_what_was_looked_at() {
        let under = directory("publish");
        let (made, objects) = (under.join("made"), under.join("objects"));
        let of = |most| publish(&made, most, &objects).map_err(|error| error.kind());
        fs::write(&made, "abc").unwrap();
        assert_eq!(of(2), Err(io::ErrorKind::FileTooLarge));
        let writer = fs::OpenOptions::new().append(true).open(&made).unwrap();
        assert!(of(3).is_err(), "somebody can still write to it");
        drop(writer);
        fs::hard_link(&made, under.join("other")).unwrap();
        assert_eq!(of(3), Err(io::ErrorKind::InvalidData), "it has another name");
        fs::remove_file(under.join("other")).unwrap();
        fs::write(under.join("made:more"), "x").unwrap();
        assert_eq!(of(3), Err(io::ErrorKind::InvalidData), "a hidden stream");
        assert_eq!(fs::read_dir(&objects).map(Iterator::count).unwrap_or(0), 0);
        fs::remove_file(&made).unwrap();
        fs::write(&made, "abc").unwrap();
        let (hash, size) = of(3).unwrap();
        let place = objects.join(hash.map(|byte| format!("{byte:02x}")).concat());
        assert!(size == 3 && !made.exists() && fs::read_to_string(place.join(CONTENT)).unwrap() == "abc");
        assert_eq!(is_sealed(&place), Some(false));
        seal(&place, true).unwrap();
        assert!(fs::write(place.join(CONTENT), "abd").is_err() && is_sealed(&place) == Some(true));
        // Where it was made, every sandbox can be allowed to write. That does not go along.
        let has_sandboxes = |place: &Path| {
            let done =
                std::process::Command::new("icacls").arg(place).args(["/findsid", "*S-1-15-2-1"]).output().unwrap();
            String::from_utf8_lossy(&done.stdout).contains(place.to_str().unwrap())
        };
        let open = under.join("open");
        fs::create_dir(&open).unwrap();
        let allowed =
            std::process::Command::new("icacls").arg(&open).args(["/grant", "*S-1-15-2-1:(OI)(CI)(M)"]).output();
        assert!(allowed.unwrap().status.success());
        fs::write(open.join("b"), "abcd").unwrap();
        assert!(has_sandboxes(&open.join("b")));
        let (other, _) = publish(&open.join("b"), 4, &objects).unwrap();
        assert!(!has_sandboxes(&objects.join(other.map(|byte| format!("{byte:02x}")).concat()).join(CONTENT)));
        // Several can have made the same at once.
        std::thread::scope(|scope| {
            for at in 0..8 {
                let (made, objects) = (under.join(format!("same{at}")), &objects);
                fs::write(&made, "same").unwrap();
                scope.spawn(move || assert_eq!(publish(&made, 4, objects).unwrap().1, 4));
            }
        });
        // The same again is the same file.
        fs::write(&made, "abc").unwrap();
        assert_eq!((of(3), made.exists()), (Ok((hash, 3)), false));
        // A copy of a kept file is closed as well, like the one that it was made of.
        fs::copy(place.join(CONTENT), &made).unwrap();
        assert!(fs::metadata(&made).unwrap().permissions().readonly());
        assert_eq!((of(3), made.exists()), (Ok((hash, 3)), false));
        // One that was damaged is replaced by what it should be.
        forget(&place).unwrap();
        fs::create_dir(&place).unwrap();
        fs::write(place.join(CONTENT), "abd").unwrap();
        fs::write(&made, "abc").unwrap();
        assert_eq!(of(3), Ok((hash, 3)));
        assert_eq!(fs::read_to_string(place.join(CONTENT)).unwrap(), "abc");
        fs::write(&made, "").unwrap();
        assert_eq!(of(0).unwrap().1, 0);
        // Somebody has put something else there. That is not ours, and the rest is gone.
        fs::write(place.join("note"), "x").unwrap();
        forget(&place).unwrap();
        assert!(place.join("note").exists() && is_sealed(&place).is_none());
        fs::remove_file(place.join("note")).unwrap();
        forget(&place).unwrap();
        assert!(!place.exists());
        remove(&under);
    }

    #[test]
    fn nothing_hides_from_being_measured() {
        let under = directory("measure");
        let of = || measure([&*under].into_iter(), 1_000, 100);
        assert_eq!(of(), (0, 0));
        let mut own = under.clone().into_os_string();
        own.push(":more");
        fs::write(own, "12345").unwrap();
        assert_eq!(of(), (5, 0), "a stream of the place itself");
        let hidden = format!(r"\\?\{}\d.", under.to_str().unwrap());
        fs::create_dir(&hidden).unwrap();
        fs::write(format!(r"{hidden}\big."), "1234567").unwrap();
        assert_eq!(of(), (12, 2), "a name that ends with a dot");
        remove(&under);
        assert!(!under.exists());
    }

    #[test]
    fn a_checked_file_stays_what_it_is() {
        let under = directory("checked");
        let file = under.join("a");
        fs::write(&file, "abc").unwrap();
        // The example of FIPS 180-2.
        let sum = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23, 0xb0, 0x03,
            0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
        ];
        let mut checked = Checked::open(&file, &sum).unwrap();
        assert_eq!(checked.text().unwrap(), "abc");
        assert!(fs::write(&file, "abd").is_err() && fs::remove_file(&file).is_err());
        assert!(fs::rename(&file, under.join("b")).is_err() && fs::rename(&under, under.with_extension("b")).is_err());
        drop(checked);
        fs::write(&file, "abd").unwrap();
        assert_eq!(Checked::open(&file, &sum).err().map(|error| error.kind()), Some(io::ErrorKind::InvalidData));
        assert_eq!(real(&under).unwrap(), whole(&File::open(&file).unwrap()).unwrap().parent().unwrap());
        remove(&under);
    }

    #[test]
    fn what_somebody_works_with_is_not_swept_away() {
        let under = directory("sweep");
        let (runs, locks) = (under.join("runs"), under.join("locks"));
        for name in ["a", "b"] {
            fs::create_dir_all(runs.join(name)).unwrap();
        }
        let lock = Lock::new(&locks, "a").unwrap();
        assert!(Lock::new(&locks, "a").is_err());
        assert_eq!(sweep(&runs, &locks), [runs.join("a")]);
        assert!(runs.join("a").exists() && !runs.join("b").exists());
        drop(lock);
        assert!(sweep(&runs, &locks).is_empty());
        assert!(!runs.join("a").exists());
        remove(&under);
    }
}
