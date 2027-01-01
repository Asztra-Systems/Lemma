//! Chooses what answers a conversation, who pays for it and which stored credential it may use.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "chatgpt")]
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use crate::cancel::Cancel;
#[cfg(feature = "chatgpt")]
use crate::cancel::lock;
#[cfg(feature = "chatgpt")]
use crate::chatgpt::{ChatGpt, Plan, State};
use crate::compute::Install;
use crate::engine::{Failure, Limits, Mode, Provider, Tool, Tools};
use crate::http::Client;
use crate::price::{self, Tariff};
use crate::provider::{Credential, EFFORTS, Listed, Traits, Vendor};
use crate::settings::{self, Choice};
use crate::store::{self, Party, Refusal};
use crate::turn::Reason;
use crate::vault::{Locked, MOMENT, Protected, Vault, is_plain, opaque};
use crate::web::Web;
use crate::{anthropic, openai};
#[cfg(feature = "chatgpt")]
use std::sync::Mutex;

#[cfg(feature = "chatgpt")]
const ISSUER: &str = "https://auth.openai.com";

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
    /// Where the models of each provider are.
    pub openai: String,
    pub anthropic: String,
    #[cfg(feature = "chatgpt")]
    pub chatgpt: Arc<ChatGpt>,
    /// Whether OpenAI may keep a model at a question by itself.
    pub native: bool,
    /// Whether a host may run what a model has written.
    pub executes: bool,
    /// What it takes to run programs here. Missing in a build without it. A host only hears of this if it asks.
    pub compute: Option<Arc<Install>>,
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
            openai: openai::FACTS.api.into(),
            anthropic: anthropic::FACTS.api.into(),
            // Such a response can go on for a day, and OpenAI does not say how often it reads everything again. So nobody
            // can promise an amount that it keeps to. This stays off until somebody can.
            native: false,
            // No host can let a model run programs.
            executes: false,
            compute: Install::own().map(Arc::new),
        })
    }

    /// Everything that depends on whose models answer.
    fn provider(
        &self,
        vendor: Vendor,
        workspace: Option<&str>,
        credential: Box<dyn Credential>,
        how: Use<'_>,
    ) -> Box<dyn Provider + Send> {
        let (client, model) = (self.client.clone(), how.model.to_owned());
        let Use { effort, instructions, tariff, .. } = how;
        match vendor {
            Vendor::OpenAi => {
                let api = self.openai.clone();
                Box::new(openai::OpenAi {
                    client,
                    api,
                    model,
                    effort,
                    instructions,
                    tariff,
                    credential,
                    measures: false,
                    native: how.native,
                })
            }
            Vendor::Anthropic => {
                let (api, traits, workspace) = (self.anthropic.clone(), how.traits, workspace.map(str::to_owned));
                Box::new(anthropic::Anthropic {
                    client,
                    api,
                    model,
                    traits,
                    effort,
                    instructions,
                    workspace,
                    tariff,
                    credential,
                })
            }
        }
    }

    /// Asks which models somebody can use. This runs none of them.
    pub fn models(
        &self,
        vendor: Vendor,
        workspace: Option<&str>,
        credential: &mut dyn Credential,
        cancel: &Cancel,
    ) -> Result<Vec<Listed>, Failure> {
        match vendor {
            Vendor::OpenAi => openai::list_models(&self.client, &self.openai, credential, cancel),
            Vendor::Anthropic => anthropic::list_models(&self.client, &self.anthropic, workspace, credential, cancel),
        }
    }
}

/// A model and how it is to be used.
struct Use<'a> {
    model: &'a str,
    traits: Traits,
    effort: Option<&'static str>,
    instructions: &'static str,
    /// Missing if nobody can say what a request costs.
    tariff: Option<Tariff>,
    /// Only for whoever has a key of their own for the command line.
    native: bool,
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

/// How a conversation is paid for. This never changes while one is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    #[cfg(feature = "chatgpt")]
    ChatGpt,
    ApiKey(Vendor),
}

impl Auth {
    /// Every way to pay that this build has.
    pub const ALL: &[Self] = &[
        #[cfg(feature = "chatgpt")]
        Self::ChatGpt,
        Self::ApiKey(Vendor::OpenAi),
        Self::ApiKey(Vendor::Anthropic),
    ];

    /// What arguments, hosts and saved conversations call it, next to the provider.
    pub fn word(self) -> &'static str {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => "chatgpt",
            Self::ApiKey(_) => "api_key",
        }
    }

    /// What the settings call it. Their first version knew only OpenAI.
    pub fn setting(self) -> &'static str {
        match self {
            Self::ApiKey(Vendor::Anthropic) => "anthropic_api_key",
            auth => auth.word(),
        }
    }

    /// What requests to a model cost, or why nobody can say that for certain.
    pub fn tariff(self, model: &str) -> Result<Tariff, Refusal> {
        match self {
            // A plan has no price for each request.
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => Err("cost_of_plan"),
            Self::ApiKey(_) if !price::is_current(store::wall()()) => Err("prices_outdated"),
            Self::ApiKey(vendor) => (vendor.facts().tariff)(model).ok_or("cost_unsupported"),
        }
    }

    /// Whose models answer.
    pub fn vendor(self) -> Vendor {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => Vendor::OpenAi,
            Self::ApiKey(vendor) => vendor,
        }
    }

    /// What stays on the screen for as long as it pays, and where its use can be seen.
    pub fn billing(self) -> &'static [&'static str] {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::ChatGpt => &["Using ChatGPT plan", "Manage usage: https://chatgpt.com/settings/usage"],
            Self::ApiKey(vendor) => vendor.facts().billing,
        }
    }
}

/// A provider ready for one conversation, and the check its model may ask for.
pub struct Connection {
    /// For the person using it.
    pub name: String,
    /// The model without its effort.
    pub label: String,
    /// `None` for the demo, which costs nothing.
    pub auth: Option<Auth>,
    /// Who pays, if the user of the command line can change that.
    pub payer: Option<Payer>,
    /// Who and what a saved conversation stays with. Missing if the payer has no identity yet. It gets one when there is
    /// something to save.
    pub party: Option<Party>,
    pub effort: Option<&'static str>,
    /// An effort that was chosen before and that the model does not accept. Nothing is sent before the user knows.
    pub rejected_effort: Option<String>,
    pub traits: Traits,
    /// Why there can be no limit in dollars, if there can be none.
    pub unpriced: Option<Refusal>,
    /// Whether OpenAI can keep the model at a question by itself, and why not.
    pub native: Result<(), Refusal>,
    /// Something to ask in an empty conversation.
    pub suggestion: &'static str,
    pub provider: Box<dyn Provider + Send>,
    pub checker: Option<&'static dyn Tools>,
}

impl Connection {
    /// Who answers, how and on whose bill, for example `GPT-6.2 Sol with high effort · ChatGPT plan`.
    pub fn title(&self) -> String {
        let effort = EFFORTS.iter().find(|(effort, _)| self.effort == Some(*effort));
        let effort = effort.map(|(_, name)| format!(" with {} effort", name.to_lowercase())).unwrap_or_default();
        let payer = self.auth.map(|auth| format!(" · {}", auth.billing()[0].trim_start_matches("Using ")));
        format!("{}{effort}{}", self.label, payer.unwrap_or_default())
    }

    /// What its model may ask for.
    pub fn tools(&self) -> Vec<Tool> {
        self.checker.map(Tools::tools).unwrap_or_default()
    }

    /// What answers, and how. Effort is nothing that anybody else can choose where the provider does.
    pub fn answers(&self, mode: Mode) -> Vec<&str> {
        match mode {
            Mode::Native => vec![&self.label, "Native Persist", "effort: OpenAI"],
            _ => vec![&self.name],
        }
    }

    /// Whether a question can be worked on like this within these limits.
    pub fn supports(&self, mode: Mode, limits: &Limits) -> Result<(), Refusal> {
        match mode {
            Mode::Persist if !self.traits.tools => return Err("persist_unsupported"),
            // Nobody has a plan for a day of work that has no end in dollars.
            Mode::Native => self.native.and(limits.cost.map(drop).ok_or("native_uncapped"))?,
            _ => {}
        }
        self.allows(limits)
    }

    /// Whether the model can look around in public like that here. Nobody gets less than they have asked for without knowing.
    pub fn searches(&self, web: Web, mode: Mode, limits: &Limits) -> Result<(), Refusal> {
        match web {
            Web::Off => Ok(()),
            _ if mode == Mode::Native => Err("web_native"),
            Web::Cached if self.provider.searches(Web::Live) && !self.provider.searches(web) => Err("web_not_cached"),
            web if !self.provider.searches(web) => Err("web_unsupported"),
            _ if limits.cost.is_some() => Err("web_uncapped"),
            _ => Ok(()),
        }
    }

    /// Whether this can keep to these limits. Nobody accepts a limit that could turn out to be none.
    pub fn allows(&self, limits: &Limits) -> Result<(), Refusal> {
        if limits.cost.is_none() {
            return Ok(());
        }
        // A window can stay open for as long as anybody likes.
        let is_outdated = self.auth.is_some() && self.unpriced.is_none() && !price::is_current(store::wall()());
        self.unpriced.or(is_outdated.then_some("prices_outdated")).map_or(Ok(()), Err)
    }
}

/// Which way to pay somebody asks for. Whatever is missing leaves that open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub vendor: Option<Vendor>,
    /// An [`Auth::word`].
    pub auth: Option<&'static str>,
}

/// What the user of the command line chose last, if it is what they ask for now, or else the only other choice that is.
/// One that no longer works is never replaced by another one, and between two nobody but the user decides.
pub fn chosen(services: &Services, wish: Wish) -> Result<(Auth, Choice), Failure> {
    let mut settings = settings::load(&services.home);
    let fits = |auth: &Auth| {
        wish.vendor.is_none_or(|vendor| vendor == auth.vendor()) && wish.auth.is_none_or(|word| word == auth.word())
    };
    let last = settings.auth.as_deref();
    let could_be_a_plan = wish.auth.is_none() && wish.vendor.is_none_or(|vendor| vendor == Vendor::OpenAi);
    let auth = match Auth::ALL.iter().find(|auth| last == Some(auth.setting())) {
        Some(auth) if fits(auth) => *auth,
        None if could_be_a_plan && last == Some("chatgpt") => return Err(paused("api_keys_only")),
        _ if wish == Wish::default() => return Err(not_connected()),
        _ => {
            let mut others = Auth::ALL.iter().filter(|auth| fits(auth) && settings.choice(**auth).is_some());
            let other = *others.next().ok_or_else(not_connected)?;
            if others.next().is_some() {
                return Err(paused("ambiguous_connection"));
            }
            other
        }
    };
    Ok((auth, settings.choice(auth).take().ok_or_else(not_connected)?))
}

fn not_connected() -> Failure {
    paused("not_connected")
}

/// One particular account or key. If something else takes its place in the store, this does not follow: it only stops
/// working. So whoever holds one cannot end up with another payer.
#[derive(Clone, PartialEq)]
pub enum Payer {
    #[cfg(feature = "chatgpt")]
    Plan(Plan),
    Key(SavedKey),
}

impl Payer {
    /// The account or key that is in the store now. Only for where nobody has been chosen yet, or somebody chooses again.
    pub fn open(services: &Services, auth: Auth, account: Option<&str>) -> Result<Self, Failure> {
        #[cfg(not(feature = "chatgpt"))]
        let _ = account;
        Ok(match auth {
            #[cfg(feature = "chatgpt")]
            Auth::ChatGpt => Self::Plan(Plan::open(&services.chatgpt, account.unwrap_or_default())?),
            Auth::ApiKey(vendor) => Self::Key(SavedKey::open(services, vendor, "cli").map_err(paused)?),
        })
    }

    pub fn auth(&self) -> Auth {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(_) => Auth::ChatGpt,
            Self::Key(key) => Auth::ApiKey(key.vendor),
        }
    }

    /// Everybody who can pay for the command line as things are. This asks nobody and changes nothing.
    pub fn all(services: &Services) -> Vec<Self> {
        let mut payers = Vec::new();
        #[cfg(feature = "chatgpt")]
        for account in services.chatgpt.accounts().unwrap_or_default() {
            payers.extend(Self::open(services, Auth::ChatGpt, Some(&account.id)).ok());
        }
        payers
            .extend(Vendor::ALL.into_iter().filter_map(|vendor| Self::open(services, Auth::ApiKey(vendor), None).ok()));
        payers
    }

    /// What saved conversations call this payer. Nobody without a name can have any.
    pub fn identity(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => plan.identity(),
            Self::Key(key) => key.saved.id.as_deref(),
        }
    }

    /// The account, if this is one.
    pub fn account(&self) -> Option<String> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => Some(plan.id().to_owned()),
            Self::Key(_) => None,
        }
    }

    /// Where in the organization of its key this pays, if that has to be said.
    pub fn workspace(&self) -> Option<&str> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(_) => None,
            Self::Key(key) => key.saved.workspace.as_deref(),
        }
    }

    /// Names this payer in saved conversations. The name says nothing about the account or key, and it stays with them
    /// in their protected record: a session that is renewed keeps it, and a key that is replaced does not hand it on.
    pub fn identify(&mut self) -> Result<String, Failure> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => plan.identify(),
            Self::Key(key) => key.identify().map_err(paused),
        }
    }

    /// Whether this can still pay. It asks nobody.
    pub fn check(&self) -> Result<(), Failure> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => plan.check(),
            Self::Key(key) => key.current().map(drop).map_err(paused),
        }
    }

    /// Like [`Payer::check`], and no other process can replace a key until the result is dropped. An account always stays
    /// the same one, and waiting for its record could mean waiting for a renewal, so that is not held.
    pub fn hold(&self) -> Result<Option<Locked>, Failure> {
        let lock = match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(_) => None,
            Self::Key(key) => Some(key.lock().map_err(|_| paused("storage_unavailable"))?),
        };
        self.check().map(|()| lock)
    }
}

impl Credential for Payer {
    fn bearer(&mut self, deadline: Option<Instant>, cancel: &Cancel) -> Result<Zeroizing<String>, Failure> {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => plan.bearer(deadline, cancel),
            Self::Key(key) => key.bearer(deadline, cancel),
        }
    }

    fn rejected(&mut self, bearer: &str, failure: Failure, deadline: Option<Instant>, cancel: &Cancel) -> Failure {
        match self {
            #[cfg(feature = "chatgpt")]
            Self::Plan(plan) => plan.rejected(bearer, failure, deadline, cancel),
            Self::Key(key) => key.rejected(bearer, failure, deadline, cancel),
        }
    }
}

fn paused(code: &'static str) -> Failure {
    Failure::new(Reason::Paused, code)
}

/// Asks which models an account or key can use. This runs none of them.
pub fn models(services: &Services, payer: &Payer, cancel: &Cancel) -> Result<Vec<Listed>, Failure> {
    services.models(payer.auth().vendor(), payer.workspace(), &mut payer.clone(), cancel)
}

/// Connects the command line with whatever is saved. This asks nobody and sends nothing.
pub fn open(services: &Services, auth: Auth, choice: &Choice) -> Result<Connection, Failure> {
    Ok(connect(services, Payer::open(services, auth, choice.account.as_deref())?, choice))
}

/// Connects the command line with this payer. This does not look whether it can still pay: every request does.
pub fn connect(services: &Services, payer: Payer, choice: &Choice) -> Connection {
    let (auth, identity) = (payer.auth(), payer.identity().map(str::to_owned));
    let traits = choice.traits(auth.vendor());
    let effort = EFFORTS.iter().find(|(effort, _)| choice.effort.as_deref() == Some(effort) && traits.accepts(effort));
    let tariff = auth.tariff(&choice.model);
    let native = match auth {
        _ if !services.native => Err("native_unavailable"),
        Auth::ApiKey(Vendor::OpenAi) if openai::is_native(&choice.model) => Ok(()),
        _ => Err("native_unsupported"),
    };
    let how = Use {
        model: &choice.model,
        traits: traits.clone(),
        effort: effort.map(|(effort, _)| *effort),
        instructions: TERMINAL_INSTRUCTIONS,
        tariff: tariff.ok(),
        native: native.is_ok(),
    };
    Connection {
        name: effort.map_or_else(|| choice.name.clone(), |(_, effort)| format!("{} · {effort}", choice.name)),
        label: choice.name.clone(),
        auth: Some(auth),
        party: identity.map(|identity| party(identity, auth, choice)),
        effort: effort.map(|(effort, _)| *effort),
        rejected_effort: choice.effort.clone().filter(|_| effort.is_none()),
        traits,
        unpriced: tariff.err(),
        native,
        suggestion: "Find a counterexample and check it",
        provider: services.provider(auth.vendor(), payer.workspace(), Box::new(payer.clone()), how),
        payer: Some(payer),
        checker: None,
    }
}

fn party(payer: String, auth: Auth, choice: &Choice) -> Party {
    let (vendor, model, label) = (auth.vendor(), choice.model.clone(), choice.name.clone());
    let (provider, traits) = (vendor.facts().word.into(), Some(choice.traits(vendor)));
    Party { payer, auth: Some(auth.word().into()), provider, model, label, traits }
}

/// What a host asks for. Whatever is missing leaves that open.
#[derive(Clone, Copy, Default)]
pub struct Pick<'a> {
    pub auth: Option<&'a str>,
    /// Who and what the conversation stays with, if it is there already.
    pub saved: Option<&'a Party>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

/// The key of a host program, and nothing about the command line.
#[derive(Clone, Copy)]
pub struct Host<'a> {
    pub profile: Option<&'a str>,
    pub vendor: Vendor,
}

impl Host<'_> {
    /// The model of a saved conversation, or else the one that its provider recommends for everyday work. Nobody gets
    /// another one than they have asked for.
    fn choice(self, pick: &Pick<'_>) -> Result<Choice, &'static str> {
        let models = self.vendor.facts().models;
        let model = match (pick.model, pick.saved) {
            (Some(model), Some(saved)) if model != saved.model => return Err("model_changed"),
            (_, Some(saved)) => &saved.model,
            (Some(model), None) => models.iter().find(|(id, _)| *id == model).ok_or("model_unsupported")?.0,
            (None, None) => models[0].0,
        };
        let (traits, effort) = (pick.saved.and_then(|saved| saved.traits.clone()), pick.effort.map(str::to_owned));
        let choice = Choice { account: None, model: model.into(), name: model.into(), effort, traits };
        match &choice.effort {
            Some(effort) if !choice.traits(self.vendor).accepts(effort) => Err("effort_unsupported"),
            _ => Ok(choice),
        }
    }
}

/// Connects a host program with the key that was saved for it. Nothing else in the store is touched, whether or not
/// this works.
pub fn host<'a>(
    services: impl FnOnce() -> Option<&'a Services>,
    host: Host<'_>,
    pick: &Pick<'_>,
) -> Result<Connection, &'static str> {
    if !matches!(pick.auth, None | Some("api_key")) {
        return Err("auth_not_allowed");
    }
    let (services, key) = host_key(services, host)?;
    let (identity, workspace) = (key.saved.id.clone(), key.saved.workspace.clone());
    hosted(services, host, pick, Auth::ApiKey(host.vendor), identity, workspace.as_deref(), Box::new(key))
}

fn hosted(
    services: &Services,
    host: Host<'_>,
    pick: &Pick<'_>,
    auth: Auth,
    identity: Option<String>,
    workspace: Option<&str>,
    credential: Box<dyn Credential>,
) -> Result<Connection, &'static str> {
    let choice = host.choice(pick)?;
    let traits = choice.traits(host.vendor);
    let effort = EFFORTS.iter().map(|(effort, _)| *effort).find(|effort| choice.effort.as_deref() == Some(effort));
    let tariff = auth.tariff(&choice.model);
    let how = Use {
        model: &choice.model,
        traits: traits.clone(),
        effort,
        instructions: INSTRUCTIONS,
        tariff: tariff.ok(),
        native: false,
    };
    Ok(Connection {
        auth: Some(auth),
        payer: None,
        party: identity.map(|identity| party(identity, auth, &choice)),
        effort,
        rejected_effort: None,
        traits,
        unpriced: tariff.err(),
        native: Err("native_unavailable"),
        suggestion: "",
        provider: services.provider(host.vendor, workspace, credential, how),
        label: choice.name.clone(),
        name: choice.name,
        checker: None,
    })
}

/// The key that is saved for a host program.
pub fn host_key<'a>(
    services: impl FnOnce() -> Option<&'a Services>,
    host: Host<'_>,
) -> Result<(&'a Services, SavedKey), &'static str> {
    let profile = host.profile.ok_or("api_key_required")?;
    let services = services().ok_or("storage_unavailable")?;
    Ok((services, SavedKey::open(services, host.vendor, &format!("host-{profile}"))?))
}

/// Who pays for the saved conversations of a host program. Unlike [`host`], this gives the key an identity if it has
/// none yet.
pub fn host_party<'a>(services: impl FnOnce() -> Option<&'a Services>, host: Host<'_>) -> Result<Party, &'static str> {
    let identity = host_key(services, host)?.1.identify()?;
    Ok(party(identity, Auth::ApiKey(host.vendor), &host.choice(&Pick::default())?))
}

/// Everybody who can pay for the questions of one host program, and what it can do about that. Nobody in here is one of the
/// command line, or of another host.
pub struct Accounts {
    services: Box<dyn Fn() -> Option<&'static Services> + Send + Sync>,
    profile: Option<String>,
    vendor: Vendor,
    #[cfg(feature = "chatgpt")]
    plan: Option<PlanUse>,
}

/// Whoever starts a host session can let it use ChatGPT plans. Without that word nobody gets to an account, and from
/// then on it can only be taken back.
#[cfg(feature = "chatgpt")]
struct PlanUse {
    /// What OpenAI gets to know the host program as.
    agent: String,
    is_allowed: Arc<AtomicBool>,
    service: OnceLock<Arc<ChatGpt>>,
    /// Ends the sign-in that is going on.
    signing: Mutex<Option<Cancel>>,
}

/// Asked before each request, so that none begins after somebody has taken that back.
#[cfg(feature = "chatgpt")]
#[derive(Clone)]
struct Revocable(Plan, Arc<AtomicBool>);

#[cfg(feature = "chatgpt")]
impl Credential for Revocable {
    fn bearer(&mut self, deadline: Option<Instant>, cancel: &Cancel) -> Result<Zeroizing<String>, Failure> {
        let is_allowed = || if self.1.load(Ordering::SeqCst) { Ok(()) } else { Err(paused("auth_not_allowed")) };
        // To renew a token is a request as well, and it can take a while.
        is_allowed()?;
        let bearer = self.0.bearer(deadline, cancel)?;
        is_allowed().map(|()| bearer)
    }

    fn rejected(&mut self, bearer: &str, failure: Failure, deadline: Option<Instant>, cancel: &Cancel) -> Failure {
        if !self.1.load(Ordering::SeqCst) {
            return paused("auth_not_allowed");
        }
        self.0.rejected(bearer, failure, deadline, cancel)
    }
}

const CHATGPT: &str = "chatgpt";

impl Accounts {
    /// `agent` is the name of the host program if it may use ChatGPT plans, and missing if it may not.
    pub fn new(
        services: Box<dyn Fn() -> Option<&'static Services> + Send + Sync>,
        profile: Option<String>,
        vendor: Vendor,
        agent: Option<String>,
    ) -> Self {
        #[cfg(feature = "chatgpt")]
        let plan = agent.filter(|_| vendor == Vendor::OpenAi).map(|agent| PlanUse {
            agent,
            is_allowed: Arc::new(AtomicBool::new(true)),
            service: OnceLock::new(),
            signing: Mutex::default(),
        });
        #[cfg(not(feature = "chatgpt"))]
        let _ = agent;
        Self {
            services,
            profile,
            vendor,
            #[cfg(feature = "chatgpt")]
            plan,
        }
    }

    /// What a host may name as the method that pays. The first one counts if it names none.
    pub fn methods(&self) -> &'static [&'static str] {
        #[cfg(feature = "chatgpt")]
        if self.plan.as_ref().is_some_and(|plan| plan.is_allowed.load(Ordering::SeqCst)) {
            return &["api_key", CHATGPT];
        }
        &["api_key"]
    }

    fn host(&self) -> Host<'_> {
        Host { profile: self.profile.as_deref(), vendor: self.vendor }
    }

    fn named(&self) -> Result<(&'static Services, &str), &'static str> {
        let profile = self.profile.as_deref().ok_or("api_key_required")?;
        Ok(((self.services)().ok_or("storage_unavailable")?, profile))
    }

    pub fn open(&self, pick: &Pick<'_>) -> Result<Connection, &'static str> {
        if pick.auth == Some(CHATGPT) {
            #[cfg(feature = "chatgpt")]
            {
                let (services, plan, identity) = self.plan()?;
                let is_allowed = self.plan.as_ref().ok_or("auth_not_allowed")?.is_allowed.clone();
                let credential = Box::new(Revocable(plan, is_allowed));
                return hosted(services, self.host(), pick, Auth::ChatGpt, Some(identity), None, credential);
            }
            #[cfg(not(feature = "chatgpt"))]
            return Err("auth_not_allowed");
        }
        host(&*self.services, self.host(), pick)
    }

    /// Who pays with this method. Nobody takes the place of somebody who cannot.
    pub fn party(&self, auth: Option<&str>) -> Result<Party, &'static str> {
        match auth {
            #[cfg(feature = "chatgpt")]
            Some(CHATGPT) => {
                let (_, _, identity) = self.plan()?;
                Ok(party(identity, Auth::ChatGpt, &self.host().choice(&Pick::default())?))
            }
            None | Some("api_key") => host_party(&*self.services, self.host()),
            Some(_) => Err("auth_not_allowed"),
        }
    }

    /// The service as this host knows it, if it may.
    #[cfg(feature = "chatgpt")]
    fn service(&self) -> Result<(&'static Services, &Arc<ChatGpt>), &'static str> {
        let plan =
            self.plan.as_ref().filter(|plan| plan.is_allowed.load(Ordering::SeqCst)).ok_or("auth_not_allowed")?;
        let (services, profile) = self.named()?;
        let service =
            plan.service.get_or_init(|| Arc::new(services.chatgpt.of(&format!("host-{profile}"), &plan.agent)));
        Ok((services, service))
    }

    #[cfg(feature = "chatgpt")]
    fn plan(&self) -> Result<(&'static Services, Plan, String), &'static str> {
        let (services, service) = self.service()?;
        let all = service.accounts().map_err(|_| "storage_unavailable")?;
        let account = all.iter().find(|account| account.state == State::Ready).ok_or_else(|| {
            let is_off = all.iter().any(|account| account.state == State::PlanOff);
            if is_off { "plan_off" } else { "signed_out" }
        })?;
        let mut plan = Plan::open(service, &account.id).map_err(|_| "signed_out")?;
        let identity = plan.identify().map_err(|_| "storage_unavailable")?;
        Ok((services, plan, identity))
    }

    /// How things stand with each method. This asks nobody.
    pub fn states(&self) -> serde_json::Value {
        let key = match host_party(&*self.services, self.host()) {
            Ok(party) => json!({"state": "ready", "payer": party.payer}),
            Err("api_key_required") => json!({"state": "missing"}),
            Err(code) => json!({"state": "unavailable", "code": code}),
        };
        json!({"provider": self.vendor.facts().word, "methods": self.methods(),
            "accounts": {"api_key": key, "chatgpt": self.plan_state()}})
    }

    #[cfg(not(feature = "chatgpt"))]
    fn plan_state(&self) -> serde_json::Value {
        json!({"state": "not_in_this_build"})
    }

    #[cfg(feature = "chatgpt")]
    fn plan_state(&self) -> serde_json::Value {
        let accounts = match self.service() {
            Ok((_, service)) => service.accounts(),
            Err("auth_not_allowed") => return json!({"state": "off"}),
            Err(code) => return json!({"state": "unavailable", "code": code}),
        };
        let Ok(accounts) = accounts else {
            return json!({"state": "unavailable", "code": "storage_unavailable"});
        };
        let ready = accounts.iter().find(|account| account.state == State::Ready);
        match ready.or(accounts.first()) {
            Some(account) => {
                let state = match account.state {
                    State::Ready => "ready",
                    State::PlanOff => "plan_off",
                    State::Leaving | State::SignedOut => "signed_out",
                };
                let payer = self.party(Some(CHATGPT)).ok().map(|party| party.payer);
                json!({"state": state, "payer": payer, "label": masked(&account.label)})
            }
            None => json!({"state": "signed_out"}),
        }
    }

    /// Takes the place of whatever key this host has. Questions that began with that one do not go on with the new one.
    pub fn set_key(&self, key: &str, workspace: Option<&str>) -> Result<(), &'static str> {
        let (services, profile) = self.named()?;
        if !is_key(key) || workspace.is_some_and(|workspace| !is_key(workspace)) {
            return Err("key_unusable");
        }
        SavedKey::save_for(profile, services, self.vendor, key, workspace).map_err(|_| "storage_unavailable")
    }

    pub fn remove_key(&self) -> Result<(), &'static str> {
        let (services, profile) = self.named()?;
        SavedKey::remove_for(profile, services, self.vendor)
    }

    /// Opens the browser and waits for the user there. Nobody else gets to see the address. `is_other` is for somebody
    /// who wants another account than the one that was here.
    pub fn sign_in(&self, is_other: bool, cancel: &Cancel) -> Result<(), &'static str> {
        #[cfg(feature = "chatgpt")]
        {
            let (_, service) = self.service()?;
            let all = service.accounts().map_err(|_| "storage_unavailable")?;
            if all.iter().any(|account| account.state == State::Ready) {
                // Whoever wants to change the payer ends with this one first.
                return Err("already_signed_in");
            }
            // Somebody who comes back has the registration that they had, and so their conversations.
            let known = all.iter().find(|_| !is_other).map(|account| &*account.id);
            let plan = self.plan.as_ref().ok_or("auth_not_allowed")?;
            *lock(&plan.signing) = Some(cancel.clone());
            if !plan.is_allowed.load(Ordering::SeqCst) {
                return Err("auth_not_allowed");
            }
            let mut has_browser = true;
            let cancel_it = cancel.clone();
            let account = service.sign_in(known, cancel, &mut |_| {
                has_browser = false;
                cancel_it.trip();
            });
            *lock(&plan.signing) = None;
            match account {
                _ if !plan.is_allowed.load(Ordering::SeqCst) => Err("auth_not_allowed"),
                _ if !has_browser => Err("browser_unavailable"),
                Ok(account) if account.state == State::Ready => Ok(()),
                Ok(_) => Err("plan_off"),
                Err(failure) if failure.reason == Reason::Stopped => Err("cancelled"),
                Err(failure) => Err(known_code(&failure.code)),
            }
        }
        #[cfg(not(feature = "chatgpt"))]
        {
            let _ = (is_other, cancel);
            Err("auth_not_allowed")
        }
    }

    /// Waits for a renewal, because leaving during one would lose the session that it brings.
    pub fn settle(&self) {
        #[cfg(feature = "chatgpt")]
        if let Some(service) = self.plan.as_ref().and_then(|plan| plan.service.get()) {
            service.settle(crate::chatgpt::RENEWAL);
        }
    }

    /// Ends every session of this host. Returns whether OpenAI has confirmed that.
    pub fn sign_out(&self, cancel: &Cancel) -> Result<bool, &'static str> {
        #[cfg(feature = "chatgpt")]
        {
            let (_, service) = self.service()?;
            let all = service.accounts().map_err(|_| "storage_unavailable")?;
            let open: Vec<_> =
                all.iter().filter(|account| matches!(account.state, State::Ready | State::Leaving)).collect();
            if open.is_empty() {
                return Err("signed_out");
            }
            let mut is_confirmed = true;
            for account in open {
                is_confirmed &= service.sign_out(&account.id, cancel).map_err(|failure| known_code(&failure.code))?;
            }
            Ok(is_confirmed)
        }
        #[cfg(not(feature = "chatgpt"))]
        {
            let _ = cancel;
            Err("auth_not_allowed")
        }
    }

    /// From here on nobody uses a plan in this session, and no request begins with one. What is signed in stays so.
    pub fn forbid_plans(&self) {
        #[cfg(feature = "chatgpt")]
        if let Some(plan) = &self.plan {
            plan.is_allowed.store(false, Ordering::SeqCst);
            lock(&plan.signing).iter().for_each(Cancel::trip);
        }
    }
}

/// Enough for the user to know which account this is, and too little for anybody who reads it in a log.
#[cfg(feature = "chatgpt")]
fn masked(label: &str) -> String {
    match label.split_once('@') {
        Some((name, place)) => format!("{}…@{place}", name.chars().take(1).collect::<String>()),
        None => label.to_owned(),
    }
}

/// What can have happened while somebody has signed in or out. Nothing of what a server has said gets any further.
#[cfg(feature = "chatgpt")]
fn known_code(code: &str) -> &'static str {
    const KNOWN: [&str; 9] = [
        "storage_unavailable",
        "no_listener",
        "sign_in_timed_out",
        "sign_in_declined",
        "registration_incomplete",
        "identity_unverified",
        "clock_wrong",
        "other_account",
        "signed_out",
    ];
    KNOWN.into_iter().find(|known| *known == code).unwrap_or("sign_in_failed")
}

/// Whether this can be a key or the name of a workspace. What is wrong with it stays here.
pub fn is_key(text: &str) -> bool {
    (1..=4_096).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Whether this can name a host program's key.
pub fn is_profile(name: &str) -> bool {
    name.len() <= 64 && is_plain(name)
}

/// The key that a conversation began with. Any other key would change who pays, so then nothing more is sent.
#[derive(Clone)]
pub struct SavedKey {
    vault: Arc<dyn Vault>,
    vendor: Vendor,
    /// The command line and every host have their own, and so has every provider.
    name: String,
    saved: Saved,
}

/// What the store has for a key. The first records had nothing but the key itself.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    /// What saved conversations call its payer.
    id: Option<String>,
    key: Zeroizing<String>,
    /// Where in its organization the key pays. Only the user can say that, and only some keys need it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
}

impl Saved {
    /// Whether it is the same key in the same place.
    fn is_like(&self, other: &Self) -> bool {
        self.key == other.key && self.workspace == other.workspace
    }
}

/// What became of a key that was to be deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    Deleted,
    /// There was none any more.
    Missing,
    /// There was another one. It is still there.
    Replaced,
}

/// The same key is still another payer if it was deleted in between. Before it has an identity, nobody can tell.
impl PartialEq for SavedKey {
    fn eq(&self, other: &Self) -> bool {
        let (ours, theirs) = (&self.saved, &other.saved);
        let is_other = ours.id != theirs.id && ours.id.is_some() && theirs.id.is_some();
        self.name == other.name && ours.is_like(theirs) && !is_other
    }
}

impl SavedKey {
    fn open(services: &Services, vendor: Vendor, owner: &str) -> Result<Self, &'static str> {
        let name = format!("{owner}/{}", vendor.facts().word);
        let saved = Self::read(&*services.vault, &name)?;
        Ok(Self { vault: services.vault.clone(), vendor, name, saved })
    }

    /// Saves a new key for the command line. No other process can replace it until the lock is dropped.
    pub fn save(services: &Services, vendor: Vendor, key: &str, workspace: Option<&str>) -> io::Result<(Self, Locked)> {
        Self::save_as("cli", services, vendor, key, workspace)
    }

    /// Saves a new key for a host program, in the same way.
    pub fn save_for(
        profile: &str,
        services: &Services,
        vendor: Vendor,
        key: &str,
        workspace: Option<&str>,
    ) -> io::Result<()> {
        Self::save_as(&format!("host-{profile}"), services, vendor, key, workspace).map(drop)
    }

    pub fn name_for(profile: &str, vendor: Vendor) -> String {
        format!("host-{profile}/{}", vendor.facts().word)
    }

    /// Deletes whatever is saved for a host program, even if nobody can read it.
    pub fn remove_for(profile: &str, services: &Services, vendor: Vendor) -> Result<(), &'static str> {
        let (vault, name) = (&services.vault, Self::name_for(profile, vendor));
        let is_missing = || matches!(vault.read(&name), Ok(None));
        if is_missing() {
            return Err("api_key_required");
        }
        let unavailable = |_| "storage_unavailable";
        let lock = vault.lock(&name, MOMENT).map_err(unavailable)?;
        if is_missing() { Err("api_key_required") } else { vault.remove(&lock).map_err(unavailable) }
    }

    fn save_as(
        owner: &str,
        services: &Services,
        vendor: Vendor,
        key: &str,
        workspace: Option<&str>,
    ) -> io::Result<(Self, Locked)> {
        let saved = Saved { id: None, key: key.to_owned().into(), workspace: workspace.map(str::to_owned) };
        let name = format!("{owner}/{}", vendor.facts().word);
        let mut new = Self { vault: services.vault.clone(), vendor, name, saved };
        let lock = new.lock()?;
        let same = Self::read(&*new.vault, &new.name).ok().filter(|earlier| earlier.is_like(&new.saved));
        new.saved.id = Some(same.and_then(|same| same.id).map_or_else(opaque, Ok)?);
        new.write(&lock, &new.saved)?;
        Ok((new, lock))
    }

    fn write(&self, lock: &Locked, saved: &Saved) -> io::Result<()> {
        self.vault.write(lock, &Zeroizing::new(serde_json::to_vec(saved)?))
    }

    /// See [`Payer::identify`]. Two processes that find a record without an identity agree on one.
    fn identify(&mut self) -> Result<String, &'static str> {
        if let Some(id) = &self.saved.id {
            return Ok(id.clone());
        }
        let unavailable = |_| "storage_unavailable";
        let lock = self.lock().map_err(unavailable)?;
        let mut saved = self.current()?;
        let id = match &saved.id {
            Some(id) => id.clone(),
            None => {
                let id = opaque().map_err(unavailable)?;
                saved.id = Some(id.clone());
                self.write(&lock, &saved).map_err(unavailable)?;
                id
            }
        };
        self.saved = saved;
        Ok(id)
    }

    /// Deletes this key, and no other one that may have taken its place.
    pub fn remove(&self) -> io::Result<Removal> {
        let lock = self.lock()?;
        Ok(match self.current() {
            Err("api_key_required") => Removal::Missing,
            Err("connection_changed") => Removal::Replaced,
            Err(_) => return Err(io::ErrorKind::Other.into()),
            Ok(_) => self.vault.remove(&lock).map(|()| Removal::Deleted)?,
        })
    }

    fn lock(&self) -> io::Result<Locked> {
        self.vault.lock(&self.name, MOMENT)
    }

    /// What is in the store, if it is still this key.
    fn current(&self) -> Result<Saved, &'static str> {
        let saved = Self::read(&*self.vault, &self.name)?;
        let is_same = saved.is_like(&self.saved) && (self.saved.id.is_none() || self.saved.id == saved.id);
        if is_same { Ok(saved) } else { Err("connection_changed") }
    }

    fn read(vault: &dyn Vault, name: &str) -> Result<Saved, &'static str> {
        let content = match vault.read(name) {
            Ok(Some(content)) => content,
            Ok(None) => return Err("api_key_required"),
            Err(_) => return Err("storage_unavailable"),
        };
        // Lemma saves nothing else, so if it is neither, this was not Lemma.
        let saved = match content.first() {
            Some(b'{') => serde_json::from_slice(&content).ok(),
            _ => std::str::from_utf8(&content).ok().map(|key| Saved {
                id: None,
                key: key.to_owned().into(),
                workspace: None,
            }),
        };
        saved.ok_or("connection_changed")
    }
}

impl Credential for SavedKey {
    fn bearer(&mut self, _: Option<Instant>, _: &Cancel) -> Result<Zeroizing<String>, Failure> {
        Ok(self.current().map_err(paused)?.key)
    }
}

#[cfg(feature = "demo")]
pub fn demo() -> Connection {
    let name = || "Demo, scripted replies".to_owned();
    let (payer, provider, model) = ("demo".into(), "demo".into(), "demo".into());
    let traits = Traits { tools: true, ..Traits::default() };
    Connection {
        name: name(),
        label: name(),
        auth: None,
        payer: None,
        party: Some(Party { payer, auth: None, provider, model, label: name(), traits: None }),
        effort: None,
        rejected_effort: None,
        traits,
        unpriced: Some("cost_unsupported"),
        native: Err("native_unavailable"),
        suggestion: crate::demo::QUESTION,
        provider: Box::new(crate::demo::Script),
        checker: Some(&crate::demo::SquareZero),
    }
}
