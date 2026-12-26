//! Sign in with ChatGPT: accounts, their sessions and who may use them. Only the standalone command line gets here.
//!
//! An account is a registration: a client ID that OpenAI issued for one person, one workspace and this computer. Its
//! record outlives the session, so that signing in again returns to it.

pub mod callback;
pub mod id_token;

use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::cancel::{Cancel, lock};
use crate::engine::Failure;
use crate::http::{Client, Request, Trouble, is_harmless};
use crate::openai::{Credential, error_field, unanswered};
use crate::turn::Reason;
use crate::vault::{self, Locked, Secret, Vault};
use callback::{Listener, Return};
use id_token::{Expected, Flaw};

/// Asks for a new registration. OpenAI answers with the client ID that counts from then on.
const NEW_CLIENT: &str = "dynamic_agent_client";
const AGENT: &str = "Lemma CLI";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
/// The permission to use the plan. Being signed in is not enough.
const PLAN_USE: &str = "chatgpt.tokens.use.direct";
const APPLICATION: &str = "cli";

/// How long a person may take in the browser.
const SIGN_IN: Duration = Duration::from_secs(15 * 60);
const REQUEST: Duration = Duration::from_secs(30);
const REVOCATION: Duration = Duration::from_secs(10);
/// The pauses between attempts to end a session.
const PAUSES: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];
/// Longer than another process needs for a renewal.
const LOCKED: Duration = Duration::from_secs(45);
/// The longest that a renewal takes, from waiting for its turn to saving what it brings.
pub const RENEWAL: Duration = LOCKED.saturating_add(REQUEST).saturating_add(Duration::from_secs(10));
/// Seconds before its end at which a token is renewed.
const EARLY: u64 = 300;
/// Seconds that a token must still last to be worth sending.
const USABLE: u64 = 5;
/// How many seconds a token lasts if nobody says.
const USUAL: u64 = 3600;
const ANSWER_BYTES: usize = 256 * 1024;

type Token = Zeroizing<String>;

/// Shows an address in the browser.
pub type Browse = Box<dyn Fn(&str) -> io::Result<()> + Send + Sync>;

/// The sign-in service and what is known about its accounts on this computer.
pub struct ChatGpt {
    home: PathBuf,
    vault: Arc<dyn Vault>,
    /// Asks only about accounts. The client for conversations is another one, because Stop would end a renewal there.
    client: Client,
    issuer: String,
    browse: Browse,
    /// How many renewals are under way.
    renewals: Mutex<u32>,
    settled: Condvar,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    /// Tells accounts apart, also those with the same email address. Comes from the service.
    pub label: String,
    pub state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// The person has not allowed the use of the plan.
    PlanOff,
    /// Nobody uses the last session any more, but the service has not heard that yet.
    Leaving,
    SignedOut,
}

#[derive(Serialize, Deserialize)]
struct Record {
    client_id: String,
    subject: String,
    email: Option<String>,
    label: String,
    host_id: String,
    standing: Standing,
    /// Refresh tokens of sessions that nobody may use any more. They are only here to be revoked.
    leftovers: Vec<Token>,
}

/// How things stand between an account and this computer.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Standing {
    /// With the permission to use the plan.
    SignedIn(Session),
    PlanOff,
    SignedOut,
}

#[derive(Serialize, Deserialize)]
struct Session {
    access: Token,
    /// Missing if the person did not allow access that lasts.
    refresh: Option<Token>,
    /// Seconds since 1970.
    expires_at: u64,
    /// The token took the place of one that was rejected before its time.
    is_replacement: bool,
}

/// What the token address returns. Once there is an answer, the old refresh token is used up, so nothing that could be
/// guessed is a reason to refuse it.
#[derive(Deserialize)]
struct Tokens {
    access_token: Token,
    refresh_token: Option<Token>,
    id_token: Option<Token>,
    token_type: Option<String>,
    /// A number, if the service does as it should.
    expires_in: Option<Value>,
    scope: Option<String>,
}

impl ChatGpt {
    pub fn new(home: PathBuf, vault: Arc<dyn Vault>, client: Client, issuer: String, browse: Browse) -> Self {
        Self { home, vault, client, issuer, browse, renewals: Mutex::default(), settled: Condvar::new() }
    }

    /// Every account that has signed in on this computer.
    pub fn accounts(&self) -> Result<Vec<Account>, Failure> {
        let mut accounts: Vec<_> = self.records()?.into_iter().map(|(name, record)| record.account(&name)).collect();
        accounts.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(accounts)
    }

    /// Lets a person sign in with the browser, either to a known account or to a new one. `show` gets the address if
    /// there is no browser. Nothing that was saved changes unless this succeeds.
    pub fn sign_in(
        &self,
        returning: Option<&str>,
        cancel: &Cancel,
        show: &mut dyn FnMut(&str),
    ) -> Result<Account, Failure> {
        self.vault.check().map_err(storage)?;
        let saved = returning.map(|id| self.record(id)).transpose()?;
        if let Some(id) = returning
            && saved.as_ref().is_some_and(|saved| saved.state() == State::Leaving)
        {
            // Later on, this could end the new session instead.
            self.sign_out(id, cancel)?;
        }
        let host_id = match &saved {
            Some(record) => record.host_id.clone(),
            None => self.host_id().map_err(storage)?,
        };
        let mut client_id = saved.as_ref().map(|record| record.client_id.clone());
        let mut is_first = true;
        let (client_id, nonce, tokens) = loop {
            let nonce = random();
            let (issued, answer) =
                self.authorize(client_id.as_deref(), saved.as_ref(), &host_id, &nonce, cancel, show)?;
            match answer {
                // The code was no good, but the registration is.
                Err(failure) if failure.code == "invalid_grant" && is_first => client_id = Some(issued),
                answer => break (issued, nonce, answer?),
            }
            is_first = false;
        };

        let unverified = || Failure::new(Reason::Failed, "identity_unverified");
        let expected = Expected { issuer: &self.issuer, client_id: &client_id, nonce: &nonce, now: now() };
        let id_token = tokens.id_token.as_ref().ok_or_else(unverified)?;
        let (status, keys) = self.ask("/.well-known/jwks.json", None, REQUEST, cancel)?;
        let identity = id_token::verify(id_token, &accept(status, keys)?, &expected).map_err(|flaw| match flaw {
            Flaw::Time => Failure::new(Reason::Failed, "clock_wrong"),
            Flaw::Other => unverified(),
        })?;

        let name = record_name(&client_id);
        let lock = self.lock_unless_tripped(&name, cancel)?;
        let existing = match self.read(&name) {
            // What nobody can read any more can still be replaced.
            Err(error) if error.kind() == ErrorKind::InvalidData => None,
            existing => existing.map_err(storage)?,
        };
        let existing = existing.or(saved);
        if existing.as_ref().is_some_and(|known| known.subject != identity.subject || known.client_id != client_id) {
            return Err(other_account());
        }
        let label = match &existing {
            Some(known) if known.email == identity.email => known.label.clone(),
            _ => self.label(&name, identity.email.as_deref())?,
        };
        // Nobody knows whether the end of an earlier session would also end the new one. So it waits for the sign-out.
        let leftovers = existing.map(|mut known| {
            known.retire(Standing::SignedOut);
            known.leftovers
        });
        let is_allowed = tokens.allow_plan_use() == Some(true);
        let mut record = Record {
            client_id,
            subject: identity.subject,
            email: identity.email,
            label,
            host_id,
            standing: Standing::SignedIn(tokens.into_session(None, false)),
            leftovers: leftovers.unwrap_or_default(),
        };
        if !is_allowed {
            record.retire(Standing::PlanOff);
        }
        self.write(&lock, &record)?;
        if !is_allowed {
            self.end_leftovers(&lock, &mut record, cancel)?;
        }
        Ok(record.account(&name))
    }

    /// One visit to the browser and the exchange of the code it returns with. Also returns the registration that the
    /// visit was for.
    fn authorize(
        &self,
        client_id: Option<&str>,
        saved: Option<&Record>,
        host_id: &str,
        nonce: &str,
        cancel: &Cancel,
        show: &mut dyn FnMut(&str),
    ) -> Result<(String, Result<Tokens, Failure>), Failure> {
        let (state, verifier) = (random(), Zeroizing::new(random()));
        let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier.as_bytes()));
        let listener = Listener::open(state.clone()).map_err(|_| Failure::new(Reason::Failed, "no_listener"))?;
        let redirect = listener.address();
        let mut query = vec![
            ("response_type", "code"),
            ("client_id", client_id.unwrap_or(NEW_CLIENT)),
            ("ext_agent_host_id", host_id),
            ("redirect_uri", &redirect),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &state),
            ("nonce", nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        if client_id.is_none() {
            query.push(("agent_name_hint", AGENT));
        }
        if saved.is_some_and(|record| matches!(record.standing, Standing::PlanOff)) {
            query.push(("prompt", "consent"));
        }
        let plain = format!("{}/api/accounts/authorize?{}", self.issuer, encode(&query));
        // The ID token could serve as a hint too, but then it would end up in the browser's history and make the
        // address longer than some systems can open.
        let hint = saved.and_then(|record| record.email.as_deref());
        let address =
            hint.map_or_else(|| plain.clone(), |email| format!("{plain}&{}", encode(&[("login_hint", email)])));
        if cancel.tripped() {
            return Err(Trouble::Stopped.into());
        }
        if (self.browse)(&address).is_err() {
            show(&plain);
        }

        let back = listener.wait(Instant::now() + SIGN_IN, cancel).map_err(|trouble| match trouble {
            Trouble::Late => Failure::new(Reason::Failed, "sign_in_timed_out"),
            trouble => trouble.into(),
        })?;
        let (code, issued) = match back {
            Return::Code { code, client_id } => (code, client_id),
            Return::Refused { denied: true } => return Err(Failure::new(Reason::Failed, "sign_in_declined")),
            Return::Refused { denied: false } => return Err(Failure::new(Reason::Failed, "sign_in_failed")),
        };
        let client_id = match (client_id, issued) {
            (Some(known), None) => known.to_owned(),
            (Some(known), Some(issued)) if issued == known => issued,
            (Some(_), Some(_)) => return Err(other_account()),
            (None, Some(issued)) if is_harmless(&issued) && issued != NEW_CLIENT => issued,
            (None, _) => return Err(Failure::new(Reason::Failed, "registration_incomplete")),
        };
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("resource", RESOURCE),
        ];
        let tokens = self.tokens(&form, cancel);
        Ok((client_id, tokens))
    }

    /// Ends every session of an account, here and at the service, or finishes that. Returns whether the service has
    /// confirmed it.
    pub fn sign_out(&self, id: &str, cancel: &Cancel) -> Result<bool, Failure> {
        let lock = self.lock_unless_tripped(&format!("{APPLICATION}/{id}"), cancel)?;
        let mut record = self.record(id)?;
        // Without a refresh token there is nothing to revoke. The access token goes on working for up to an hour.
        let is_out_of_reach = matches!(&record.standing, Standing::SignedIn(Session { refresh: None, .. }));
        if matches!(record.standing, Standing::SignedIn(_)) {
            record.retire(Standing::SignedOut);
            // From here on nobody can use the session, whatever happens to this process.
            self.write(&lock, &record)?;
        }
        Ok(self.end_leftovers(&lock, &mut record, cancel)? && !is_out_of_reach)
    }

    /// Tells the service about sessions that nobody uses any more. Returns whether it has confirmed their end. Either
    /// way they are gone from here.
    fn end_leftovers(&self, lock: &Locked, record: &mut Record, cancel: &Cancel) -> Result<bool, Failure> {
        if record.leftovers.is_empty() {
            return Ok(true);
        }
        let is_confirmed = self.revoke(&record.client_id, &std::mem::take(&mut record.leftovers), cancel);
        self.write(lock, record)?;
        Ok(is_confirmed)
    }

    fn revoke(&self, client_id: &str, tokens: &[Token], cancel: &Cancel) -> bool {
        let mut is_confirmed = true;
        for token in tokens {
            let mut pauses = PAUSES.into_iter();
            is_confirmed &= loop {
                if let Some(is_confirmed) = self.try_to_revoke(client_id, token, cancel) {
                    break is_confirmed;
                }
                // The service does not answer. It would not do that for the other tokens either.
                let Some(pause) = pauses.next() else { return false };
                if cancel.wait_until(Some(Instant::now() + pause)) {
                    return false;
                }
            };
        }
        is_confirmed
    }

    /// Returns `None` if another attempt may do better.
    fn try_to_revoke(&self, client_id: &str, refresh: &str, cancel: &Cancel) -> Option<bool> {
        #[derive(Deserialize)]
        struct Discovery {
            issuer: String,
            revocation_endpoint: String,
        }
        let is_final = |status| (400..500).contains(&status);
        let (status, found) = self.ask("/.well-known/openid-configuration", None, REVOCATION, cancel).ok()?;
        if status != 200 {
            return is_final(status).then_some(false);
        }
        let Ok(found) = serde_json::from_slice::<Discovery>(&found) else { return Some(false) };
        if found.issuer != self.issuer {
            return Some(false);
        }
        let form = [("token", refresh), ("token_type_hint", "refresh_token"), ("client_id", client_id)];
        let (status, _) = self.ask(&found.revocation_endpoint, Some(&form), REVOCATION, cancel).ok()?;
        if status == 200 { Some(true) } else { is_final(status).then_some(false) }
    }

    /// Waits until no renewal is under way. Leaving earlier could lose a session, because its old token is used up.
    pub fn settle(&self, patience: Duration) -> bool {
        let renewals = lock(&self.renewals);
        let wait = self.settled.wait_timeout_while(renewals, patience, |renewals| *renewals > 0);
        *wait.unwrap_or_else(PoisonError::into_inner).0 == 0
    }

    /// Returns a new token for this person, unless somebody else has already seen to it. `rejected` is a token that
    /// did not work although its time was not up.
    fn renew(&self, id: &str, subject: &str, rejected: Option<&str>) -> Result<Token, Failure> {
        let lock = self.vault.lock(&format!("{APPLICATION}/{id}"), LOCKED);
        let mut record = self.record(id)?;
        let session = record.session_of(subject)?;
        let is_usable = match rejected {
            Some(rejected) => *session.access != rejected,
            // Whoever holds the lock for this long does not make a good token worse.
            None => session.is_fresh() || lock.is_err() && session.lasts(USABLE),
        };
        if is_usable {
            return Ok(session.access.clone());
        }
        let lock = lock.map_err(storage)?;
        match self.trade(&lock, &record, session.refresh.as_ref()) {
            Ok(tokens) if tokens.are_for(&record, &self.issuer) => {
                let is_allowed = tokens.allow_plan_use() != Some(false);
                let session = tokens.into_session(session.refresh.clone(), rejected.is_some());
                record.standing = Standing::SignedIn(session);
                if !is_allowed {
                    record.retire(Standing::PlanOff);
                }
            }
            Err(failure) if !is_over(&failure.code) => {
                if rejected.is_none() && session.lasts(USABLE) {
                    return Ok(session.access.clone());
                }
                return Err(match &*failure.code {
                    "storage_unavailable" => failure,
                    "invalid_client" | "unauthorized_client" => {
                        Failure { detail: failure.detail, ..Failure::new(Reason::Paused, "registration_gone") }
                    }
                    _ => Failure { detail: Some(cause(failure)), ..Failure::new(Reason::Paused, "renewal_failed") },
                });
            }
            // The session is over, or the answer is about somebody else.
            _ => record.standing = Standing::SignedOut,
        }
        // Nothing may come between the answer and this. The old refresh token is used up.
        self.write(&lock, &record)?;
        record.session_of(subject).map(|session| session.access.clone())
    }

    /// Exchanges a refresh token for new tokens. That works once, so it has to be possible to save them.
    fn trade(&self, lock: &Locked, record: &Record, refresh: Option<&Token>) -> Result<Tokens, Failure> {
        let refresh = refresh.ok_or_else(|| Failure::new(Reason::Failed, "invalid_grant"))?;
        self.write(lock, record)?;
        let form = [
            ("grant_type", "refresh_token"),
            ("client_id", &record.client_id),
            ("refresh_token", refresh),
            ("resource", RESOURCE),
        ];
        self.tokens(&form, &Cancel::default())
    }

    fn tokens(&self, form: &[(&str, &str)], cancel: &Cancel) -> Result<Tokens, Failure> {
        let (status, content) = self.ask("/api/accounts/oauth/token", Some(form), REQUEST, cancel)?;
        let content = accept(status, content)?;
        let is_bearer = |kind: &String| kind.eq_ignore_ascii_case("bearer");
        let tokens = serde_json::from_slice::<Tokens>(&content).ok();
        tokens
            .filter(|tokens| !tokens.access_token.is_empty() && tokens.token_type.as_ref().is_none_or(is_bearer))
            .ok_or_else(|| unanswered(Trouble::Broken))
    }

    /// Sends a form, or asks for a document. The address is a path at the service or complete.
    fn ask(
        &self,
        address: &str,
        form: Option<&[(&str, &str)]>,
        time: Duration,
        cancel: &Cancel,
    ) -> Result<(u16, Secret), Failure> {
        let url = if address.starts_with('/') { format!("{}{address}", self.issuer) } else { address.to_owned() };
        let body = form.map(|form| ("application/x-www-form-urlencoded", encode(form).into_bytes()));
        let request = Request { url: &url, bearer: None, body };
        let answer = self.client.send(request, Some(Instant::now() + time), cancel);
        let answer = answer.and_then(|response| Ok((response.status, Zeroizing::new(response.bytes(ANSWER_BYTES)?))));
        answer.map_err(unanswered)
    }

    /// Names this computer to the service, always the same way.
    fn host_id(&self) -> io::Result<String> {
        let path = self.home.join(APPLICATION).join("host-id");
        let _lock = vault::lock(&path, LOCKED)?;
        match vault::read(&path).map(String::from_utf8) {
            Ok(Ok(saved)) if saved.starts_with("urn:uuid:") && is_harmless(&saved) => return Ok(saved),
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut id = [0; 16];
        fill(&mut id);
        // A random UUID says so in two places.
        id[6] = id[6] & 0x0f | 0x40;
        id[8] = id[8] & 0x3f | 0x80;
        let id = hex(&id);
        let id = format!("urn:uuid:{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..]);
        vault::replace(&path, id.as_bytes())?;
        Ok(id)
    }

    fn label(&self, name: &str, email: Option<&str>) -> Result<String, Failure> {
        let taken: Vec<_> = self.records()?.into_iter().filter(|(other, _)| other != name).collect();
        let plain = email.unwrap_or("ChatGPT account");
        let numbered = |number| if number == 1 { plain.to_owned() } else { format!("{plain} ({number})") };
        let mut labels = (1..).map(numbered);
        Ok(labels.find(|label| taken.iter().all(|(_, record)| record.label != *label)).expect("endless"))
    }

    fn lock_unless_tripped(&self, name: &str, cancel: &Cancel) -> Result<Locked, Failure> {
        const TURN: Duration = Duration::from_millis(100);
        for _ in 0..LOCKED.as_millis() / TURN.as_millis() {
            match self.vault.lock(name, TURN) {
                Err(error) if error.kind() == ErrorKind::TimedOut => {
                    if cancel.tripped() {
                        return Err(Trouble::Stopped.into());
                    }
                }
                lock => return lock.map_err(storage),
            }
        }
        Err(storage(ErrorKind::TimedOut.into()))
    }

    /// Records that this user cannot read are left out. Nothing could be done with them.
    fn records(&self) -> Result<Vec<(String, Record)>, Failure> {
        let mut names = self.vault.list(APPLICATION).map_err(storage)?;
        names.retain(|name| name.split_once('/').is_some_and(|(_, id)| is_account(id)));
        Ok(names.into_iter().filter_map(|name| self.read(&name).ok()?.map(|record| (name, record))).collect())
    }

    fn record(&self, id: &str) -> Result<Record, Failure> {
        let record = if is_account(id) { self.read(&format!("{APPLICATION}/{id}")).map_err(storage)? } else { None };
        record.ok_or_else(signed_out)
    }

    fn read(&self, name: &str) -> io::Result<Option<Record>> {
        let content = self.vault.read(name)?;
        Ok(content.map(|content| serde_json::from_slice(&content)).transpose()?)
    }

    fn write(&self, lock: &Locked, record: &Record) -> Result<(), Failure> {
        let content = Zeroizing::new(serde_json::to_vec(record).expect("plain data"));
        self.vault.write(lock, &content).map_err(storage)
    }
}

impl Record {
    fn account(&self, name: &str) -> Account {
        let id = name.split_once('/').map_or(name, |(_, id)| id);
        Account { id: id.to_owned(), label: self.label.clone(), state: self.state() }
    }

    fn state(&self) -> State {
        match &self.standing {
            Standing::SignedIn(_) => State::Ready,
            _ if !self.leftovers.is_empty() => State::Leaving,
            Standing::PlanOff => State::PlanOff,
            Standing::SignedOut => State::SignedOut,
        }
    }

    /// Ends the session as far as this computer is concerned. The service still has to hear about it.
    fn retire(&mut self, standing: Standing) {
        if let Standing::SignedIn(session) = std::mem::replace(&mut self.standing, standing) {
            self.leftovers.extend(session.refresh);
        }
    }

    /// The session, if this person may use it for a conversation.
    fn session_of(&self, subject: &str) -> Result<&Session, Failure> {
        if self.subject != subject {
            return Err(Failure::new(Reason::Paused, "connection_changed"));
        }
        match &self.standing {
            Standing::SignedIn(session) => Ok(session),
            Standing::PlanOff => Err(Failure::new(Reason::Paused, "plan_off")),
            Standing::SignedOut => Err(signed_out()),
        }
    }
}

impl Session {
    fn lasts(&self, seconds: u64) -> bool {
        self.expires_at > now() + seconds
    }

    /// Whether it is too early for a renewal, or whether there will never be one.
    fn is_fresh(&self) -> bool {
        self.lasts(if self.refresh.is_some() { EARLY } else { USABLE })
    }
}

impl Tokens {
    /// Whether these allow the use of the plan. A renewal that changes nothing about that need not say.
    fn allow_plan_use(&self) -> Option<bool> {
        self.scope.as_ref().map(|scope| scope.split(' ').any(|scope| scope == PLAN_USE))
    }

    /// Without a new refresh token the previous one goes on working.
    fn into_session(self, previous: Option<Token>, is_replacement: bool) -> Session {
        let seconds = |value: Value| value.as_f64().or_else(|| value.as_str()?.parse().ok());
        let seconds = self.expires_in.and_then(seconds).map_or(USUAL, |seconds| seconds as u64);
        Session {
            access: self.access_token,
            refresh: self.refresh_token.filter(|token| !token.is_empty()).or(previous),
            expires_at: now().saturating_add(seconds),
            is_replacement,
        }
    }

    /// Whether a renewal is about the person who signed in. It need not say.
    fn are_for(&self, record: &Record, issuer: &str) -> bool {
        let token = self.id_token.as_ref();
        token.is_none_or(|token| id_token::names(token, issuer, &record.client_id, &record.subject))
    }
}

/// Lets a conversation use a plan. It stays with the person and registration it began with.
pub struct Plan {
    service: Arc<ChatGpt>,
    id: String,
    subject: String,
}

impl Plan {
    pub fn open(service: &Arc<ChatGpt>, id: &str) -> Result<Self, Failure> {
        let record = service.record(id)?;
        record.session_of(&record.subject)?;
        Ok(Self { service: service.clone(), id: id.to_owned(), subject: record.subject })
    }

    /// Stop and a time limit end the wait for a renewal, never the renewal itself.
    fn renew(&self, rejected: Option<&str>, deadline: Option<Instant>, cancel: &Cancel) -> Result<Token, Failure> {
        struct UnderWay(Arc<ChatGpt>);
        impl Drop for UnderWay {
            fn drop(&mut self) {
                *lock(&self.0.renewals) -= 1;
                self.0.settled.notify_all();
            }
        }
        *lock(&self.service.renewals) += 1;
        let under_way = UnderWay(self.service.clone());
        let (id, subject) = (self.id.clone(), self.subject.clone());
        let rejected = rejected.map(|rejected| Zeroizing::new(rejected.to_owned()));
        let work = move || under_way.0.renew(&id, &subject, rejected.as_ref().map(|rejected| rejected.as_str()));
        match cancel.attend(deadline, work) {
            Ok(Some(result)) => result,
            _ if cancel.tripped() => Err(Trouble::Stopped.into()),
            Ok(None) if deadline.is_some_and(|deadline| deadline <= Instant::now()) => Err(Trouble::Late.into()),
            _ => Err(Failure::new(Reason::Paused, "renewal_failed")),
        }
    }
}

impl Credential for Plan {
    fn bearer(&mut self, deadline: Option<Instant>, cancel: &Cancel) -> Result<Token, Failure> {
        let record = self.service.record(&self.id)?;
        let session = record.session_of(&self.subject)?;
        if session.is_fresh() { Ok(session.access.clone()) } else { self.renew(None, deadline, cancel) }
    }

    /// A policy or an outage can look like this too. Only the sign-in service knows whether the session is over.
    fn rejected(&mut self, bearer: &str, failure: Failure, deadline: Option<Instant>, cancel: &Cancel) -> Failure {
        let is_replacement = self.service.record(&self.id).is_ok_and(|record| {
            record.session_of(&self.subject).is_ok_and(|session| session.is_replacement && *session.access == bearer)
        });
        match self.renew(Some(bearer), deadline, cancel) {
            // The next new token would fare like the last one.
            Ok(_) if is_replacement => Failure { code: "account_rejected".into(), ..failure },
            Ok(_) => Failure { code: "sign_in_renewed".into(), ..failure },
            Err(found) => Failure { detail: failure.detail, ..found },
        }
    }
}

fn storage(error: io::Error) -> Failure {
    let is_taken = error.kind() == ErrorKind::TimedOut;
    Failure::new(Reason::Paused, if is_taken { "account_busy" } else { "storage_unavailable" })
}

fn signed_out() -> Failure {
    Failure::new(Reason::Paused, "signed_out")
}

fn other_account() -> Failure {
    Failure::new(Reason::Failed, "other_account")
}

/// Whether a refresh token will never work again.
fn is_over(code: &str) -> bool {
    matches!(
        code,
        "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused"
    )
}

/// The content of a good answer. A bad one is reduced to its code, because the rest may repeat what was sent.
fn accept(status: u16, content: Secret) -> Result<Secret, Failure> {
    if status == 200 {
        return Ok(content);
    }
    let error = serde_json::from_slice(&content).unwrap_or_default();
    let code = error_field(&error, "code").or_else(|| error_field(&error, "error"));
    let code = code.map_or_else(|| format!("http_{status}"), str::to_owned);
    Err(Failure { detail: Some(format!("HTTP {status}")), ..Failure::new(Reason::Failed, code) })
}

fn cause(failure: Failure) -> String {
    match failure.detail {
        Some(detail) if failure.code.starts_with("http_") => detail,
        Some(detail) => format!("{}, {detail}", failure.code),
        None => failure.code.into_owned(),
    }
}

/// Encodes a query or form.
fn encode(fields: &[(&str, &str)]) -> String {
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    let pairs: Vec<_> =
        fields.iter().map(|(name, value)| format!("{name}={}", utf8_percent_encode(value, KEEP))).collect();
    pairs.join("&")
}

fn is_account(id: &str) -> bool {
    id.starts_with("chatgpt-")
}

/// Client IDs may contain anything, so the name is only derived from one.
fn record_name(client_id: &str) -> String {
    format!("{APPLICATION}/chatgpt-{}", &hex(digest(&SHA256, client_id.as_bytes()).as_ref())[..16])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 256 bits that nobody can guess, as 43 characters that are safe everywhere.
fn random() -> String {
    let mut bytes = [0; 32];
    fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn fill(bytes: &mut [u8]) {
    aws_lc_rs::rand::fill(bytes).expect("the system has random numbers");
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
