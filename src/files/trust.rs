//! The folders about which somebody has said what a model may do there. Each of them counts for itself: nobody has said anything
//! about what is above, below or beside it.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::place::same;
use crate::vault;

/// What a model may do in a folder at most. `/permissions` can only take something away from that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    /// It may read, write and run programs of the folder.
    Work,
    Read,
    /// It hears nothing of the folder. A word that nobody here knows means that as well.
    #[default]
    #[serde(other)]
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub path: String,
    #[serde(default)]
    pub trust: Trust,
    /// Whether what is in there may get into searches. Missing as long as nobody has said so, and then it may not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct All {
    #[serde(default)]
    folders: Vec<Said>,
}

fn path(home: &Path) -> PathBuf {
    home.join("cli").join("folders.json")
}

fn load(home: &Path) -> io::Result<All> {
    match vault::read(&path(home)) {
        Ok(content) => Ok(serde_json::from_slice(&content)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(All::default()),
        Err(error) => Err(error),
    }
}

/// What somebody has said about exactly this folder. If nobody can read that, nobody has.
pub fn about(home: &Path, folder: &str) -> Option<Said> {
    load(home).ok()?.folders.into_iter().find(|said| same(&said.path, folder))
}

/// Remembers this, or forgets what was said before.
pub fn remember(home: &Path, folder: &str, said: Option<Said>) -> io::Result<()> {
    let path = path(home);
    let _lock = vault::lock(&path, vault::MOMENT)?;
    // What nobody can read stays as it is, so that it can be repaired.
    let mut all = load(home)?;
    all.folders.retain(|one| !same(&one.path, folder));
    all.folders.extend(said);
    vault::replace(&path, &serde_json::to_vec_pretty(&all)?)
}

#[cfg(test)]
mod tests {
    use super::super::place::tests::Scratch;
    use super::*;

    #[test]
    fn trust_is_about_one_folder_and_a_file_that_nobody_can_read_says_nothing() {
        let scratch = Scratch::new();
        let home = &scratch.0;
        let work = |path: &str| Said { path: path.into(), trust: Trust::Work, web: None };
        remember(home, "C:\\a\\b", Some(work("C:\\a\\b"))).unwrap();
        remember(home, "C:\\c", Some(Said { trust: Trust::Read, web: Some(true), ..work("C:\\c") })).unwrap();
        for other in ["C:\\a", "C:\\a\\b\\c", "C:\\a\\bc", ""] {
            assert_eq!(about(home, other), None, "{other}");
        }
        assert_eq!(about(home, "C:\\c").unwrap().trust, Trust::Read);
        assert_eq!(about(home, "c:\\A\\B").is_some(), cfg!(any(windows, target_os = "macos")));
        remember(home, "C:\\c", None).unwrap();
        assert_eq!((about(home, "C:\\c"), about(home, "C:\\a\\b").unwrap().trust), (None, Trust::Work));
        std::fs::write(path(home), r#"{"folders":[{"path":"C:\\a","trust":"everything"}]}"#).unwrap();
        assert_eq!(about(home, "C:\\a").unwrap().trust, Trust::Nothing);
        std::fs::write(path(home), "{").unwrap();
        assert!(about(home, "C:\\a").is_none() && remember(home, "C:\\a", Some(work("C:\\a"))).is_err());
        assert_eq!(std::fs::read_to_string(path(home)).unwrap(), "{");
    }
}
