//! Accounts and their sessions, against a sign-in service on this computer. Every `ChatGpt` here stands for a process
//! of its own: they share nothing but the files.

mod support;

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::chatgpt::{Account, ChatGpt, Plan, State};
use lemma::engine::Failure;
use lemma::http::Client;
use lemma::provider::Credential;
use lemma::turn::{Bound, Reason};
use lemma::vault::Vault;
use serde_json::{Value, json};
use support::issuer::{DISCOVERY, Issuer, KEYS, Person, RESOURCE, REVOKE, SCOPES, TOKEN, fields, id_token, visit};
use support::server::{Gate, Received, Reply};
use support::vault::Open;
use support::{PATIENCE, Scratch};

type Browser = Arc<dyn Fn(&Issuer, &str) + Send + Sync>;

struct World {
    issuer: Arc<Issuer>,
    scratch: Scratch,
    vault: Arc<Open>,
    browser: Arc<Mutex<Browser>>,
    opened: Arc<Mutex<Vec<String>>>,
    /// Trips if the browser runs into trouble, so that nothing waits for it.
    cancel: Cancel,
}

impl World {
    fn new() -> Self {
        let scratch = Scratch::new();
        let world = Self {
            issuer: Arc::new(Issuer::start(|request, _| panic!("unexpected request for {}", request.path))),
            vault: Arc::new(Open::at(&scratch.path().join("home"), Some(scratch.path().join("vault.log")))),
            scratch,
            browser: Arc::new(Mutex::new(Arc::new(|_, _| {}))),
            opened: Arc::default(),
            cancel: Cancel::default(),
        };
        world.person(Person::new("ada"));
        world
    }

    fn lemma(&self) -> Arc<ChatGpt> {
        let (issuer, browser, opened, cancel) =
            (self.issuer.clone(), self.browser.clone(), self.opened.clone(), self.cancel.clone());
        let browse = move |url: &str| {
            opened.lock().unwrap().push(url.to_owned());
            let (issuer, act, cancel, url) =
                (issuer.clone(), browser.lock().unwrap().clone(), cancel.clone(), url.to_owned());
            thread::spawn(move || {
                if catch_unwind(AssertUnwindSafe(|| act(&issuer, &url))).is_err() {
                    cancel.trip();
                }
            });
            Ok(())
        };
        let home = self.scratch.path().join("home");
        Arc::new(ChatGpt::new(home, self.vault.clone(), Client::new(false), self.issuer.url(), Box::new(browse)))
    }

    fn browser(&self, act: impl Fn(&Issuer, &str) + Send + Sync + 'static) {
        *self.browser.lock().unwrap() = Arc::new(act);
    }

    /// Puts somebody in front of the browser who agrees to everything.
    fn person(&self, person: Person) {
        self.browser(move |issuer, url| assert_eq!(visit(&issuer.authorize(url, &person)).0, 200));
    }

    fn sign_in(&self, lemma: &ChatGpt, returning: Option<&str>) -> Result<Account, Failure> {
        lemma.sign_in(returning, &self.cancel, &mut |address| panic!("no browser for {address}"))
    }

    /// An account whose session lasts this long, and a conversation that uses it.
    fn plan(&self, lemma: &Arc<ChatGpt>, seconds: u64) -> (Account, Plan) {
        self.person(Person { expires_in: seconds, ..Person::new("ada") });
        let known = lemma.accounts().unwrap();
        let account = self.sign_in(lemma, known.first().map(|account| account.id.as_str())).unwrap();
        let plan = Plan::open(lemma, &account.id).unwrap();
        (account, plan)
    }

    /// A conversation with a new session of a known account.
    fn returning(&self, lemma: &Arc<ChatGpt>, account: &Account, seconds: u64) -> Plan {
        self.person(Person { expires_in: seconds, ..Person::new("ada") });
        self.sign_in(lemma, Some(&account.id)).unwrap();
        Plan::open(lemma, &account.id).unwrap()
    }

    /// What Lemma asked for each time it opened the browser.
    fn asked(&self) -> Vec<HashMap<String, String>> {
        self.opened.lock().unwrap().iter().map(|url| fields(url.split_once('?').unwrap().1)).collect()
    }

    fn path(&self, account: &Account) -> PathBuf {
        self.scratch.path().join("home/cli").join(&account.id).with_extension("open")
    }

    fn record(&self, account: &Account) -> Value {
        serde_json::from_slice(&fs::read(self.path(account)).unwrap()).unwrap()
    }

    /// The forms sent to the token address for this grant.
    fn forms(&self, grant: &str) -> Vec<HashMap<String, String>> {
        self.issuer.forms(TOKEN).into_iter().filter(|form| form["grant_type"] == grant).collect()
    }

    fn renewals(&self) -> usize {
        self.forms("refresh_token").len()
    }

    /// Answers every renewal like this.
    fn renew_with(&self, answer: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) {
        self.issuer.intercept(move |request, reply| {
            let renewal = request.body.contains("grant_type=refresh_token");
            if renewal {
                answer(request, reply);
            }
            renewal
        });
    }

    /// Holds every request to this address, then lets the service answer it.
    fn hold(&self, path: &'static str, part: &'static str) -> Arc<Gate> {
        let gate = Gate::new();
        let held = gate.clone();
        self.issuer.intercept(move |request, _| {
            if request.path == path && request.body.contains(part) {
                held.hold();
            }
            false
        });
        gate
    }

    /// Waits until somebody else tries to take the lock of an account.
    fn waits_for_lock(&self, act: impl FnOnce()) {
        let count =
            || fs::read_to_string(self.scratch.path().join("vault.log")).unwrap().matches("lock cli/chatgpt").count();
        let before = count();
        act();
        let start = Instant::now();
        while count() == before {
            assert!(start.elapsed() < PATIENCE, "nobody waits for the lock");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

/// The code of a failure. No failure gives anything away.
fn code<T>(result: Result<T, Failure>) -> String {
    let Err(failure) = result else { return "ok".into() };
    let shown = format!("{failure:?}");
    for secret in ["access-", "refresh-", "code+", "SECRET", "example.com", "127.0.0.1"] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    failure.code.into_owned()
}

fn bearer(plan: &mut Plan) -> Result<String, Failure> {
    plan.bearer(None, &Cancel::default()).map(|bearer| bearer.to_string())
}

/// What a conversation makes of an answer that says this bearer is no good.
fn rejected(plan: &mut Plan, bearer: &str, failure: Failure) -> Failure {
    plan.rejected(bearer, failure, None, &Cancel::default())
}

fn has_tokens(record: &Value) -> bool {
    let record = record.to_string();
    record.contains("access-") || record.contains("refresh-")
}

fn names(form: &HashMap<String, String>) -> Vec<&str> {
    let mut names: Vec<_> = form.keys().map(String::as_str).collect();
    names.sort_unstable();
    names
}

fn is_free(redirect: &str) -> bool {
    TcpListener::bind(redirect.strip_prefix("http://").unwrap().split('/').next().unwrap()).is_ok()
}

#[test]
fn an_account_is_registered_once() {
    let world = World::new();
    let account = world.sign_in(&world.lemma(), None).unwrap();
    assert_eq!((account.label.as_str(), account.state), ("ada@example.com", State::Ready));
    // Later, in another process, the same person comes back.
    let lemma = world.lemma();
    assert_eq!(world.sign_in(&lemma, Some(&account.id)).unwrap(), account);
    assert_eq!(lemma.accounts().unwrap(), std::slice::from_ref(&account));

    let [first, second] = &world.asked()[..] else { panic!("two visits") };
    let common = [
        "client_id",
        "code_challenge",
        "code_challenge_method",
        "ext_agent_host_id",
        "nonce",
        "redirect_uri",
        "resource",
        "response_type",
        "scope",
        "state",
    ];
    let with = |more: &str| {
        let mut names = common.to_vec();
        names.push(more);
        names.sort_unstable();
        names.into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(names(first), with("agent_name_hint"));
    assert_eq!((first["client_id"].as_str(), first["agent_name_hint"].as_str()), ("dynamic_agent_client", "Lemma CLI"));
    assert_eq!(names(second), with("login_hint"));
    assert_eq!((second["client_id"].as_str(), second["login_hint"].as_str()), ("oaiapp_ada", "ada@example.com"));
    assert!(first["ext_agent_host_id"].starts_with("urn:uuid:"));
    assert_eq!(first["ext_agent_host_id"], second["ext_agent_host_id"]);
    for name in ["state", "nonce", "code_challenge"] {
        assert_ne!(first[name], second[name], "{name} is used twice");
    }

    let exchanges = world.forms("authorization_code");
    assert_eq!(exchanges.len(), 2);
    for (form, asked) in exchanges.iter().zip([first, second]) {
        assert_eq!(names(form), ["client_id", "code", "code_verifier", "grant_type", "redirect_uri", "resource"]);
        assert_eq!((form["client_id"].as_str(), &form["redirect_uri"]), ("oaiapp_ada", &asked["redirect_uri"]));
        assert!(is_free(&asked["redirect_uri"]), "still listening");
    }
    // The newest session is the one in use.
    let session = world.record(&account)["standing"]["signed_in"]["refresh"].as_str().unwrap().to_owned();
    assert!(world.issuer.sessions().contains(&session));
}

#[test]
fn nothing_is_exchanged_without_the_right_return() {
    let world = World::new();
    let lemma = world.lemma();
    let account = world.sign_in(&lemma, None).unwrap();
    let (saved, exchanges) = (world.record(&account), world.issuer.forms(TOKEN).len());
    let known = Some(account.id.as_str());
    let denied = |back: &str| back.replace("code=", "error=access_denied&error_description=SECRET&x=");
    let failed = |back: &str| back.replace("code=", "error=server_error&x=");
    let unnamed = |back: &str| back.split("&client_id=").next().unwrap().to_owned();
    let placeholder = |back: &str| back.replace("client_id=oaiapp_ada", "client_id=dynamic_agent_client");
    let another = |back: &str| format!("{back}&client_id=oaiapp_other");
    for (returning, change, expected) in [
        (None, denied as fn(&str) -> String, "sign_in_declined"),
        (known, denied, "sign_in_declined"),
        (None, failed, "sign_in_failed"),
        (None, unnamed, "registration_incomplete"),
        (None, placeholder, "registration_incomplete"),
        // Another registration can belong to another workspace.
        (known, another, "other_account"),
    ] {
        world.browser(move |issuer, url| {
            let back = change(&issuer.authorize(url, &Person::new("ada")));
            assert_eq!(visit(&back.replace("&state=", "&state=x")).0, 400);
            assert_eq!(visit(&back).0, 200);
        });
        assert_eq!(code(world.sign_in(&lemma, returning)), expected);
    }
    assert_eq!(world.issuer.forms(TOKEN).len(), exchanges, "a code was exchanged");
    assert_eq!((world.record(&account), lemma.accounts().unwrap()), (saved, vec![account]));
}

#[test]
fn stop_ends_a_sign_in() {
    let world = World::new();
    let (lemma, cancel) = (world.lemma(), world.cancel.clone());
    world.browser(move |_, _| cancel.trip());
    assert_eq!(code(world.sign_in(&lemma, None)), "stopped");
    assert!(is_free(&world.asked()[0]["redirect_uri"]), "still listening");
    // Whoever stops it even earlier does not get to see the browser.
    assert_eq!(code(world.sign_in(&lemma, None)), "stopped");
    assert_eq!(world.asked().len(), 1);
    assert_eq!((world.issuer.server.connections(), lemma.accounts().unwrap()), (0, vec![]));
}

#[test]
fn a_wrong_identity_changes_nothing() {
    let world = World::new();
    let lemma = world.lemma();
    let account = world.sign_in(&lemma, None).unwrap();
    let saved = world.record(&account);
    let ada = || Person::new("ada");
    for (person, expected) in [
        (Person { forged: true, ..ada() }, "identity_unverified"),
        (Person { claims: |claims| claims["nonce"] = "another".into(), ..ada() }, "identity_unverified"),
        (Person { claims: |claims| claims["aud"] = "oaiapp_other".into(), ..ada() }, "identity_unverified"),
        (Person { claims: |claims| claims["iss"] = "https://issuer.test".into(), ..ada() }, "identity_unverified"),
        (Person { claims: |claims| claims["exp"] = 1.into(), ..ada() }, "clock_wrong"),
        // Somebody else signs in to the same registration.
        (Person { subject: "user-eve".into(), ..ada() }, "other_account"),
    ] {
        world.person(person);
        for returning in [Some(account.id.as_str()), None] {
            assert_eq!(code(world.sign_in(&lemma, returning)), expected);
            assert_eq!(world.record(&account), saved);
        }
    }
    assert_eq!(lemma.accounts().unwrap(), std::slice::from_ref(&account));
    let mut plan = Plan::open(&lemma, &account.id).unwrap();
    assert_eq!(bearer(&mut plan).unwrap(), saved["standing"]["signed_in"]["access"]);
}

#[test]
fn an_account_without_permission_is_kept_but_never_used() {
    let world = World::new();
    let lemma = world.lemma();
    let scope = SCOPES.replace("use.direct", "use.directly");
    world.person(Person { client_id: "oaiapp_other".into(), scope, ..Person::new("ada") });
    let other = world.sign_in(&lemma, None).unwrap();
    assert_eq!((other.state, code(Plan::open(&lemma, &other.id))), (State::PlanOff, "plan_off".into()));
    // Lemma has no use for that session, so it ends it.
    assert_eq!(world.issuer.sessions(), Vec::<String>::new());
    assert!(!has_tokens(&world.record(&other)));
    // Somebody who declines plan use gets no session that could be renewed.
    world.person(Person { scope: "openid profile email".into(), ..Person::new("ada") });
    let account = world.sign_in(&lemma, None).unwrap();
    assert_eq!((account.state, code(Plan::open(&lemma, &account.id))), (State::PlanOff, "plan_off".into()));
    // Choosing the account again is a clear request to turn plan use on. An ordinary return is not.
    world.person(Person::new("ada"));
    assert_eq!(world.sign_in(&lemma, Some(&account.id)).unwrap().state, State::Ready);
    assert_eq!(world.sign_in(&lemma, Some(&account.id)).unwrap().state, State::Ready);
    let prompts: Vec<_> = world.asked().iter().map(|asked| asked.get("prompt").cloned()).collect();
    assert_eq!(prompts, [None, None, Some("consent".into()), None]);
    assert_eq!(world.asked()[2]["client_id"], "oaiapp_ada");
    // Permission can also end while a conversation is open.
    assert_eq!(lemma.sign_out(&account.id, &Cancel::default()), Ok(true));
    let mut plan = world.returning(&lemma, &account, 290);
    let revocations = world.issuer.forms(REVOKE).len();
    world.renew_with(|_, reply| {
        reply.json(
            200,
            &json!({"access_token": "access-x", "refresh_token": "refresh-x", "token_type": "Bearer",
            "expires_in": 3600, "scope": "openid"}),
        );
    });
    assert_eq!(code(bearer(&mut plan)), "plan_off");
    assert_eq!(code(bearer(&mut plan)), "plan_off");
    assert_eq!(world.renewals(), 1);
    // A renewal may be cut off at any time, so it leaves the end of that session to whoever comes next.
    let state = || lemma.accounts().unwrap().into_iter().find(|known| known.id == account.id).unwrap().state;
    assert_eq!((world.issuer.forms(REVOKE).len(), state()), (revocations, State::Leaving));
    assert_eq!(code(Plan::open(&lemma, &account.id)), "plan_off");
    // Signing in again ends it first, and then asks for the permission.
    world.issuer.stop_intercepting();
    assert_eq!(world.sign_in(&world.lemma(), Some(&account.id)).unwrap().state, State::Ready);
    assert_eq!(world.issuer.forms(REVOKE).last().unwrap()["token"], "refresh-x");
    assert_eq!(world.asked().last().unwrap()["prompt"], "consent");
    assert!(!world.record(&account).to_string().contains("refresh-x"));
}

#[test]
fn signing_out_also_ends_sessions_that_were_replaced() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, _) = world.plan(&lemma, 3600);
    // The same person signs in again, also as if they were somebody else.
    world.returning(&lemma, &account, 3600);
    world.person(Person { expires_in: 290, ..Person::new("ada") });
    assert_eq!(world.sign_in(&lemma, None).unwrap(), account);
    // It is not known how much the service ends when it is asked to, so nobody risks the session in use.
    assert_eq!((world.issuer.sessions().len(), world.issuer.forms(REVOKE).len()), (3, 0));
    assert_eq!(code(bearer(&mut Plan::open(&lemma, &account.id).unwrap())), "ok");
    assert_eq!((world.renewals(), world.issuer.sessions().len()), (1, 3));
    assert_eq!(lemma.sign_out(&account.id, &Cancel::default()), Ok(true));
    assert_eq!((world.issuer.sessions(), has_tokens(&world.record(&account))), (vec![], false));

    // A return without permission leaves no session in use.
    world.returning(&lemma, &account, 3600);
    world.person(Person { scope: SCOPES.replace("use.direct", "use.directly"), ..Person::new("ada") });
    assert_eq!(world.sign_in(&lemma, None).unwrap().state, State::PlanOff);
    assert_eq!((world.issuer.sessions(), has_tokens(&world.record(&account))), (vec![], false));
}

#[test]
fn a_session_is_renewed_shortly_before_it_expires() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 310);
    assert_eq!(bearer(&mut plan).unwrap(), world.record(&account)["standing"]["signed_in"]["access"]);
    assert_eq!(world.renewals(), 0);

    let (account, mut plan) = world.plan(&lemma, 290);
    let before = world.record(&account);
    let renewed = bearer(&mut plan).unwrap();
    let after = world.record(&account);
    assert_eq!(after["standing"]["signed_in"]["access"], renewed);
    assert_ne!(before["standing"]["signed_in"]["access"], renewed);
    let [form] = &world.forms("refresh_token")[..] else { panic!("one renewal") };
    assert_eq!(names(form), ["client_id", "grant_type", "refresh_token", "resource"]);
    assert_eq!((form["client_id"].as_str(), form["resource"].as_str()), ("oaiapp_ada", RESOURCE));
    assert_eq!(before["standing"]["signed_in"]["refresh"], form["refresh_token"]);
    // Neither the next request nor the next process has to renew it again.
    assert_eq!(bearer(&mut plan).unwrap(), renewed);
    assert_eq!(bearer(&mut Plan::open(&world.lemma(), &account.id).unwrap()).unwrap(), renewed);
    assert_eq!(world.renewals(), 1);
}

#[test]
fn a_renewal_that_leaves_things_out_changes_only_the_rest() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 290);
    let before = world.record(&account);
    world.renew_with(|_, reply| {
        reply.json(200, &json!({"access_token": "access-x", "token_type": "bearer", "expires_in": 3600}));
    });
    assert_eq!(bearer(&mut plan).unwrap(), "access-x");
    let after = world.record(&account);
    assert_eq!(after["standing"]["signed_in"]["refresh"], before["standing"]["signed_in"]["refresh"]);
}

#[test]
fn a_renewal_is_kept_however_it_describes_itself() {
    let world = World::new();
    let lemma = world.lemma();
    for (number, more) in [
        json!({"token_type": "Bearer", "expires_in": 3600.0}),
        json!({"token_type": "Bearer", "expires_in": "3600"}),
        json!({"token_type": "Bearer", "expires_in": null}),
        json!({"token_type": "Bearer"}),
        json!({"expires_in": 3600}),
    ]
    .into_iter()
    .enumerate()
    {
        let (account, mut plan) = world.plan(&lemma, 290);
        let mut answer = more.clone();
        answer["access_token"] = "access-x".into();
        answer["refresh_token"] = "refresh-x".into();
        world.renew_with(move |_, reply| reply.json(200, &answer));
        // An access token lasts for an hour unless something else is said.
        for _ in 0..2 {
            assert_eq!(bearer(&mut plan).unwrap(), "access-x", "{more}");
        }
        assert_eq!(world.renewals(), number + 1, "{more}");
        assert!(world.record(&account).to_string().contains("refresh-x"), "{more}");
    }
}

#[test]
fn processes_renew_a_session_once() {
    let world = World::new();
    let (account, _) = world.plan(&world.lemma(), 290);
    let gate = world.hold(TOKEN, "grant_type=refresh_token");
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let mut plan = Plan::open(&world.lemma(), &account.id).unwrap();
            thread::spawn(move || bearer(&mut plan).unwrap())
        })
        .collect();
    gate.reached(1);
    gate.open();
    let bearers: Vec<_> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
    assert!(
        bearers.iter().all(|bearer| world.record(&account)["standing"]["signed_in"]["access"] == **bearer),
        "{bearers:?}"
    );
    assert_eq!(world.renewals(), 1);
}

#[test]
fn a_session_that_is_over_is_forgotten() {
    let world = World::new();
    let lemma = world.lemma();
    for (number, code_) in [
        "invalid_grant",
        "invalid_refresh_token",
        "token_expired",
        "refresh_token_expired",
        "refresh_token_invalidated",
        "refresh_token_reused",
    ]
    .into_iter()
    .enumerate()
    {
        world.issuer.stop_intercepting();
        let (account, mut plan) = world.plan(&lemma, 290);
        // Both shapes are in use.
        let answer = if number % 2 == 0 { json!({"error": code_}) } else { json!({"error": {"code": code_}}) };
        world.renew_with(move |_, reply| reply.json(400, &answer));
        assert_eq!(code(bearer(&mut plan)), "signed_out", "{code_}");
        assert_eq!(code(bearer(&mut plan)), "signed_out");
        assert_eq!(code(Plan::open(&lemma, &account.id)), "signed_out");
        assert_eq!(world.renewals(), number + 1, "asked again about a session that is over");
        assert_eq!(lemma.accounts().unwrap(), [Account { state: State::SignedOut, ..account.clone() }]);
        let record = world.record(&account).to_string();
        assert!(
            record.contains("oaiapp_ada") && !record.contains("access-") && !record.contains("refresh-"),
            "{record}"
        );
    }
}

#[test]
fn a_session_without_a_renewal_ends_with_its_token() {
    let world = World::new();
    let lemma = world.lemma();
    let start = |seconds| {
        let scope = SCOPES.replace("offline_access ", "");
        world.person(Person { scope, expires_in: seconds, ..Person::new("ada") });
        let account = world.sign_in(&lemma, None).unwrap();
        (Plan::open(&lemma, &account.id).unwrap(), account)
    };
    let state = || lemma.accounts().unwrap()[0].state;
    // It is used to the end.
    let (mut plan, account) = start(290);
    let access = bearer(&mut plan).unwrap();
    assert_eq!(world.record(&account)["standing"]["signed_in"]["access"], access);
    // Only a new sign-in can help if it is rejected before that.
    assert_eq!(rejected(&mut plan, &access, Failure::new(Reason::Paused, "http_401")).code, "signed_out");
    assert_eq!(state(), State::SignedOut);
    let (mut plan, _) = start(4);
    assert_eq!((code(bearer(&mut plan)).as_str(), state()), ("signed_out", State::SignedOut));
    // The service ends sessions by their refresh token, so nobody can say that this one is over.
    let (_, account) = start(290);
    assert_eq!((lemma.sign_out(&account.id, &Cancel::default()), state()), (Ok(false), State::SignedOut));
    assert_eq!((world.renewals(), world.issuer.forms(REVOKE).len()), (0, 0));
}

#[test]
fn an_outage_does_not_end_a_session() {
    let world = World::new();
    let lemma = world.lemma();
    for (status, body, detail) in [
        (500, "SECRET", "HTTP 500"),
        (503, r#"{"error":"temporarily_unavailable"}"#, "temporarily_unavailable, HTTP 503"),
        (429, r#"{"error":{"code":"slow_down","message":"SECRET"}}"#, "slow_down, HTTP 429"),
        // Waiting does not help here, but the session may still be fine.
        (400, r#"{"error":"invalid_client"}"#, "HTTP 400"),
        (401, r#"{"error":{"code":"unauthorized_client","message":"SECRET"}}"#, "HTTP 401"),
        (401, r#"{"detail":"SECRET"}"#, "HTTP 401"),
        (200, "SECRET", "broken_answer"),
        (200, r#"{"access_token":"","token_type":"Bearer","expires_in":3600}"#, "broken_answer"),
        (200, r#"{"access_token":"access-x","token_type":"mac","expires_in":3600}"#, "broken_answer"),
        (0, "", "broken_answer"),
    ] {
        let failed = if body.contains("_client") { "registration_gone" } else { "renewal_failed" };
        for (seconds, expected) in [(290, "ok"), (0, failed)] {
            world.issuer.stop_intercepting();
            let (account, mut plan) = world.plan(&lemma, seconds);
            let saved = world.record(&account);
            world.renew_with(move |_, reply| if status == 0 { reply.hang_up() } else { reply.full(status, &[], body) });
            // The old token is good until it expires. After that there is nothing to send.
            let result = bearer(&mut plan);
            if let Ok(bearer) = &result {
                assert_eq!(saved["standing"]["signed_in"]["access"], *bearer);
            }
            if let Err(failure) = &result {
                assert_eq!((failure.reason, failure.detail.as_deref()), (Reason::Paused, Some(detail)));
            }
            assert_eq!(code(result), expected, "{status} {body}");
            assert_eq!(world.record(&account), saved);
        }
    }
}

#[test]
fn a_session_that_could_not_be_replaced_is_not_used_up() {
    let world = World::new();
    let lemma = world.lemma();
    for (seconds, expected) in [(290, "ok"), (0, "storage_unavailable")] {
        let (account, mut plan) = world.plan(&lemma, seconds);
        let (saved, before) = (world.record(&account), world.renewals());
        *world.vault.failing.lock().unwrap() = Some(("write", ErrorKind::StorageFull));
        assert_eq!(code(bearer(&mut plan)), expected);
        assert_eq!((world.renewals(), world.record(&account)), (before, saved));
        *world.vault.failing.lock().unwrap() = None;
        assert_eq!(code(bearer(&mut plan)), "ok");
        assert_eq!(world.renewals(), before + 1);
    }
}

#[test]
fn an_account_that_somebody_else_keeps_busy_is_not_a_broken_store() {
    let world = World::new();
    let lemma = world.lemma();
    let (_, mut plan) = world.plan(&lemma, 0);
    *world.vault.failing.lock().unwrap() = Some(("lock", ErrorKind::TimedOut));
    assert_eq!(code(bearer(&mut plan)), "account_busy");
    assert_eq!(code(world.sign_in(&lemma, None)), "account_busy");
}

#[test]
fn a_token_that_still_works_needs_no_lock() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 290);
    let saved = world.record(&account);
    for error in [ErrorKind::TimedOut, ErrorKind::PermissionDenied] {
        *world.vault.failing.lock().unwrap() = Some(("lock", error));
        assert_eq!(bearer(&mut plan).unwrap(), saved["standing"]["signed_in"]["access"]);
    }
    assert_eq!((world.renewals(), world.record(&account)), (0, saved));
}

/// Everything about a time limit but its end is the same as without one.
#[test]
fn a_time_limit_ends_the_wait_for_a_renewal() {
    let world = World::new();
    let lemma = world.lemma();
    let (_, mut plan) = world.plan(&lemma, 0);
    let soon = || Some(Instant::now() + Duration::from_millis(60));
    let gate = world.hold(TOKEN, "grant_type=refresh_token");
    let late = plan.bearer(soon(), &Cancel::default()).unwrap_err();
    assert_eq!((late.reason, &*late.code), (Reason::Limit(Bound::Time), "time"));
    gate.reached(1);
    gate.open();
    // The renewal goes on alone.
    assert!(lemma.settle(PATIENCE));
    let access = bearer(&mut plan).unwrap();
    assert_eq!(world.renewals(), 1);

    let rejection = Failure { detail: Some("HTTP 401".into()), ..Failure::new(Reason::Paused, "http_401") };
    let late = plan.rejected(&access, rejection, soon(), &Cancel::default());
    assert_eq!(
        (late.reason, &*late.code, late.detail.as_deref()),
        (Reason::Limit(Bound::Time), "time", Some("HTTP 401"))
    );
    gate.reached(2);
    gate.open();
    assert!(lemma.settle(PATIENCE));
}

#[test]
fn stop_does_not_lose_a_renewal() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 290);
    let gate = world.hold(TOKEN, "grant_type=refresh_token");
    let cancel = Cancel::default();
    let stopped = cancel.clone();
    let worker = thread::spawn(move || code(plan.bearer(None, &stopped)));
    gate.reached(1);
    cancel.trip();
    assert_eq!(worker.join().unwrap(), "stopped");
    assert!(!lemma.settle(Duration::from_millis(20)), "the renewal is still under way");
    gate.open();
    assert!(lemma.settle(PATIENCE));
    // The old token is used up. Without the new one the account would be lost.
    let session = world.record(&account)["standing"]["signed_in"]["refresh"].as_str().unwrap().to_owned();
    assert_eq!(world.issuer.sessions(), [session]);
    assert_eq!(code(bearer(&mut Plan::open(&lemma, &account.id).unwrap())), "ok");
    assert_eq!(world.renewals(), 1);
}

#[test]
fn signing_out_ends_the_newest_session() {
    let world = World::new();
    let (lemma, other) = (world.lemma(), world.lemma());
    let (account, mut plan) = world.plan(&lemma, 290);
    let gate = world.hold(TOKEN, "grant_type=refresh_token");
    let renewal = thread::spawn(move || (code(bearer(&mut plan)), plan));
    gate.reached(1);
    let (send, done) = std::sync::mpsc::channel();
    let id = account.id.clone();
    world.waits_for_lock(|| drop(thread::spawn(move || send.send(other.sign_out(&id, &Cancel::default())))));
    assert!(done.try_recv().is_err(), "it did not wait for the renewal");
    gate.open();
    assert_eq!(done.recv_timeout(PATIENCE).unwrap(), Ok(true));
    let (renewed, mut plan) = renewal.join().unwrap();
    assert_eq!(renewed, "ok");

    let [form] = &world.issuer.forms(REVOKE)[..] else { panic!("one revocation") };
    assert_eq!(names(form), ["client_id", "token", "token_type_hint"]);
    assert_eq!(form["client_id"], "oaiapp_ada");
    assert_ne!(form["token"], world.forms("refresh_token")[0]["refresh_token"], "revoked the old session");
    assert_eq!(world.issuer.sessions(), Vec::<String>::new());
    assert_eq!(code(bearer(&mut plan)), "signed_out");
    assert_eq!(world.renewals(), 1);
    // The registration stays for the next time.
    assert_eq!(lemma.accounts().unwrap(), [Account { state: State::SignedOut, ..account.clone() }]);
    assert!(!world.record(&account).to_string().contains("refresh-"));
    world.issuer.stop_intercepting();
    assert_eq!(world.sign_in(&lemma, Some(&account.id)).unwrap(), account);
    assert_eq!(world.asked().last().unwrap()["client_id"], "oaiapp_ada");
}

#[test]
fn an_interrupted_sign_out_stays_one() {
    let world = World::new();
    let (lemma, other) = (world.lemma(), world.lemma());
    let (account, mut plan) = world.plan(&lemma, 3600);
    let gate = world.hold(REVOKE, "token");
    let id = account.id.clone();
    let out = thread::spawn(move || other.sign_out(&id, &Cancel::default()));
    gate.reached(1);
    // Whatever becomes of that process now, nobody can use the session any more, and nobody has to wait to learn that.
    assert_eq!(code(bearer(&mut plan)), "signed_out");
    assert_eq!(code(Plan::open(&lemma, &account.id)), "signed_out");
    assert_eq!(lemma.accounts().unwrap()[0].state, State::Leaving);
    let left_behind = fs::read(world.path(&account)).unwrap();
    gate.open();
    assert_eq!(out.join().unwrap(), Ok(true));
    assert_eq!(lemma.accounts().unwrap()[0].state, State::SignedOut);
    assert!(!has_tokens(&world.record(&account)));

    // Somebody else can finish it. So does signing in again, before there is anything new to end by mistake.
    world.issuer.stop_intercepting();
    let revocations = || world.issuer.forms(REVOKE).len();
    fs::write(world.path(&account), &left_behind).unwrap();
    assert_eq!(world.lemma().sign_out(&account.id, &Cancel::default()), Ok(true));
    assert_eq!((revocations(), has_tokens(&world.record(&account))), (2, false));
    fs::write(world.path(&account), &left_behind).unwrap();
    let issuer = world.issuer.clone();
    world.browser(move |_, url| {
        assert_eq!(issuer.forms(REVOKE).len(), 3);
        visit(&issuer.authorize(url, &Person::new("ada")));
    });
    assert_eq!(world.sign_in(&lemma, Some(&account.id)).unwrap().state, State::Ready);
    assert_eq!((revocations(), world.renewals(), world.issuer.sessions().len()), (3, 0, 1));
}

#[test]
fn an_unconfirmed_sign_out_is_reported() {
    let world = World::new();
    let lemma = world.lemma();
    for (path, status, body, revocations) in [
        // Waiting for one session is enough. The other would fare the same.
        (REVOKE, 503, "", 3),
        (DISCOVERY, 500, "", 0),
        (REVOKE, 400, r#"{"error":"invalid_client"}"#, 2),
        // An address for somebody else's sessions.
        (DISCOVERY, 200, r#"{"issuer":"https://issuer.test","revocation_endpoint":"http://HOST/elsewhere"}"#, 0),
    ] {
        world.issuer.stop_intercepting();
        let (account, _) = world.plan(&lemma, 3600);
        let mut plan = world.returning(&lemma, &account, 3600);
        let before = world.issuer.forms(REVOKE).len();
        world.issuer.intercept(move |request, reply| {
            let here = request.path == path;
            if here {
                reply.full(status, &[], &body.replace("HOST", request.header("host")));
            }
            here
        });
        assert_eq!(lemma.sign_out(&account.id, &Cancel::default()), Ok(false), "{path} {status}");
        assert_eq!(world.issuer.forms(REVOKE).len() - before, revocations);
        assert_eq!(world.issuer.server.requests("/elsewhere").len(), 0);
        assert_eq!(code(bearer(&mut plan)), "signed_out");
        assert!(!world.record(&account).to_string().contains("refresh-"));
    }
    // One failure is not the end of it, and Stop skips the rest.
    for (failures, stop, expected) in [(2, false, true), (9, true, false)] {
        world.issuer.stop_intercepting();
        let (account, _) = world.plan(&lemma, 3600);
        let (count, cancel) = (AtomicU32::new(0), Cancel::default());
        let stopping = cancel.clone();
        world.issuer.intercept(move |request, reply| {
            let fails = request.path == REVOKE && count.fetch_add(1, Ordering::SeqCst) < failures;
            if fails {
                if stop {
                    stopping.trip();
                }
                reply.full(503, &[], "");
            }
            fails
        });
        let (before, start) = (world.issuer.forms(REVOKE).len(), Instant::now());
        assert_eq!(lemma.sign_out(&account.id, &cancel), Ok(expected));
        assert!(!stop || start.elapsed() < Duration::from_millis(1900), "waited for nothing");
        assert_eq!(world.issuer.forms(REVOKE).len() - before, if stop { 1 } else { 3 });
        assert_eq!(lemma.accounts().unwrap()[0].state, State::SignedOut);
        // There is nothing left to sign out of.
        assert_eq!(lemma.sign_out(&account.id, &Cancel::default()), Ok(true));
    }
}

#[test]
fn a_rejected_token_is_looked_into_once() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 3600);
    let rejection =
        || Failure { detail: Some("HTTP 401, request req_1".into()), ..Failure::new(Reason::Paused, "http_401") };
    let first = bearer(&mut plan).unwrap();
    // The second time somebody has renewed the session already.
    for _ in 0..2 {
        let failure = rejected(&mut plan, &first, rejection());
        assert_eq!(failure, Failure { code: "sign_in_renewed".into(), ..rejection() });
        assert_eq!(world.renewals(), 1);
    }
    // If the new one is rejected too, the session is not the reason. This holds for every process.
    let second = bearer(&mut plan).unwrap();
    assert_ne!(first, second);
    for (plan, renewals) in [(&mut plan, 2), (&mut Plan::open(&world.lemma(), &account.id).unwrap(), 3)] {
        let bearer = bearer(plan).unwrap();
        let failure = rejected(plan, &bearer, rejection());
        assert_eq!(failure, Failure { code: "account_rejected".into(), ..rejection() });
        assert_eq!(world.renewals(), renewals);
    }

    // What the server has said is not lost.
    let named = Failure { code: "subscription_sharing_invalid_user".into(), ..rejection() };
    let next = bearer(&mut plan).unwrap();
    let detail = Some("HTTP 401, request req_1, subscription_sharing_invalid_user".to_owned());
    assert_eq!(rejected(&mut plan, &next, named).detail, detail);

    // After an ordinary renewal it could be the reason again.
    let mut record = world.record(&account);
    *record.pointer_mut("/standing/signed_in/expires_at").unwrap() = 0.into();
    fs::write(world.path(&account), record.to_string()).unwrap();
    let next = bearer(&mut plan).unwrap();
    assert_eq!(rejected(&mut plan, &next, rejection()).code, "sign_in_renewed");
    let last = bearer(&mut plan).unwrap();
    world.renew_with(|_, reply| reply.full(503, &[], ""));
    let failure = rejected(&mut plan, &last, rejection());
    assert_eq!(failure, Failure { code: "renewal_failed".into(), ..rejection() });
    // However often it was renewed, a session can end.
    world.renew_with(|_, reply| reply.json(400, &json!({"error": "invalid_grant"})));
    let failure = rejected(&mut plan, &last, rejection());
    assert_eq!(failure, Failure { code: "signed_out".into(), ..rejection() });
    assert_eq!(code(bearer(&mut plan)), "signed_out");
}

#[test]
fn a_session_never_passes_to_somebody_else() {
    let world = World::new();
    let lemma = world.lemma();
    for change in [
        (|person| person.subject = "user-eve".into()) as fn(&mut Person),
        |person| person.client_id = "oaiapp_eve".into(),
        |person| person.claims = |claims| claims["iss"] = "https://issuer.test".into(),
    ] {
        world.issuer.stop_intercepting();
        let (account, mut plan) = world.plan(&lemma, 290);
        let mut other = Person::new("ada");
        change(&mut other);
        world.renew_with(move |request, reply| {
            let id_token = id_token(&format!("http://{}", request.header("host")), &other, None);
            reply.json(
                200,
                &json!({"access_token": "access-x", "refresh_token": "refresh-x", "token_type": "Bearer",
                "expires_in": 3600, "scope": SCOPES, "id_token": id_token}),
            );
        });
        assert_eq!(code(bearer(&mut plan)), "signed_out");
        assert!(!world.record(&account).to_string().contains("access-"));
    }
    // The same person's token is no obstacle.
    world.issuer.stop_intercepting();
    let (account, mut plan) = world.plan(&lemma, 290);
    world.renew_with(|request, reply| {
        let id_token = id_token(&format!("http://{}", request.header("host")), &Person::new("ada"), None);
        reply.json(
            200,
            &json!({"access_token": "access-y", "refresh_token": "refresh-y", "token_type": "Bearer",
            "expires_in": 3600, "scope": SCOPES, "id_token": id_token}),
        );
    });
    assert_eq!(bearer(&mut plan).unwrap(), "access-y");
    // And a record that changes under an open conversation ends it.
    let mut record = world.record(&account);
    record["subject"] = "user-eve".into();
    fs::write(world.path(&account), record.to_string()).unwrap();
    assert_eq!(code(bearer(&mut plan)), "connection_changed");
}

/// Renews a session with this ID token, and returns the account and what the conversation gets.
fn renewed_with(
    world: &World,
    lemma: &Arc<ChatGpt>,
    token: impl Fn(&str) -> Value + Send + Sync + 'static,
) -> (Account, String) {
    let (account, mut plan) = world.plan(lemma, 290);
    let documents = world.issuer.server.requests(KEYS).len();
    world.renew_with(move |request, reply| {
        let mut tokens = json!({"access_token": "access-new", "refresh_token": "refresh-new", "token_type": "Bearer",
            "expires_in": 3600});
        tokens["id_token"] = token(&format!("http://{}", request.header("host")));
        reply.json(200, &tokens);
    });
    let result = code(bearer(&mut plan));
    // The connection vouches for the token, so a renewal takes one request and not two.
    assert_eq!(world.issuer.server.requests(KEYS).len(), documents);
    world.issuer.stop_intercepting();
    (account, result)
}

/// Whatever was refused is never used, and the next sign-in returns to the same registration.
fn is_refused(world: &World, lemma: &Arc<ChatGpt>, account: &Account, case: &str) {
    let (record, renewals) = (world.record(account), world.renewals());
    assert!(!record.to_string().contains("access-"), "{case}: a token was kept");
    assert_eq!(code(Plan::open(lemma, &account.id)), "signed_out", "{case}");
    assert_eq!(world.sign_in(lemma, Some(&account.id)).unwrap().state, State::Ready, "{case}");
    assert_eq!(world.asked().last().unwrap()["client_id"], "oaiapp_ada", "{case}");
    // Nobody uses the session that came with it, so the service hears about its end.
    assert_eq!(world.issuer.forms(REVOKE).last().unwrap()["token"], "refresh-new", "{case}");
    assert_eq!(world.renewals(), renewals, "{case}: asked again");
}

#[test]
fn a_renewed_identity_has_to_be_the_first_one() {
    #[derive(Clone, Copy)]
    enum Nonce {
        Absent,
        Same,
        Is(&'static str),
    }
    use Nonce::{Absent, Is, Same};
    let world = World::new();
    let lemma = world.lemma();
    for (case, nonce, change, expected) in [
        ("no nonce", Absent, (|_| {}) as fn(&mut Value), "ok"),
        ("the same nonce", Same, |_| {}, "ok"),
        ("one audience by itself", Absent, |claims| claims["aud"] = "oaiapp_ada".into(), "ok"),
        ("the same audience twice", Absent, |claims| claims["aud"] = json!(["oaiapp_ada", "oaiapp_ada"]), "signed_out"),
        ("an authorized party", Absent, |claims| claims["azp"] = "oaiapp_ada".into(), "ok"),
        ("news", Absent, |claims| claims["new"] = json!({"a": [1]}), "ok"),
        ("a slow clock", Absent, |claims| claims["iat"] = (claims["iat"].as_u64().unwrap() + 40).into(), "ok"),
        ("a fast clock", Absent, |claims| claims["exp"] = (claims["iat"].as_u64().unwrap() - 20).into(), "ok"),
        ("another nonce", Is("another"), |_| {}, "signed_out"),
        ("an empty nonce", Is(""), |_| {}, "signed_out"),
        ("nothing as a nonce", Absent, |claims| claims["nonce"] = Value::Null, "signed_out"),
        ("a number as a nonce", Absent, |claims| claims["nonce"] = 7.into(), "signed_out"),
        ("another person", Absent, |claims| claims["sub"] = "user-eve".into(), "signed_out"),
        ("nobody", Absent, |claims| claims["sub"] = "".into(), "signed_out"),
        ("another issuer", Absent, |claims| claims["iss"] = "https://issuer.test".into(), "signed_out"),
        ("another audience", Absent, |claims| claims["aud"] = "oaiapp_eve".into(), "signed_out"),
        ("no audience", Absent, |claims| claims["aud"] = json!([]), "signed_out"),
        (
            "one audience more",
            Absent,
            |claims| {
                claims["aud"] = json!(["oaiapp_ada", "oaiapp_eve"]);
                claims["azp"] = "oaiapp_ada".into();
            },
            "signed_out",
        ),
        ("another party", Absent, |claims| claims["azp"] = "oaiapp_eve".into(), "signed_out"),
        ("an empty session", Absent, |claims| claims["sid"] = "".into(), "signed_out"),
        ("no end", Absent, |claims| drop(claims.as_object_mut().unwrap().remove("exp")), "signed_out"),
        ("no beginning", Absent, |claims| drop(claims.as_object_mut().unwrap().remove("iat")), "signed_out"),
        ("a word as the end", Absent, |claims| claims["exp"] = "never".into(), "signed_out"),
        ("the past", Absent, |claims| claims["exp"] = (claims["iat"].as_u64().unwrap() - 600).into(), "clock_wrong"),
        ("the future", Absent, |claims| claims["iat"] = (claims["iat"].as_u64().unwrap() + 600).into(), "clock_wrong"),
    ] {
        let opened = world.opened.clone();
        let first = move || fields(opened.lock().unwrap().last().unwrap().split_once('?').unwrap().1)["nonce"].clone();
        let (account, result) = renewed_with(&world, &lemma, move |issuer| {
            let person = Person { claims: change, ..Person::new("ada") };
            let nonce = match nonce {
                Absent => None,
                Same => Some(first()),
                Is(nonce) => Some(nonce.to_owned()),
            };
            id_token(issuer, &person, nonce.as_deref()).into()
        });
        assert_eq!(result, expected, "{case}");
        if expected == "ok" {
            assert_eq!(world.record(&account)["standing"]["signed_in"]["access"], "access-new", "{case}");
        } else {
            is_refused(&world, &lemma, &account, case);
        }
    }
}

#[test]
fn a_renewed_identity_has_to_be_complete() {
    let world = World::new();
    let lemma = world.lemma();
    for (case, change) in [
        ("nothing", (|_| "".into()) as fn(&str) -> Value),
        ("a number", |_| 7.into()),
        ("an object", |token| json!({ "token": token })),
        ("two parts", |token| token.rsplit_once('.').unwrap().0.into()),
        ("four parts", |token| format!("{token}.x").into()),
        ("no signature", |token| format!("{}.", token.rsplit_once('.').unwrap().0).into()),
        ("half a signature", |token| format!("{}.!", token.rsplit_once('.').unwrap().0).into()),
        ("no header", |token| format!("e30.{}", token.split_once('.').unwrap().1).into()),
        // The header says {"alg":"none","kid":"k1"}.
        ("no algorithm", |token| {
            format!("eyJhbGciOiJub25lIiwia2lkIjoiazEifQ.{}", token.split_once('.').unwrap().1).into()
        }),
    ] {
        let (account, result) =
            renewed_with(&world, &lemma, move |issuer| change(&id_token(issuer, &Person::new("ada"), None)));
        assert_eq!(result, "signed_out", "{case}");
        is_refused(&world, &lemma, &account, case);
    }
}

#[test]
fn a_renewed_identity_names_everybody_the_first_one_did() {
    let world = World::new();
    let lemma = world.lemma();
    let several: fn(&mut Value) = |claims| {
        claims["aud"] = json!(["oaiapp_ada", "https://api.openai.com/v1"]);
        claims["azp"] = "oaiapp_ada".into();
    };
    let turned: fn(&mut Value) = |claims| {
        claims["aud"] = json!(["https://api.openai.com/v1", "oaiapp_ada"]);
        claims["azp"] = "oaiapp_ada".into();
    };
    let fewer: fn(&mut Value) = |_| {};
    let nameless: fn(&mut Value) = |claims| claims["aud"] = json!(["oaiapp_ada", "https://api.openai.com/v1"]);
    for (case, change, expected) in
        [("turned", turned, "ok"), ("fewer", fewer, "signed_out"), ("nameless", nameless, "signed_out")]
    {
        world.person(Person { claims: several, expires_in: 290, ..Person::new("ada") });
        let known = lemma.accounts().unwrap().first().map(|account| account.id.clone());
        let account = world.sign_in(&lemma, known.as_deref()).unwrap();
        world.renew_with(move |request, reply| {
            let person = Person { claims: change, ..Person::new("ada") };
            let token = id_token(&format!("http://{}", request.header("host")), &person, None);
            reply.json(200, &json!({"access_token": "access-new", "refresh_token": "refresh-new", "id_token": token}));
        });
        assert_eq!(code(bearer(&mut Plan::open(&lemma, &account.id).unwrap())), expected, "{case}");
        world.issuer.stop_intercepting();
    }
}

/// Earlier versions did not write down what a renewal has to be compared with.
#[test]
fn an_older_record_works_until_there_is_something_to_compare() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, _) = world.plan(&lemma, 290);
    let mut record = world.record(&account);
    record.as_object_mut().unwrap().remove("original");
    fs::write(world.path(&account), record.to_string()).unwrap();
    let mut plan = Plan::open(&lemma, &account.id).unwrap();
    // The service of these tests leaves the ID token out of a renewal.
    assert_eq!(code(bearer(&mut plan)), "ok");
    assert_eq!(world.renewals(), 1);
    assert!(world.record(&account).get("original").is_none_or(Value::is_null), "it was made up");

    let mut record = world.record(&account);
    *record.pointer_mut("/standing/signed_in/expires_at").unwrap() = 0.into();
    fs::write(world.path(&account), record.to_string()).unwrap();
    world.renew_with(|request, reply| {
        let token = id_token(&format!("http://{}", request.header("host")), &Person::new("ada"), None);
        reply.json(200, &json!({"access_token": "access-new", "refresh_token": "refresh-new", "id_token": token}));
    });
    assert_eq!(code(bearer(&mut plan)), "signed_out");
    world.issuer.stop_intercepting();
    is_refused(&world, &lemma, &account, "an older record");
    assert!(world.record(&account)["original"].is_object(), "the next sign-in completes the record");
}

#[test]
fn accounts_have_lasting_distinct_names() {
    let world = World::new();
    let lemma = world.lemma();
    let work = Person { client_id: "oaiapp_work".into(), ..Person::new("ada") };
    let nameless = Person { email: None, ..Person::new("bob") };
    let mut accounts = Vec::new();
    for person in [Person::new("ada"), work.clone(), nameless] {
        world.person(person);
        accounts.push(world.sign_in(&lemma, None).unwrap());
    }
    let labels: Vec<_> = accounts.iter().map(|account| account.label.as_str()).collect();
    assert_eq!(labels, ["ada@example.com", "ada@example.com (2)", "ChatGPT account"]);
    world.person(work);
    assert_eq!(world.sign_in(&lemma, Some(&accounts[1].id)).unwrap(), accounts[1]);
    accounts.sort_by(|a, b| a.label.cmp(&b.label));
    assert_eq!(world.lemma().accounts().unwrap(), accounts);
    // Signing out of one leaves the others alone.
    assert_eq!(lemma.sign_out(&accounts[1].id, &Cancel::default()), Ok(true));
    let states: Vec<_> = lemma.accounts().unwrap().iter().map(|account| account.state).collect();
    assert_eq!(states, [State::Ready, State::SignedOut, State::Ready]);
}

#[test]
fn without_protected_storage_nobody_signs_in() {
    let world = World::new();
    let lemma = world.lemma();
    world.vault.unprotected.store(true, Ordering::SeqCst);
    assert_eq!(code(world.sign_in(&lemma, None)), "storage_unavailable");
    assert_eq!((world.asked().len(), world.issuer.server.connections()), (0, 0));
    // It can also fail once the browser is open.
    world.vault.unprotected.store(false, Ordering::SeqCst);
    let vault = world.vault.clone();
    world.browser(move |issuer, url| {
        vault.unprotected.store(true, Ordering::SeqCst);
        visit(&issuer.authorize(url, &Person::new("ada")));
    });
    assert_eq!(code(world.sign_in(&lemma, None)), "storage_unavailable");
    world.vault.unprotected.store(false, Ordering::SeqCst);
    assert_eq!(lemma.accounts().unwrap(), []);
}

#[test]
fn a_record_that_nobody_can_read_locks_nobody_out() {
    let world = World::new();
    let lemma = world.lemma();
    let account = world.sign_in(&lemma, None).unwrap();
    fs::write(world.path(&account), "not a record").unwrap();
    assert_eq!(lemma.accounts().unwrap(), []);
    assert_eq!(world.sign_in(&lemma, None).unwrap(), account);
    assert_eq!(code(bearer(&mut Plan::open(&lemma, &account.id).unwrap())), "ok");
}

#[test]
fn stop_ends_a_sign_in_that_waits_for_somebody_else() {
    let world = World::new();
    let lemma = world.lemma();
    let account = world.sign_in(&lemma, None).unwrap();
    let _held = world.vault.lock(&format!("cli/{}", account.id), Duration::ZERO).unwrap();
    thread::scope(|scope| {
        let mut signing_in = None;
        world.waits_for_lock(|| signing_in = Some(scope.spawn(|| world.sign_in(&lemma, Some(&account.id)))));
        let start = Instant::now();
        world.cancel.trip();
        assert_eq!(code(signing_in.unwrap().join().unwrap()), "stopped");
        assert!(start.elapsed() < Duration::from_secs(5), "it went on waiting");
    });
}

#[test]
fn a_refused_code_gets_one_new_attempt() {
    for (refusals, expected) in [(1, "ok"), (2, "invalid_grant")] {
        let world = World::new();
        let lemma = world.lemma();
        let count = AtomicU32::new(0);
        world.issuer.intercept(move |request, reply| {
            let refuse = request.path == TOKEN && count.fetch_add(1, Ordering::SeqCst) < refusals;
            if refuse {
                reply.json(400, &json!({"error": "invalid_grant"}));
            }
            refuse
        });
        assert_eq!(code(world.sign_in(&lemma, None)), expected);
        // The registration exists by now, so the second attempt returns to it.
        let clients: Vec<_> = world.asked().iter().map(|asked| asked["client_id"].clone()).collect();
        assert_eq!(clients, ["dynamic_agent_client", "oaiapp_ada"]);
        assert_eq!(lemma.accounts().unwrap().len(), if expected == "ok" { 1 } else { 0 });
    }
}

#[test]
fn without_a_browser_the_address_is_shown() {
    let world = World::new();
    let issuer = world.issuer.clone();
    let lemma = Arc::new(ChatGpt::new(
        world.scratch.path().join("home"),
        world.vault.clone(),
        Client::new(false),
        issuer.url(),
        Box::new(|_| Err(std::io::ErrorKind::NotFound.into())),
    ));
    let mut known = None;
    for _ in 0..2 {
        let account = lemma
            .sign_in(known.as_deref(), &world.cancel, &mut |address| {
                assert!(!address.contains("example.com") && !address.contains("login_hint"), "{address}");
                let (issuer, address) = (issuer.clone(), address.to_owned());
                thread::spawn(move || visit(&issuer.authorize(&address, &Person::new("ada"))));
            })
            .unwrap();
        known = Some(account.id);
    }
}

#[test]
fn processes_agree_on_the_name_of_this_computer() {
    let world = World::new();
    world
        .browser(|issuer, url| drop(visit(&issuer.authorize(url, &Person::new("ada")).replace("code=", "error=x&y="))));
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| assert_eq!(code(world.sign_in(&world.lemma(), None)), "sign_in_failed"));
        }
    });
    let mut hosts: Vec<_> = world.asked().iter().map(|asked| asked["ext_agent_host_id"].clone()).collect();
    assert_eq!(hosts.len(), 4);
    hosts.dedup();
    let [host] = &hosts[..] else { panic!("{hosts:?}") };
    let parts: Vec<_> = host.strip_prefix("urn:uuid:").unwrap().split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12]);
}

#[test]
fn an_identity_belongs_to_one_person_with_one_registration() {
    let world = World::new();
    let lemma = world.lemma();
    let (account, mut plan) = world.plan(&lemma, 290);
    let first = plan.identify().unwrap();
    assert_eq!(first.len(), 32);
    // A renewal brings other tokens for the same person.
    bearer(&mut plan).unwrap();
    assert_eq!(world.renewals(), 1);
    let identity = |id: &str| Plan::open(&world.lemma(), id).unwrap().identify().unwrap();
    assert_eq!(identity(&account.id), first);

    // Without a session nobody gets to use it, and the same person gets it back.
    assert_eq!(lemma.sign_out(&account.id, &Cancel::default()), Ok(true));
    assert_eq!(code(plan.check()), "signed_out");
    assert_eq!(code(Plan::open(&lemma, &account.id)), "signed_out");
    let mut plan = world.returning(&lemma, &account, 3600);
    assert_eq!(plan.identify().unwrap(), first);

    // Another registration is somebody else, even with the same address.
    world.person(Person { client_id: "oaiapp_other".into(), ..Person::new("ada") });
    let other = world.sign_in(&lemma, None).unwrap();
    assert_ne!(other.id, account.id);
    assert_ne!(identity(&other.id), first);
}

#[test]
fn a_record_from_before_gets_one_identity_and_keeps_its_session() {
    let world = World::new();
    let (account, _) = world.plan(&world.lemma(), 3600);
    let mut record = world.record(&account);
    record.as_object_mut().unwrap().remove("identity");
    fs::write(world.path(&account), record.to_string()).unwrap();
    let mut early = Plan::open(&world.lemma(), &account.id).unwrap();
    let found: Vec<_> = thread::scope(|scope| {
        let open = || Plan::open(&world.lemma(), &account.id).unwrap().identify().unwrap();
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(open)).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert!(found.iter().all(|id| *id == found[0]), "{found:?}");
    assert_eq!((early.identify().unwrap(), code(bearer(&mut early))), (found[0].clone(), "ok".into()));
    // The rest of the record is as it was.
    let mut after = world.record(&account);
    assert_eq!(after.as_object_mut().unwrap().remove("identity").unwrap(), found[0]);
    assert_eq!(after, record);

    // Somebody who takes the record's place is not the person this began with.
    after["identity"] = "0123456789abcdef0123456789abcdef".into();
    fs::write(world.path(&account), after.to_string()).unwrap();
    assert_eq!(
        (code(early.check()), code(bearer(&mut early))),
        ("connection_changed".into(), "connection_changed".into())
    );
}
