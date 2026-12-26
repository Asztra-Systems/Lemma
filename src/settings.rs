//! What a person chose last: who pays and which model answers. Nothing in here is secret.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::connect::Auth;
use crate::vault;

/// The content of `cli/settings.json`. Every build keeps what only another one can use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Who pays for new conversations, `chatgpt` or `api_key`.
    pub auth: Option<String>,
    pub chatgpt: Option<Choice>,
    pub api_key: Option<Choice>,
    /// The person has seen what using a plan means.
    pub welcomed: bool,
}

impl Settings {
    /// What was chosen for this way to pay.
    pub fn choice(&mut self, auth: Auth) -> &mut Option<Choice> {
        match auth {
            #[cfg(feature = "chatgpt")]
            Auth::ChatGpt => &mut self.chatgpt,
            Auth::ApiKey => &mut self.api_key,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// The ChatGPT account. A key has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub model: String,
    /// The model's name for people.
    pub name: String,
    pub effort: Option<String>,
}

/// Settings that are missing or unreadable count as no choice at all.
pub fn load(home: &Path) -> Settings {
    vault::read(&path(home)).ok().and_then(|content| serde_json::from_slice(&content).ok()).unwrap_or_default()
}

/// Changes what was saved last, which may be the work of another process.
pub fn update(home: &Path, change: impl FnOnce(&mut Settings)) -> io::Result<()> {
    let path = path(home);
    let _lock = vault::lock(&path, vault::MOMENT)?;
    let mut settings = load(home);
    change(&mut settings);
    vault::replace(&path, &serde_json::to_vec_pretty(&settings)?)
}

fn path(home: &Path) -> PathBuf {
    home.join("cli/settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn changes_from_two_windows_are_both_kept() {
        let home = std::env::temp_dir().join(format!("lemma-settings-{}-both", std::process::id()));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for number in 0..100 {
                    let auth = Some(number.to_string());
                    update(&home, |settings| settings.auth = auth.clone()).unwrap();
                    assert_eq!(load(&home).auth, auth);
                }
            });
            scope.spawn(|| {
                for number in 0..100 {
                    let welcomed = number % 2 == 0;
                    update(&home, |settings| settings.welcomed = welcomed).unwrap();
                    assert_eq!(load(&home).welcomed, welcomed);
                }
            });
        });
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_change_leaves_everything_else_alone() {
        let home = std::env::temp_dir().join(format!("lemma-settings-{}", std::process::id()));
        let choice = |model: &str| Choice { account: None, model: model.into(), name: model.into(), effort: None };
        assert_eq!(load(&home), Settings::default());
        update(&home, |settings| settings.chatgpt = Some(Choice { account: Some("a".into()), ..choice("m1") }))
            .unwrap();
        update(&home, |settings| settings.api_key = Some(choice("m2"))).unwrap();
        let saved = load(&home);
        assert_eq!(saved.chatgpt.unwrap().account.as_deref(), Some("a"));
        assert_eq!(saved.api_key, Some(choice("m2")));

        // Nobody has to repair a broken file by hand.
        let file = home.join("cli/settings.json");
        for broken in ["", "{", "[]", r#"{"api_key":{"model":7}}"#] {
            fs::write(&file, broken).unwrap();
            assert_eq!(load(&home), Settings::default(), "{broken}");
        }
        update(&home, |settings| settings.auth = Some("api_key".into())).unwrap();
        assert_eq!(load(&home).auth.as_deref(), Some("api_key"));
        fs::remove_dir_all(&home).unwrap();
    }
}
