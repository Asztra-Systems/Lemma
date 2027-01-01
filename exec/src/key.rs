//! What a program in the sandbox can open, and nothing else that belongs to the user.
//!
//! The sandbox of Windows keeps a program away from the user's files. It does not keep it away from the user's part of the
//! registry: there Windows lets every contained program read most of what is there, such as the variables that somebody has
//! saved with a key in them. So the token of the helper, and with it that of everything it starts, is a restricted one as
//! well. Windows then asks a second time, and the second answer counts only what was granted to everybody, to the users of
//! this computer, to this logon or to a [`Key`]. The user is not on that list. Whatever is only for the user stays closed,
//! wherever it is.
//!
//! The folders of a plan would be closed for the same reason. So each of them has a key, which is a name that Lemma has made
//! up. Windows knows it in two forms, one for each question. A program holds the keys to the folders of its own plan and to no
//! other, and it cannot get another one.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{GENERIC_ALL, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, REVOKE_ACCESS, SE_FILE_OBJECT, SetEntriesInAclW,
    SetNamedSecurityInfoW, TRUSTEE_IS_SID,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DELETE_CHILD, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
    FILE_WRITE_DATA, SYNCHRONIZE,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, SE_GROUP_INTEGRITY, SE_GROUP_USE_FOR_DENY_ONLY, SECURITY_DESCRIPTOR_REVISION,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::job::check;
use crate::place::{number, sum};

const READ: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// The place itself stays where it is. What is in there can go as well.
const WRITE: u32 = READ | FILE_GENERIC_WRITE;
const WRITE_BELOW: u32 = WRITE | DELETE | FILE_DELETE_CHILD;
/// That it is there, and nothing about what is in it.
const SEE: u32 = FILE_READ_ATTRIBUTES | SYNCHRONIZE;
/// For what is in a folder as well.
const BELOW: u32 = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;

/// Opens the folders that have it, for whatever they allow it. Nothing else in Windows has ever heard of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key(u64);

/// Somebody that Windows can grant something to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sid(Vec<u32>);

impl Sid {
    fn new(authority: u8, parts: &[u32]) -> Self {
        let head = [u32::from_le_bytes([1, parts.len() as u8, 0, 0]), u32::from_le_bytes([0, 0, 0, authority])];
        Self(head.iter().chain(parts).copied().collect())
    }

    /// Takes over one that Windows has written somewhere.
    ///
    /// # Safety
    /// There has to be a whole one.
    unsafe fn read(from: PSID) -> Self {
        let length = unsafe { GetLengthSid(from) } as usize / 4;
        Self((0..length).map(|at| unsafe { from.cast::<u32>().add(at).read_unaligned() }).collect())
    }

    fn raw(&self) -> PSID {
        self.0.as_ptr().cast_mut().cast()
    }

    fn everybody() -> Self {
        Self::new(1, &[0])
    }

    /// Everybody with an account on this computer. Windows itself can only be read with this.
    fn users() -> Self {
        Self::new(5, &[32, 545])
    }

    /// Every contained program.
    fn contained() -> Self {
        Self::new(15, &[2, 1])
    }

    /// What Windows makes of the name of a capability.
    fn capability(name: &str) -> io::Result<Self> {
        let name: Vec<u8> = name.to_uppercase().encode_utf16().flat_map(u16::to_le_bytes).collect();
        let hash = sum(&mut name.as_slice())?;
        let words =
            hash.chunks_exact(4).map(|part| part.iter().rev().fold(0, |word, byte| word << 8 | u32::from(*byte)));
        Ok(Self::new(15, &[3, 1024].into_iter().chain(words).collect::<Vec<_>>()))
    }
}

impl Key {
    /// What the names of all keys begin with, where Windows would have the number of a domain.
    const OURS: [u32; 3] = [21, 0x4C65_6D6D, 0x614B_6579];

    /// One that has never been there.
    fn fresh() -> io::Result<Self> {
        let mut number = [0; 8];
        let into = number.as_mut_ptr();
        let status = unsafe { BCryptGenRandom(null_mut(), into, 8, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status < 0 { Err(io::ErrorKind::Other.into()) } else { Ok(Self(u64::from_le_bytes(number))) }
    }

    /// The same for everybody who asks for this place at the same time and wants to do the same with it, and another one for
    /// every other place, also for one that gets its name later.
    fn of_place(place: &Path, what: &str) -> io::Result<Self> {
        let [a, b, c, d, e, f, g, h, ..] = sum(&mut [&number(place)?, what.as_bytes()].concat().as_slice())?;
        Ok(Self(u64::from_le_bytes([a, b, c, d, e, f, g, h])))
    }

    /// For the second question, where only those count that a restricted token names.
    fn sid(self) -> Sid {
        let [one, two, three] = Self::OURS;
        Sid::new(5, &[one, two, three, (self.0 >> 32) as u32, self.0 as u32])
    }

    /// For the first question, where a contained program needs a capability. Windows gives out its own by name, and none of
    /// them is called like this.
    pub fn capability(self) -> String {
        format!("lemmaKey{:016x}", self.0)
    }

    fn capability_sid(self) -> io::Result<Sid> {
        Sid::capability(&self.capability())
    }

    fn of(sid: &Sid) -> Option<Self> {
        let &[_, _, one, two, three, high, low] = &*sid.0 else { return None };
        let key = Self(u64::from(high) << 32 | u64::from(low));
        ([one, two, three] == Self::OURS && key.sid() == *sid).then_some(key)
    }
}

/// Something that Windows has made and that has to be given back.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

/// One line of the list that says who may do what.
struct Grant {
    who: Sid,
    what: u32,
    flags: u32,
}

/// The list of a file or a folder. Nothing if everybody may do everything.
struct Access {
    name: Vec<u16>,
    list: *mut ACL,
    about: Local,
}

fn told(status: u32) -> io::Result<()> {
    if status == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(status as i32)) }
}

impl Access {
    fn of(path: &Path) -> io::Result<Self> {
        // With this in front, a name may be as long as it wants, also that of something further below.
        let name: Vec<u16> = r"\\?\".encode_utf16().chain(path.as_os_str().encode_wide()).chain([0]).collect();
        let (mut list, mut about) = (null_mut(), null_mut());
        let (none, what) = (null_mut(), DACL_SECURITY_INFORMATION);
        let from = name.as_ptr();
        told(unsafe {
            GetNamedSecurityInfoW(from, SE_FILE_OBJECT, what, none, none, &mut list, null_mut(), &mut about)
        })?;
        Ok(Self { name, list, about: Local(about) })
    }

    /// Everything that is allowed, line by line. What is forbidden does not matter here: it closes more, never less.
    fn grants(&self) -> Vec<Grant> {
        let count = if self.list.is_null() { 0 } else { unsafe { (*self.list).AceCount } };
        let line = |at: u16| {
            let mut line = null_mut();
            if unsafe { GetAce(self.list, u32::from(at), &mut line) } == 0 {
                return None;
            }
            let line = line.cast::<ACCESS_ALLOWED_ACE>();
            let head = unsafe { (*line).Header };
            (u32::from(head.AceType) == ACCESS_ALLOWED_ACE_TYPE).then(|| Grant {
                who: unsafe { Sid::read((&raw mut (*line).SidStart).cast()) },
                what: unsafe { (*line).Mask },
                flags: u32::from(head.AceFlags),
            })
        };
        (0..count).filter_map(line).collect()
    }

    /// The list with this key in it for these things, each with its flags, and without those.
    fn with(&self, key: Key, more: &[(u32, u32)], less: &[Key]) -> io::Result<Local> {
        let less = less.iter().map(|key| (key, REVOKE_ACCESS, (0, NO_INHERITANCE)));
        let mut sids = Vec::new();
        for (key, mode, what) in less.chain(more.iter().map(|what| (&key, GRANT_ACCESS, *what))) {
            sids.extend([(key.sid(), mode, what), (key.capability_sid()?, mode, what)]);
        }
        let entries: Vec<_> = sids.iter().map(|(sid, mode, (what, flags))| entry(sid, *mode, *what, *flags)).collect();
        merged(&entries, self.list)
    }

    /// Takes such a list instead, also for whatever is in there.
    fn change(&self, list: &Local) -> io::Result<()> {
        let (name, what) = (self.name.as_ptr(), DACL_SECURITY_INFORMATION);
        told(unsafe {
            SetNamedSecurityInfoW(name, SE_FILE_OBJECT, what, null_mut(), null_mut(), list.0.cast(), null())
        })
    }

    /// Takes such a list for this folder alone. Nobody looks at what is in there, where others may be at work.
    fn change_alone(&self, list: &Local) -> io::Result<()> {
        let mut new: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
        let (raw, mut control, mut revision) = ((&raw mut new).cast(), 0, 0);
        check(unsafe { GetSecurityDescriptorControl(self.about.0, &mut control, &mut revision) })?;
        check(unsafe { InitializeSecurityDescriptor(raw, SECURITY_DESCRIPTOR_REVISION) })?;
        check(unsafe { SetSecurityDescriptorDacl(raw, 1, list.0.cast(), 0) })?;
        // What it has from the folder above goes on to come from there.
        let own = control & (SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED) | SE_DACL_AUTO_INHERIT_REQ;
        check(unsafe { SetSecurityDescriptorControl(raw, own, own) })?;
        check(unsafe { SetFileSecurityW(self.name.as_ptr(), DACL_SECURITY_INFORMATION, raw) })
    }
}

fn entry(who: &Sid, mode: i32, what: u32, flags: u32) -> EXPLICIT_ACCESS_W {
    let mut entry: EXPLICIT_ACCESS_W = unsafe { std::mem::zeroed() };
    entry.grfAccessPermissions = what;
    entry.grfAccessMode = mode;
    entry.grfInheritance = flags;
    entry.Trustee.TrusteeForm = TRUSTEE_IS_SID;
    entry.Trustee.ptstrName = who.raw().cast();
    entry
}

fn merged(entries: &[EXPLICIT_ACCESS_W], list: *const ACL) -> io::Result<Local> {
    let mut new = null_mut();
    told(unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), list, &mut new) })?;
    Ok(Local(new.cast()))
}

fn flags(path: &Path) -> io::Result<u32> {
    Ok(if std::fs::metadata(path)?.is_dir() { BELOW } else { NO_INHERITANCE })
}

/// The key to a place that a program may read. The first who asks makes one, and it stays with the place, also under another
/// name. Nothing if the place is open to every contained program anyway, as a folder for programs of Windows is.
fn to_read(place: &Path) -> io::Result<Option<Key>> {
    let access = Access::of(place)?;
    if access.list.is_null() {
        return Ok(None);
    }
    let (grants, below) = (access.grants(), flags(place)?);
    let is_here = |grant: &&Grant| grant.what & READ == READ && grant.flags & INHERIT_ONLY_ACE == 0;
    let has = |who: &Sid| grants.iter().filter(is_here).any(|grant| grant.who == *who);
    if has(&Sid::contained()) && (has(&Sid::users()) || has(&Sid::everybody())) {
        return Ok(None);
    }
    // What a program could write to there was only for that one program, and the key to a place above opens more than this.
    let is_own = |grant: &&Grant| grant.flags & INHERITED_ACE == 0 && grant.flags & below == below;
    let only_reads = |grant: &&Grant| grant.what & FILE_WRITE_DATA == 0 && is_own(grant);
    let known = grants.iter().filter(is_here).filter(only_reads).filter_map(|grant| Key::of(&grant.who));
    for key in known {
        let sid = key.capability_sid()?;
        if grants.iter().filter(is_here).filter(only_reads).any(|grant| grant.who == sid) {
            return Ok(Some(key));
        }
    }
    let key = Key::of_place(place, "")?;
    access.change(&access.with(key, &[(READ, below)], &[])?)?;
    Ok(Some(key))
}

/// The key that shows a program that the folder above its own is there, and nothing else about it. Whoever makes a folder with
/// a whole path asks for that first, and would try to make that one as well. Lemma has made it, and it stays the same for all
/// that work in there at the same time. Nothing if the program can see it anyway.
fn to_see(place: &Path) -> io::Result<Option<Key>> {
    let Some(above) = place.parent().filter(|above| above.parent().is_some()) else { return Ok(None) };
    let (access, key) = (Access::of(above)?, Key::of_place(above, "above")?);
    if access.list.is_null() {
        return Ok(None);
    }
    let (grants, sids) = (access.grants(), [key.sid(), key.capability_sid()?]);
    let is_here = |sid: &Sid| grants.iter().any(|grant| grant.who == *sid && grant.what == SEE);
    if !sids.iter().all(is_here) {
        access.change_alone(&access.with(key, &[(SEE, NO_INHERITANCE)], &[])?)?;
    }
    Ok(Some(key))
}

/// Lets this key into a place where a program may write. Whoever worked there before had another one, which is over now.
fn to_write(place: &Path, key: Key) -> io::Result<()> {
    let access = Access::of(place)?;
    let is_old = |grant: &&Grant| grant.what & FILE_WRITE_DATA != 0 && grant.flags & INHERITED_ACE == 0;
    let old: Vec<Key> = access.grants().iter().filter(is_old).filter_map(|grant| Key::of(&grant.who)).collect();
    access.change(&access.with(key, &[(WRITE, NO_INHERITANCE), (WRITE_BELOW, BELOW | INHERIT_ONLY_ACE)], &old)?)
}

/// The keys to all of these places. The first one is only for this run.
pub fn keys(readable: &[String], writable: &[String]) -> io::Result<Vec<Key>> {
    let own = Key::fresh()?;
    let mut keys = vec![own];
    for place in readable {
        keys.extend(to_read(Path::new(place))?.filter(|key| !keys.contains(key)));
    }
    for place in writable.iter().map(Path::new) {
        to_write(place, own)?;
        // A program can do without this.
        keys.extend(to_see(place).ok().flatten().filter(|key| !keys.contains(key)));
    }
    Ok(keys)
}

/// What a helper and everything that it starts are for Windows.
pub struct Guise {
    pub token: OwnedHandle,
    /// The helper builds the sandbox, and for that it needs what the user may do. Only its first thread gets this, and no
    /// process that it starts: they come from the other one.
    pub first: OwnedHandle,
    /// Whom the second question knows.
    only: Vec<Sid>,
}

/// What Windows knows about a token, in memory that is aligned for it.
fn about(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut size = 0;
    unsafe { GetTokenInformation(token, class, null_mut(), 0, &mut size) };
    let mut into = vec![0_usize; (size as usize).div_ceil(size_of::<usize>()).max(1)];
    check(unsafe { GetTokenInformation(token, class, into.as_mut_ptr().cast(), size, &mut size) })?;
    Ok(into)
}

/// Those in such a list, each with its attributes.
fn groups(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<(Sid, u32)>> {
    let told = about(token, class)?;
    let list = told.as_ptr().cast::<TOKEN_GROUPS>();
    let first = unsafe { (&raw const (*list).Groups).cast::<SID_AND_ATTRIBUTES>() };
    let one = |at| unsafe { (Sid::read((*first.add(at)).Sid), (*first.add(at)).Attributes) };
    Ok((0..unsafe { (*list).GroupCount } as usize).map(one).collect())
}

pub fn token_of(process: HANDLE, rights: u32) -> io::Result<OwnedHandle> {
    let mut token = null_mut();
    check(unsafe { OpenProcessToken(process, rights, &mut token) })?;
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

fn user(token: HANDLE) -> io::Result<Sid> {
    let told = about(token, TokenUser)?;
    Ok(unsafe { Sid::read((*told.as_ptr().cast::<TOKEN_USER>()).User.Sid) })
}

/// The same token for which only these count as well.
fn restricted(token: HANDLE, flags: u32, only: &[Sid]) -> io::Result<OwnedHandle> {
    let only: Vec<_> = only.iter().map(|sid| SID_AND_ATTRIBUTES { Sid: sid.raw(), Attributes: 0 }).collect();
    let (count, only) = (only.len() as u32, only.as_ptr());
    let mut made = null_mut();
    check(unsafe { CreateRestrictedToken(token, flags, 0, null(), 0, null(), count, only, &mut made) })?;
    Ok(unsafe { OwnedHandle::from_raw_handle(made) })
}

impl Guise {
    /// For a run with these keys. The first one is its own.
    pub fn new(keys: &[Key]) -> io::Result<Self> {
        let own = keys.first().ok_or(io::ErrorKind::InvalidInput)?.sid();
        let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_IMPERSONATE;
        let mine = token_of(unsafe { GetCurrentProcess() }, rights)?;
        let mine = mine.as_raw_handle();
        let user = user(mine)?;
        let logon = groups(mine, TokenLogonSid)?.into_iter().map(|(sid, _)| sid);
        let only: Vec<_> = [Sid::everybody(), Sid::users()].into_iter().chain(logon).collect();
        let only: Vec<_> = only.into_iter().chain(keys.iter().map(|key| key.sid())).collect();
        if only.contains(&user) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let token = restricted(mine, DISABLE_MAX_PRIVILEGE, &only)?;
        // What these processes make is for the user, and for the second question for this run.
        let ours = [entry(&own, GRANT_ACCESS, GENERIC_ALL, NO_INHERITANCE)];
        let old = about(token.as_raw_handle(), TokenDefaultDacl)?;
        let list = merged(&ours, unsafe { (*old.as_ptr().cast::<TOKEN_DEFAULT_DACL>()).DefaultDacl })?;
        let set = TOKEN_DEFAULT_DACL { DefaultDacl: list.0.cast() };
        let size = size_of::<TOKEN_DEFAULT_DACL>() as u32;
        let raw = token.as_raw_handle();
        check(unsafe { SetTokenInformation(raw, TokenDefaultDacl, (&raw const set).cast(), size) })?;

        // Everything that the user is, once more. The access is the same. But a restricted process may take only a restricted
        // token on, and it has to be able to open it.
        let is_real = |attributes: u32| attributes & (SE_GROUP_USE_FOR_DENY_ONLY | SE_GROUP_INTEGRITY) as u32 == 0;
        let all = groups(mine, TokenGroups)?.into_iter().filter(|(_, attributes)| is_real(*attributes));
        let all: Vec<_> = all.map(|(sid, _)| sid).chain([user.clone()]).collect();
        let whole = restricted(mine, 0, &all)?;
        let ours = [&user, &own].map(|who| entry(who, GRANT_ACCESS, GENERIC_ALL, NO_INHERITANCE));
        let list = merged(&ours, null())?;
        let mut open: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
        let descriptor = (&raw mut open).cast();
        check(unsafe { InitializeSecurityDescriptor(descriptor, 1) })?;
        check(unsafe { SetSecurityDescriptorDacl(descriptor, 1, list.0.cast(), 0) })?;
        let size = size_of::<SECURITY_ATTRIBUTES>() as u32;
        let open = SECURITY_ATTRIBUTES { nLength: size, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
        let (whole, mut first) = (whole.as_raw_handle(), null_mut());
        let (level, kind) = (SecurityImpersonation, TokenImpersonation);
        check(unsafe { DuplicateTokenEx(whole, TOKEN_ALL_ACCESS, &open, level, kind, &mut first) })?;
        Ok(Self { token, first: unsafe { OwnedHandle::from_raw_handle(first) }, only })
    }

    /// Whether this is the token of a program that has nothing but this. Then it is contained as well.
    pub fn is_on(&self, token: HANDLE) -> io::Result<bool> {
        let is_contained = about(token, TokenIsAppContainer)?[0] as u32 != 0;
        let only: Vec<_> = groups(token, TokenRestrictedSids)?.into_iter().map(|(sid, _)| sid).collect();
        let is_same = only.len() == self.only.len() && self.only.iter().all(|sid| only.contains(sid));
        Ok(is_contained && is_same)
    }
}

/// Whether the user's part of the registry is closed for this process, seen by trying. Everything that it starts gets the same
/// token. A thread that has another one must not ask.
#[cfg(feature = "mxc")]
pub fn is_user_closed() -> bool {
    name_of_user().is_ok_and(|user| is_closed(&user))
}

/// What the part of the registry is called that belongs to whoever this process is.
#[cfg(any(feature = "mxc", test))]
fn name_of_user() -> io::Result<Vec<u16>> {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    let user = user(token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY)?.as_raw_handle())?;
    let mut text = null_mut();
    check(unsafe { ConvertSidToStringSidW(user.raw(), &mut text) })?;
    let _owner = Local(text.cast());
    Ok((0..).map(|at| unsafe { *text.add(at) }).take_while(|letter| *letter != 0).collect())
}

/// Whether this thread can open neither this part of the registry nor the variables that are saved there.
#[cfg(any(feature = "mxc", test))]
fn is_closed(user: &[u16]) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND};
    use windows_sys::Win32::System::Registry::*;
    let open = |below: &str| {
        let name: Vec<u16> = user.iter().copied().chain(below.encode_utf16()).chain([0]).collect();
        let mut key = null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_USERS, name.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
        if status == 0 {
            unsafe { RegCloseKey(key) };
        }
        status
    };
    // Whoever has never saved a variable has no such key.
    open("") == ERROR_ACCESS_DENIED && [ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND].contains(&open(r"\Environment"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::System::Threading::SetThreadToken;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("lemma-key-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn with(&self, name: &str, files: &[&str]) -> PathBuf {
            let folder = self.0.join(name);
            fs::create_dir_all(folder.join("below")).unwrap();
            for file in files {
                fs::write(folder.join(file), "here").unwrap();
            }
            folder
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Something of the user's that nobody else needs. It would not outlive the session either.
    struct Marker(Vec<u16>);

    impl Marker {
        fn new() -> Self {
            let name = format!("Software\\LemmaTest-{}\0", std::process::id()).encode_utf16().collect::<Vec<_>>();
            let mut key = null_mut();
            let (volatile, all, into) = (REG_OPTION_VOLATILE, KEY_ALL_ACCESS, &mut key);
            let user = HKEY_CURRENT_USER;
            let made =
                unsafe { RegCreateKeyExW(user, name.as_ptr(), 0, null(), volatile, all, null(), into, null_mut()) };
            assert_eq!(made, 0);
            unsafe { RegCloseKey(key) };
            Self(name)
        }

        fn open(&self) -> u32 {
            let mut key = null_mut();
            let user = HKEY_CURRENT_USER;
            let status = unsafe { RegOpenKeyExW(user, self.0.as_ptr(), 0, KEY_QUERY_VALUE, &mut key) };
            if status == 0 {
                unsafe { RegCloseKey(key) };
            }
            status
        }
    }

    impl Drop for Marker {
        fn drop(&mut self) {
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.0.as_ptr()) };
        }
    }

    fn known(path: &Path) -> Vec<(Key, bool)> {
        let grants = Access::of(path).unwrap().grants();
        grants.iter().filter_map(|line| Some((Key::of(&line.who)?, line.what & FILE_WRITE_DATA != 0))).collect()
    }

    /// What a thread with this token gets to see. Windows asks it both questions but the one about the sandbox.
    fn as_restricted<T: Send>(guise: &Guise, look: impl FnOnce() -> T + Send) -> T {
        let mut taken = null_mut();
        let raw = guise.token.as_raw_handle();
        let (level, kind) = (SecurityImpersonation, TokenImpersonation);
        check(unsafe { DuplicateTokenEx(raw, TOKEN_ALL_ACCESS, null(), level, kind, &mut taken) }).unwrap();
        let taken = unsafe { OwnedHandle::from_raw_handle(taken) };
        std::thread::scope(|scope| {
            let look = move || {
                check(unsafe { SetThreadToken(null(), taken.as_raw_handle()) }).unwrap();
                look()
            };
            scope.spawn(look).join().unwrap()
        })
    }

    #[test]
    fn the_name_of_a_capability_is_the_one_that_windows_knows() {
        // Windows has given this one to nearly every key of the registry.
        let known = [1065365936, 1281604716, 3511738428, 1654721687, 432734479, 3232135806, 4053264122, 3456934681];
        let sid: Vec<_> = [3, 1024].into_iter().chain(known).collect();
        assert_eq!(Sid::capability("registryRead").unwrap(), Sid::new(15, &sid));
        let key = Key(0x0123_4567_89AB_CDEF);
        assert_eq!(key.capability(), "lemmaKey0123456789abcdef");
        assert_eq!((Key::of(&key.sid()), Key::of(&Sid::users())), (Some(key), None));
        assert_eq!(Key::of(&Sid::new(5, &[21, 1, 2, 3, 4])), None);
    }

    #[test]
    fn a_place_keeps_its_key_for_reading_and_gets_a_new_one_for_each_writing() {
        let all = Folder::new("keeps");
        let one = all.with("one", &["a", r"below\b"]);
        let key = to_read(&one).unwrap().unwrap();
        assert_eq!(to_read(&one).unwrap(), Some(key));
        assert_eq!((known(&one), known(&one.join(r"below\b"))), (vec![(key, false)], vec![(key, false)]));
        // It moves with the place, and the name is free for another one.
        let two = all.0.join("two");
        fs::rename(&one, &two).unwrap();
        assert_eq!(to_read(&two).unwrap(), Some(key));
        assert_ne!(to_read(&all.with("one", &["a"])).unwrap(), Some(key));

        let (first, second) = (Key::fresh().unwrap(), Key::fresh().unwrap());
        assert_ne!(first, second);
        for own in [first, second] {
            to_write(&two, own).unwrap();
            fs::write(two.join(own.capability()), "made later").unwrap();
            for place in [&two, &two.join("a"), &two.join(r"below\b"), &two.join(own.capability())] {
                let mut there = known(place);
                there.sort_by_key(|(_, writes)| *writes);
                // For a folder there is one line for itself and one for what is in there.
                there.dedup();
                assert_eq!(there, [(key, false), (own, true)], "{}", place.display());
            }
        }
        // Whoever may only write there does not make it a place for reading.
        let four = all.with("four", &["a"]);
        let file = all.with("five", &["a"]).join("a");
        for place in [&four, &file] {
            to_write(place, first).unwrap();
            assert!(to_read(place).unwrap().is_some_and(|key| key != first), "{}", place.display());
        }
        assert!(to_read(&all.0.join("nowhere")).is_err() && to_write(&all.0.join("nowhere"), first).is_err());
    }

    #[test]
    fn whoever_sees_a_folder_cannot_read_it_and_nothing_in_there_changes() {
        let all = Folder::new("sees");
        let one = all.with("one", &["a"]);
        let lines = |path: &Path| {
            let grants = Access::of(path).unwrap().grants();
            grants.into_iter().map(|line| (line.who.0, line.what, line.flags)).collect::<Vec<_>>()
        };
        // Something that was moved here keeps what it has from where it was, until somebody goes through all of it.
        let (other, moved) = (all.with("other", &["b"]), all.0.join("moved"));
        to_write(&other, Key::fresh().unwrap()).unwrap();
        fs::rename(other.join("b"), &moved).unwrap();
        let (above, below, beside) = (lines(&all.0), lines(&one), lines(&moved));
        let key = to_see(&one).unwrap().unwrap();
        let seen = lines(&all.0);
        // What a folder has from the one above it goes on to come from there.
        let (list, mut control, mut revision) = (Access::of(&all.0).unwrap(), 0, 0);
        assert!(unsafe { GetSecurityDescriptorControl(list.about.0, &mut control, &mut revision) } != 0);
        assert_eq!(control & (SE_DACL_AUTO_INHERITED | SE_DACL_PROTECTED), SE_DACL_AUTO_INHERITED);
        fs::write(all.0.join("made later"), "").unwrap();
        assert_eq!((lines(&moved) == beside, known(&moved).len(), known(&all.0.join("made later"))), (true, 1, vec![]));
        assert_eq!((to_see(&all.0.join("two")).unwrap(), lines(&all.0) == seen), (Some(key), true));
        assert_eq!((seen.len(), lines(&one) == below), (above.len() + 2, true));
        assert!(above.iter().all(|line| seen.contains(line)) && seen.iter().filter(|line| line.1 == SEE).count() == 2);
        // Somebody may read all of it now. That is another key.
        assert!(to_read(&all.0).unwrap().is_some_and(|other| other != key));
        assert_eq!(to_see(&one).unwrap(), Some(key));
        assert_eq!(to_see(Path::new(r"C:\one")).unwrap(), None);
    }

    #[test]
    fn a_place_below_another_one_has_a_key_of_its_own() {
        let all = Folder::new("below");
        for name in ["above first", "below first"] {
            let place = all.with(name, &["a", r"below\b"]);
            let below = place.join("below");
            if name == "below first" {
                to_read(&below).unwrap();
            }
            let (key, own) = (to_read(&place).unwrap().unwrap(), to_read(&below).unwrap().unwrap());
            assert_ne!(key, own);
            assert_eq!((to_read(&place).unwrap(), to_read(&below).unwrap()), (Some(key), Some(own)), "{name}");
            // It opens nothing beside that place.
            assert_eq!(known(&place.join("a")), [(key, false)]);
        }
    }

    #[test]
    fn a_program_has_no_privilege_of_the_user() {
        let guise = Guise::new(&[Key::fresh().unwrap()]).unwrap();
        let mine = token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY).unwrap();
        // How many there are comes first.
        let count = |token: &OwnedHandle| about(token.as_raw_handle(), TokenPrivileges).unwrap()[0] as u32;
        // What is left lets everybody go through a folder that they cannot read.
        assert!(count(&mine) > 1 && count(&guise.token) == 1, "{} {}", count(&mine), count(&guise.token));
    }

    #[test]
    fn whoever_is_the_user_does_not_take_the_registry_for_closed() {
        let (guise, user) = (Guise::new(&[Key::fresh().unwrap()]).unwrap(), name_of_user().unwrap());
        assert!(as_restricted(&guise, || is_closed(&user)));
        assert!(!is_closed(&user));
        // Nobody can say it of somebody who is not there.
        let nobody: Vec<u16> = "S-1-5-21-1-2-3-4".encode_utf16().collect();
        assert!(!is_closed(&nobody));
    }

    #[test]
    fn only_a_key_opens_what_belongs_to_the_user() {
        let (all, marker) = (Folder::new("opens"), Marker::new());
        let [input, work, other] = ["input", "work", "other"].map(|name| all.with(name, &["a", r"below\b"]));
        // Somebody else has a key to this one.
        assert!(to_read(&other).unwrap().is_some());
        let name = |path: &Path| path.to_str().unwrap().to_owned();
        let keys = keys(&[name(&input)], &[name(&work)]).unwrap();
        assert_eq!(keys.len(), 3);
        let guise = Guise::new(&keys).unwrap();
        assert!(fs::read(other.join("a")).is_ok() && marker.open() == 0, "for the user all of it is open");
        as_restricted(&guise, || {
            assert_eq!(marker.open(), ERROR_ACCESS_DENIED);
            for file in ["a", r"below\b"] {
                assert!(fs::read(input.join(file)).is_ok() && fs::read(work.join(file)).is_ok());
                assert!(fs::write(input.join(file), "changed").is_err() && fs::remove_file(input.join(file)).is_err());
                assert!(fs::write(work.join(file), "changed").is_ok());
                assert!(fs::read(other.join(file)).is_err());
            }
            assert!(fs::write(input.join("new"), "new").is_err() && fs::write(work.join(r"below\new"), "new").is_ok());
            assert!(fs::read_dir(&other).is_err() && fs::read_dir(&all.0).is_err());
            // What is above is there, and that is all that anybody hears.
            assert!(all.0.is_dir() && !other.exists() && !all.0.parent().unwrap().exists());
            assert!(fs::create_dir_all(&work).is_ok() && fs::create_dir(all.0.join("new")).is_err());
            // It can change whatever is in its place, and not where that is.
            assert!(fs::rename(work.join("below"), work.join("moved")).is_ok() && fs::remove_dir_all(&work).is_err());
            assert!(fs::create_dir(work.join("made")).is_ok() && fs::write(work.join(r"made\x"), "x").is_ok());
            assert!(work.is_dir());
        });
        // This process is no program in a sandbox, whatever token it has.
        assert!(!guise.is_on(token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY).unwrap().as_raw_handle()).unwrap());
        assert!(!guise.is_on(guise.token.as_raw_handle()).unwrap());
        assert_eq!(fs::read_to_string(input.join("a")).unwrap(), "here");
    }
}
