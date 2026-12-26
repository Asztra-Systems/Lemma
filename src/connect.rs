//! Chooses what answers a conversation, who pays for it and which stored credential it may use.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use zeroize::Zeroizing;

use crate::cancel::Cancel;
#[cfg(feature = "chatgpt")]
use crate::chatgpt::{ChatGpt, Plan};
use crate::engine::{Checker, Failure, Provider};
use crate::http::Client;
use crate::openai::{Credential, EFFORTS, Listed, OpenAi, list_models};
use crate::settings::{self, Choice};
use crate::turn::Reason;
use crate::vault::{Protected, Secret, Vault, is_plain};

const API: &str = "https://api.openai.com/v1";
#[cfg(feature = "chatgpt")]
const ISSUER: &str = "https://auth.openai.com";
/// What OpenAI recommends for everyday work. A host cannot choose a model yet.
const HOST_MODEL: &str = "gpt-6.2-sol";
/// The CLI's own key. Hosts have theirs elsewhere.
pub const CLI_KEY: &str = "cli/openai";

macro_rules! instructions {
    () => {
        "You are Lemma, a research assistant. Be accurate and direct. Say what is established, what is conjecture \
            and what you could not check. Never claim that something was computed, looked up or verified unless a \
            result in this conversation shows it."
    };
}
const INSTRUCTIONS: &str = instructions!();
const TERMINAL_INSTRUCTIONS: &str = concat!(
    instructions!(),
    " Your answers appear as plain text in a terminal, so write formulas with Unicode or ASCII characters, not LaTeX."
);

/// What one process may use of the outside world. Nothing on the command line or in the environment can change an
/// address. Tests put together their own.
pub struct Services {
    /// Holds everything that Lemma keeps on disk.
    pub home: PathBuf,
    pub vault: Arc<dyn Vault>,
    pub client: Arc<Client>,
    /// Where models are.
    pub api: String,
    #[cfg(feature = "chatgpt")]
    pub chatgpt: Arc<ChatGpt>,
}

impl Services {
    /// What the executable uses. This reads and contacts nothing yet.
    pub fn real() -> io::Result<Self> {
        let home = home()?;
        let vault: Arc<dyn Vault> = Arc::new(Protected::at(&home));
        #[cfg(feature = "chatgpt")]
        let chatgpt = {
            let browse = Box::new(crate::os::browse);
            Arc::new(ChatGpt::new(home.clone(), vault.clone(), Client::new(true), ISSUER.into(), browse))
        };
        Ok(Self {
            #[cfg(feature = "chatgpt")]
            chatgpt,
            home,
            vault,
            client: Arc::new(Client::new(true)),
            api: API.into(),
        })
    }
}

fn home() -> io::Result<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let home = match set("LEMMA_HOME") {
        Some(home) => Some(home),
        None if cfg!(windows) => set("LOCALAPPDATA").map(|data| data.join("Lemma")),
        None => set("HOME").map(|home| home.join(".lemma")),
    };
    // A relative path would mean another store in every directory.
    home.filter(|home| home.is_absolute()).ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Who pays for a conversation. This never changes while one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    #[cfg(feature = "chatgpt")]
    ChatGpt,
    ApiKey,
}

impl Auth {
    /// The name used by hosts and in the settings.
    pub fn word(self) -> &'static str {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => "chatgpt",
            Self::ApiKey => "api_key",
        }
    }

    /// What stays on the screen for as long as it pays, and where its use can be seen.
    pub fn billing(self) -> &'static [&'static str] {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => &["Using ChatGPT plan", "Manage usage: https://chatgpt.com/settings/usage"],
            Self::ApiKey => &["OpenAI API key"],
        }
    }
}

/// A provider ready for one conversation, and the check its model may ask for.
pub struct Connection {
    /// For the person using it.
    pub name: String,
    /// `None` for the demo, which costs nothing.
    pub auth: Option<Auth>,
    /// The key that pays, if one does. Another one may belong to somebody else.
    pub key: Option<Secret>,
    /// Something to ask in an empty conversation.
    pub suggestion: &'static str,
    pub provider: Box<dyn Provider + Send>,
    pub checker: Option<&'static dyn Checker>,
}

/// What the user of the command line chose before, or their other way to pay if `auth` says so. A choice that no
/// longer works is never replaced by another one.
pub fn chosen(services: &Services, auth: Option<Auth>) -> Result<(Auth, Choice), Failure> {
    let mut settings = settings::load(&services.home);
    let auth = match (auth, settings.auth.as_deref()) {
        (Some(auth), _) => auth,
        #[cfg(feature = "chatgpt")]
        (None, Some("chatgpt")) => Auth::ChatGpt,
        #[cfg(not(feature = "chatgpt"))]
        (None, Some("chatgpt")) => return Err(Failure::new(Reason::Paused, "api_keys_only")),
        (None, Some("api_key")) => Auth::ApiKey,
        (None, _) => return Err(not_connected()),
    };
    Ok((auth, settings.choice(auth).take().ok_or_else(not_connected)?))
}

fn not_connected() -> Failure {
    Failure::new(Reason::Paused, "not_connected")
}

/// Asks which models an account or key can use. This runs none of them.
pub fn models(services: &Services, auth: Auth, account: Option<&str>, cancel: &Cancel) -> Result<Vec<Listed>, Failure> {
    list_models(&services.client, &services.api, &mut *credential(services, auth, account)?.0, cancel)
}

/// What a payer signs its requests with. For a key, that is the key itself.
fn credential(
    services: &Services,
    auth: Auth,
    account: Option<&str>,
) -> Result<(Box<dyn Credential>, Option<Secret>), Failure> {
    #[cfg(not(feature = "chatgpt"))]
    let _ = account;
    Ok(match auth {
        #[cfg(feature = "chatgpt")]
        Auth::ChatGpt => (Box::new(Plan::open(&services.chatgpt, account.unwrap_or_default())?), None),
        Auth::ApiKey => {
            let saved = SavedKey::open(services, CLI_KEY.into());
            let saved = saved.map_err(|code| Failure::new(Reason::Paused, code))?;
            let key = saved.key.clone();
            (Box::new(saved), Some(key))
        }
    })
}

/// Connects the command line. This asks nobody and sends nothing.
pub fn open(services: &Services, auth: Auth, choice: &Choice) -> Result<Connection, Failure> {
    let (credential, key) = credential(services, auth, choice.account.as_deref())?;
    let effort = EFFORTS.iter().find(|(effort, _)| choice.effort.as_deref() == Some(effort));
    let provider = OpenAi {
        client: services.client.clone(),
        api: services.api.clone(),
        model: choice.model.clone(),
        effort: effort.map(|(effort, _)| *effort),
        instructions: TERMINAL_INSTRUCTIONS,
        credential,
    };
    Ok(Connection {
        name: effort.map_or_else(|| choice.name.clone(), |(_, effort)| format!("{} · {effort}", choice.name)),
        auth: Some(auth),
        key,
        suggestion: "Find a counterexample and check it",
        provider: Box::new(provider),
        checker: None,
    })
}

/// Connects a host program with the key that was saved for it. Nothing else in the store is touched, whether or not
/// this works.
pub fn host<'a>(
    services: impl FnOnce() -> Option<&'a Services>,
    profile: Option<&str>,
    auth: Option<&str>,
) -> Result<Connection, &'static str> {
    if !matches!(auth, None | Some("api_key")) {
        return Err("auth_not_allowed");
    }
    let profile = profile.ok_or("api_key_required")?;
    let services = services().ok_or("storage_unavailable")?;
    let credential = SavedKey::open(services, format!("host-{profile}/openai"))?;
    let provider = OpenAi {
        client: services.client.clone(),
        api: services.api.clone(),
        model: HOST_MODEL.into(),
        effort: None,
        instructions: INSTRUCTIONS,
        credential: Box::new(credential),
    };
    Ok(Connection {
        name: HOST_MODEL.into(),
        auth: Some(Auth::ApiKey),
        key: None,
        suggestion: "",
        provider: Box::new(provider),
        checker: None,
    })
}

/// Whether this can name a host program's key.
pub fn is_profile(name: &str) -> bool {
    name.len() <= 64 && is_plain(name)
}

/// The key that a conversation began with. Any other key would change who pays, so then nothing more is sent.
struct SavedKey {
    vault: Arc<dyn Vault>,
    name: String,
    key: Secret,
}

impl SavedKey {
    fn open(services: &Services, name: String) -> Result<Self, &'static str> {
        let key = Self::read(&*services.vault, &name)?;
        Ok(Self { vault: services.vault.clone(), name, key })
    }

    fn read(vault: &dyn Vault, name: &str) -> Result<Secret, &'static str> {
        match vault.read(name) {
            Ok(Some(key)) => Ok(key),
            Ok(None) => Err("api_key_required"),
            Err(_) => Err("storage_unavailable"),
        }
    }
}

impl Credential for SavedKey {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        let paused = |code| Failure::new(Reason::Paused, code);
        let saved = Self::read(&*self.vault, &self.name).map_err(paused)?;
        match Some(saved).filter(|saved| *saved == self.key).map(|key| String::from_utf8(key.to_vec())) {
            Some(Ok(key)) => Ok(Zeroizing::new(key)),
            _ => Err(paused("connection_changed")),
        }
    }
}

#[cfg(feature = "demo")]
pub fn demo() -> Connection {
    Connection {
        name: "Demo, scripted replies".into(),
        auth: None,
        key: None,
        suggestion: crate::demo::QUESTION,
        provider: Box::new(crate::demo::Script),
        checker: Some(&crate::demo::SquareZero),
    }
}
