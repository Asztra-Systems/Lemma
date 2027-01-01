//! Which folder somebody works in, and where a path in there leads. A model names a file by its way from the folder. Nothing that
//! it can write leads out of it, whatever links are in the way.

use std::fs;
use std::io;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

/// Why Lemma does not touch something. The model reads the second part.
pub type Refusal = (&'static str, &'static str);

pub const ODD: Refusal = (
    "invalid",
    "Nothing was done. A path names a file within the folder, such as notes/main.tex, without .., a drive, a \\ at its beginning or \
        signs that Windows does not allow.",
);
pub const OUTSIDE: Refusal =
    ("outside", "Nothing was done. This leads out of the folder through a link, and nothing out there can be used.");
pub const PROTECTED: Refusal = (
    "protected",
    "Nothing was done. Files like this can hold passwords or keys, or belong to Git or to Lemma itself, so nobody gets at them \
        here. The user can do that.",
);
pub const ABSENT: Refusal = ("not_found", "Nothing was done. There is no such file or folder.");
pub const UNREACHABLE: Refusal = (
    "unavailable",
    "Nothing was done. The file cannot be opened right now. Another program may be using it, or the user has no right to it.",
);

/// What nobody gets at through Lemma: whatever usually holds secrets.
const SECRET: [&str; 24] = [
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".docker",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".htpasswd",
    ".git-credentials",
    ".credentials",
    "credentials",
    "credentials.json",
    "secrets.json",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "login data",
    "key4.db",
    "logins.json",
];
/// The same by how a name ends.
const SECRET_ENDS: [&str; 9] = [".pem", ".key", ".pfx", ".p12", ".kdbx", ".ppk", ".jks", ".keystore", ".gpg"];
/// What belongs to somebody else's program.
const OTHERS: [&str; 4] = [".git", ".hg", ".svn", ".jj"];
/// Begins the name of every file that is only there while Lemma writes.
pub const OWN: &str = ".lemma-";

/// Whether this part of a path names something that stays closed.
pub fn is_protected(name: &str) -> bool {
    let name = name.to_lowercase();
    let is_environment = name == ".env" || name.starts_with(".env.") && !name.ends_with(".example");
    is_environment
        || name.starts_with(OWN)
        || SECRET.contains(&&*name)
        || OTHERS.contains(&&*name)
        || SECRET_ENDS.iter().any(|end| name.ends_with(end))
}

/// A folder of a user, as Windows calls it: no short names and no links in it.
#[derive(Clone, Debug)]
pub struct Root {
    path: PathBuf,
    /// The same for people, and for what Lemma remembers.
    pub shown: String,
    /// Folders of Lemma itself, which can lie in there.
    own: Vec<PathBuf>,
    /// Whether this is where people put everything, such as their desktop.
    pub is_wide: bool,
}

/// Whether this is one of the folders in which whole lives collect. OneDrive can have them as well.
fn is_wide(home: &Path, path: &Path) -> bool {
    const ALL: [&str; 6] = ["desktop", "documents", "downloads", "pictures", "music", "videos"];
    let Ok(below) = path.strip_prefix(home) else { return false };
    let parts: Vec<_> = below.iter().map(|part| part.to_string_lossy().to_lowercase()).collect();
    let is_drive = |part: &String| part.starts_with("onedrive") || part == "dropbox";
    match &parts[..] {
        [one] => is_drive(one) || ALL.contains(&&**one),
        [drive, one] => is_drive(drive) && ALL.contains(&&**one),
        _ => false,
    }
}

/// Why a folder is none that a model works in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    Missing,
    /// Too much is in there that has nothing to do with any work, such as in the home of a user.
    Broad,
    /// It belongs to Windows or to other programs.
    System,
    /// Lemma keeps its data in it or above it.
    Own,
}

/// The places that decide what is too broad. They come from outside, so that a test can have others.
#[derive(Clone, Debug, Default)]
pub struct Landmarks {
    pub home: Option<PathBuf>,
    /// Nobody works in any of these, or in what is below.
    pub closed: Vec<PathBuf>,
    /// They are below one of those, and somebody can work there all the same.
    pub open: Vec<PathBuf>,
    /// The folders of Lemma, and the one of them that it writes to. Whoever works above that one works above all conversations.
    pub own: Vec<PathBuf>,
    pub data: Option<PathBuf>,
}

impl Landmarks {
    /// Those of this computer. `data` is where Lemma keeps everything.
    pub fn here(data: &Path) -> Self {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let home = std::env::home_dir();
        let within = |names: &[&str]| -> Vec<PathBuf> {
            names.iter().filter_map(|name| Some(home.as_ref()?.join(name))).collect()
        };
        let mut closed: Vec<PathBuf> = match cfg!(windows) {
            true => ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"]
                .iter()
                .filter_map(|name| set(name))
                .collect(),
            false => [
                "/bin", "/boot", "/dev", "/etc", "/lib", "/proc", "/sbin", "/sys", "/usr", "/var", "/System",
                "/Library",
            ]
            .map(PathBuf::from)
            .into(),
        };
        if cfg!(windows) {
            // They are where they always are, even if nobody says so.
            closed.extend(
                ["C:\\Windows", "C:\\Program Files", "C:\\Program Files (x86)", "C:\\ProgramData"].map(PathBuf::from),
            );
        }
        closed
            .extend(within(&["AppData", "Library", ".ssh", ".aws", ".azure", ".gnupg", ".kube", ".docker", ".config"]));
        let installed = std::env::current_exe().ok().and_then(|own| Some(own.parent()?.to_owned()));
        let own = [Some(data.to_owned()), installed].into_iter().flatten().collect();
        // If nobody says where it is, Windows names its own folder, and that stays closed.
        let open = if cfg!(windows) { within(&["AppData\\Local\\Temp"]) } else { vec![std::env::temp_dir()] };
        Self { open, home, closed, own, data: Some(data.to_owned()) }
    }
}

/// Without the sign that lets a path of Windows be as long as it wants.
fn plain(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_owned(),
        },
        None => text,
    }
}

/// Whether two names are the same for the files of this computer.
pub fn same(one: &str, other: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) { one.to_lowercase() == other.to_lowercase() } else { one == other }
}

/// Whether one path is the other one or below it.
fn is_below(path: &Path, above: &Path) -> bool {
    let mut parts = path.components();
    above.components().all(|part| {
        parts.next().is_some_and(|own| same(&own.as_os_str().to_string_lossy(), &part.as_os_str().to_string_lossy()))
    })
}

impl Root {
    pub fn open(folder: &Path, landmarks: &Landmarks) -> Result<Self, Unfit> {
        let path = fs::canonicalize(folder).ok().filter(|path| path.is_dir()).ok_or(Unfit::Missing)?;
        // A name that is no text can lead anywhere.
        let shown = Some(plain(&path)).filter(|_| path.to_str().is_some()).ok_or(Unfit::Missing)?;
        // The first start of all is before Lemma has any data.
        let real = |path: &PathBuf| match fs::canonicalize(path) {
            Ok(path) => Some(path),
            Err(_) => Some(fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)),
        };
        let is_drive = !path.components().any(|part| matches!(part, Component::Normal(_)));
        let home = landmarks.home.as_ref().and_then(real);
        // Whatever contains a home contains everything of somebody.
        if is_drive || home.as_ref().is_some_and(|home| is_below(home, &path)) {
            return Err(Unfit::Broad);
        }
        let own: Vec<_> = landmarks.own.iter().filter_map(real).collect();
        if own.iter().any(|one| is_below(&path, one))
            || landmarks.data.as_ref().and_then(real).is_some_and(|data| is_below(&data, &path))
        {
            return Err(Unfit::Own);
        }
        let is_in = |all: &[PathBuf]| all.iter().filter_map(real).any(|above| is_below(&path, &above));
        if is_in(&landmarks.closed) && !is_in(&landmarks.open) {
            return Err(Unfit::System);
        }
        if path.components().any(|part| is_protected(&part.as_os_str().to_string_lossy())) {
            return Err(Unfit::System);
        }
        Ok(Self { is_wide: home.is_some_and(|home| is_wide(&home, &path)), path, shown, own })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether it is still there, and still a folder of its own.
    pub fn is_there(&self) -> bool {
        fs::canonicalize(&self.path).is_ok_and(|now| now == self.path && now.is_dir())
    }

    /// Whether Lemma keeps something of its own here.
    pub fn is_own(&self, path: &Path) -> bool {
        self.own.iter().any(|own| is_below(path, own))
    }

    /// Whether something of Lemma lies somewhere in this folder.
    pub fn has_own_below(&self, folder: &Path) -> bool {
        self.own.iter().any(|own| is_below(own, folder))
    }

    /// Where such a path leads, and how the file is really called if it is there. On the way there is no link, and it is none
    /// itself.
    pub fn find(&self, name: &str) -> Result<Found, Refusal> {
        let parts = parts(name)?;
        if parts.iter().any(|part| is_protected(part)) {
            return Err(PROTECTED);
        }
        let (mut path, mut is_there, mut is_folder) = (self.path.clone(), true, true);
        for part in &parts {
            if is_there && !is_folder {
                return Err(ABSENT);
            }
            path.push(part);
            if !is_there {
                continue;
            }
            match fs::symlink_metadata(&path) {
                // A junction is one as well.
                Ok(about) if about.file_type().is_symlink() => return Err(OUTSIDE),
                Ok(about) => is_folder = about.is_dir(),
                Err(error) if error.kind() == io::ErrorKind::NotFound => is_there = false,
                Err(_) => return Err(UNREACHABLE),
            }
        }
        if !is_there {
            if self.is_own(&path) {
                return Err(PROTECTED);
            }
            return Ok(Found { name: parts.join("/"), path, is_there, is_folder: name.ends_with(['/', '\\']) });
        }
        // Windows says what it really is. A short name would hide one that is protected.
        let real = fs::canonicalize(&path).map_err(|_| UNREACHABLE)?;
        let name = self.name(&real).ok_or(OUTSIDE)?;
        if name.split('/').count() != parts.len() {
            return Err(OUTSIDE);
        }
        if name.split('/').any(is_protected) || self.is_own(&real) {
            return Err(PROTECTED);
        }
        Ok(Found { name, path: real, is_there, is_folder })
    }

    /// How a file in here is called from here.
    pub fn name(&self, path: &Path) -> Option<String> {
        let rest = path.strip_prefix(&self.path).ok()?;
        rest.components().map(|part| part.as_os_str().to_str()).collect::<Option<Vec<_>>>().map(|parts| parts.join("/"))
    }
}

/// A file of the folder, or where one could be.
#[derive(Clone, Debug)]
pub struct Found {
    pub name: String,
    pub path: PathBuf,
    pub is_there: bool,
    /// It is one, or somebody means one.
    pub is_folder: bool,
}

impl Found {
    /// The same file by the name that somebody has written, which can have other letters in it.
    pub fn called(self, name: &str, root: &Root) -> Self {
        let name = parts(name).map_or_else(|_| self.name.clone(), |parts| parts.join("/"));
        // Windows tells the two names apart, although they lead to the same file.
        let path = self.path.parent().unwrap_or(root.path()).join(name.rsplit('/').next().unwrap_or(&name));
        Self { name, path, ..self }
    }

    /// The file, if there is one.
    pub fn file(self) -> Result<Self, Refusal> {
        match (self.is_there, self.is_folder) {
            (true, false) => Ok(self),
            (true, true) => Err(("unsupported", "Nothing was done. This is a folder. find_files says what is in it.")),
            (false, _) => Err(ABSENT),
        }
    }
}

/// The parts of a path that stays within a folder. Nothing at all is the folder itself, and that is no file.
fn parts(name: &str) -> Result<Vec<String>, Refusal> {
    let name = if MAIN_SEPARATOR == '\\' { name.replace('\\', "/") } else { name.to_owned() };
    let name = name.strip_prefix("./").unwrap_or(&name);
    let parts: Vec<_> = name.strip_suffix('/').unwrap_or(name).split('/').map(str::to_owned).collect();
    if parts.iter().all(|part| is_part(part)) { Ok(parts) } else { Err(ODD) }
}

/// Whether a file can be called like this on every computer. On Windows some names are devices, and others lose their end.
fn is_part(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let number =
        |rest: &str| matches!(rest, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³");
    let is_device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&&*stem)
        || ["COM", "LPT"].iter().any(|device| stem.strip_prefix(device).is_some_and(number));
    (1..=240).contains(&part.len())
        && !part.contains(|sign: char| sign.is_control() || "<>:\"|?*/\\".contains(sign))
        && !part.ends_with(['.', ' '])
        && !part.starts_with(' ')
        && !is_device
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder for one test.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!("lemma-files-{}", crate::vault::opaque().unwrap()));
            fs::create_dir_all(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }

        pub fn root(&self, name: &str) -> Root {
            fs::create_dir_all(self.0.join(name)).unwrap();
            Root::open(&self.0.join(name), &Landmarks::default()).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_path_stays_in_its_folder() {
        let scratch = Scratch::new();
        let root = scratch.root("Meine Arbeit ∞");
        fs::write(scratch.0.join("secret.txt"), "no").unwrap();
        fs::create_dir_all(root.path().join("notes")).unwrap();
        fs::write(root.path().join("notes/Main.tex"), "yes").unwrap();
        for name in ["notes/Main.tex", "./notes/Main.tex"] {
            assert_eq!(root.find(name).unwrap().file().unwrap().name, "notes/Main.tex");
        }
        if cfg!(windows) {
            assert_eq!(root.find(r"NOTES\main.TEX").unwrap().name, "notes/Main.tex", "the same file has one name");
        }
        assert!(!root.find("new/Ergebnis für n.md").unwrap().is_there);
        for name in [
            "",
            "/",
            ".",
            "..",
            "../secret.txt",
            "notes/../../secret.txt",
            "/etc/passwd",
            "C:/Windows/win.ini",
            "C:secret.txt",
            "//server/share",
            "notes//Main.tex",
            "a\0b",
            "nul",
            "COM1.txt",
            "notes/aux.tex",
            "dot.",
            "blank ",
            "a:b",
            "what?",
        ] {
            assert_eq!(root.find(name).unwrap_err().0, "invalid", "{name:?}");
        }
        for name in
            [".git/config", ".env", ".env.local", "keys/id_rsa", "a/Server.PEM", ".ssh/known_hosts", ".lemma-1.tmp"]
        {
            assert_eq!(root.find(name).unwrap_err().0, "protected", "{name}");
        }
        assert!(root.find(".env.example").is_ok() && root.find("keys.md").is_ok());
    }

    #[test]
    fn no_link_leads_out_or_around() {
        let scratch = Scratch::new();
        let root = scratch.root("work");
        fs::create_dir_all(scratch.0.join("other/deep")).unwrap();
        fs::write(scratch.0.join("other/secret.txt"), "no").unwrap();
        fs::create_dir_all(root.path().join("real")).unwrap();
        #[cfg(windows)]
        for (link, to) in [("out", "other"), ("in", "work\\real")] {
            // Anybody can make a junction, and a symbolic link takes a right that few have.
            let link = root.path().join(link).display().to_string().replace(r"\\?\", "");
            let to = scratch.0.join(to).display().to_string().replace(r"\\?\", "");
            let done = std::process::Command::new("cmd").args(["/c", "mklink", "/J", &link, &to]).output().unwrap();
            assert!(done.status.success());
        }
        #[cfg(unix)]
        for (link, to) in [("out", "other"), ("in", "work/real")] {
            std::os::unix::fs::symlink(scratch.0.join(to), root.path().join(link)).unwrap();
        }
        for name in ["out", "out/secret.txt", "out/deep/new.txt", "in/new.txt"] {
            assert_eq!(root.find(name).unwrap_err().0, "outside", "{name}");
        }
    }

    #[test]
    fn nobody_works_in_a_whole_home_or_in_what_is_not_theirs() {
        let scratch = Scratch::new();
        let at = |name: &str| {
            fs::create_dir_all(scratch.0.join(name)).unwrap();
            scratch.0.join(name)
        };
        let landmarks = Landmarks {
            home: Some(at("users/ada")),
            closed: vec![at("windows"), at("users/ada/AppData")],
            open: vec![at("users/ada/AppData/Temp")],
            own: vec![at("users/ada/AppData/Lemma"), at("users/ada/work/tool")],
            data: Some(scratch.0.join("users/ada/AppData/Lemma")),
        };
        let open = |name: &str| Root::open(&at(name), &landmarks).err();
        for name in ["users", "users/ada"] {
            assert_eq!(open(name), Some(Unfit::Broad), "{name}");
        }
        for name in ["windows", "windows/system32", "users/ada/AppData/Roaming", "x/.git/hooks", "x/.ssh"] {
            assert_eq!(open(name), Some(Unfit::System), "{name}");
        }
        for name in ["users/ada/AppData/Lemma/cli", "users/ada/work/tool"] {
            assert_eq!(open(name), Some(Unfit::Own), "{name}");
        }
        // Before its first start of all, Lemma has no folder, and whoever works above it then works above it later.
        let new = Landmarks { data: Some(scratch.0.join("new/home")), ..Landmarks::default() };
        assert_eq!(Root::open(&at("new"), &new).unwrap_err(), Unfit::Own);
        for name in ["users/ada/work", "users/ada/Desktop", "users/ada/AppData/Temp/try", "users/other"] {
            assert_eq!(open(name), None, "{name}");
        }
        let is_wide = |name: &str| Root::open(&at(name), &landmarks).unwrap().is_wide;
        assert!(is_wide("users/ada/Desktop") && is_wide("users/ada/OneDrive - Uni/Documents"));
        assert!(!is_wide("users/ada/Desktop/thesis") && !is_wide("users/ada/work") && !is_wide("users/other"));
        let drive = scratch.0.ancestors().last().unwrap();
        assert_eq!(Root::open(drive, &landmarks).unwrap_err(), Unfit::Broad);
        assert_eq!(Root::open(&scratch.0.join("none"), &landmarks).unwrap_err(), Unfit::Missing);
        // What is Lemma's own stays closed in a folder that is fine otherwise.
        let root = Root::open(&at("users/ada/work"), &landmarks).unwrap();
        assert_eq!(root.find("tool/lemma.exe").unwrap_err().0, "protected");
    }
}
