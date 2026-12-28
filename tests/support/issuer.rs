//! A sign-in service on this computer, together with the people who use it and their browser. It is as strict as a real
//! one: a code works once and only for the attempt it was issued to, and a refresh token works once.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};

use super::server::{Received, Reply, Server};

pub const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
pub const RESOURCE: &str = "https://api.openai.com/v1";
pub const AUTHORIZE: &str = "/api/accounts/authorize";
pub const TOKEN: &str = "/api/accounts/oauth/token";
pub const REVOKE: &str = "/api/accounts/oauth/revoke";
pub const DISCOVERY: &str = "/.well-known/openid-configuration";
pub const KEYS: &str = "/.well-known/jwks.json";

static KEY: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate(KeySize::Rsa2048).unwrap());
static FORGER: LazyLock<KeyPair> = LazyLock::new(|| KeyPair::generate(KeySize::Rsa2048).unwrap());

/// Who sits in front of the browser, and what the service knows and says about them.
#[derive(Clone)]
pub struct Person {
    pub subject: String,
    pub email: Option<String>,
    /// The registration they create or return to.
    pub client_id: String,
    pub scope: String,
    pub expires_in: u64,
    /// Changes what the ID token says before it is signed.
    pub claims: fn(&mut Value),
    /// Whether somebody else signs the ID token.
    pub forged: bool,
}

impl Person {
    pub fn new(name: &str) -> Self {
        Self {
            subject: format!("user-{name}"),
            email: Some(format!("{name}@example.com")),
            client_id: format!("oaiapp_{name}"),
            scope: SCOPES.into(),
            expires_in: 3600,
            claims: |_| {},
            forged: false,
        }
    }
}

struct Attempt {
    asked: HashMap<String, String>,
    person: Person,
}

type Intercept = Arc<dyn Fn(&Received, &mut Reply) -> bool + Send + Sync>;

#[derive(Default)]
struct State {
    codes: HashMap<String, Attempt>,
    /// The sessions that can still be renewed, by refresh token.
    sessions: HashMap<String, Person>,
    used: Vec<String>,
}

pub struct Issuer {
    pub server: Server,
    state: Arc<Mutex<State>>,
    intercept: Arc<Mutex<Option<Intercept>>>,
}

impl Issuer {
    /// `other` answers everything that is not about signing in.
    pub fn start(other: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) -> Self {
        let (state, intercept) = (Arc::new(Mutex::new(State::default())), Arc::new(Mutex::new(None::<Intercept>)));
        let (known, first) = (state.clone(), intercept.clone());
        let server = Server::start(move |request, reply| {
            let first = first.lock().unwrap().clone();
            if first.is_some_and(|first| first(request, reply)) {
                return;
            }
            let issuer = format!("http://{}", request.header("host"));
            match (request.method.as_str(), request.path.as_str()) {
                ("GET", KEYS) => reply.json(200, &json!({"keys": [public_key()]})),
                ("GET", DISCOVERY) => {
                    let revoke = format!("{issuer}{REVOKE}");
                    reply.json(200, &json!({"issuer": issuer, "revocation_endpoint": revoke}));
                }
                ("POST", TOKEN) => {
                    let answer = token(&mut known.lock().unwrap(), &issuer, request);
                    match answer {
                        Ok(tokens) => reply.json(200, &tokens),
                        Err(code) => reply.json(400, &json!({"error": code, "error_description": "SECRET"})),
                    }
                }
                ("POST", REVOKE) => {
                    let form = form(request);
                    assert_eq!(form["token_type_hint"], "refresh_token");
                    let mut known = known.lock().unwrap();
                    if known.sessions.get(&form["token"]).is_some_and(|person| person.client_id == form["client_id"]) {
                        known.sessions.remove(&form["token"]);
                    }
                    reply.full(200, &[], "");
                }
                _ => other(request, reply),
            }
        });
        Self { server, state, intercept }
    }

    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Answers requests before the service does. Returns whether it did.
    pub fn intercept(&self, intercept: impl Fn(&Received, &mut Reply) -> bool + Send + Sync + 'static) {
        *self.intercept.lock().unwrap() = Some(Arc::new(intercept));
    }

    pub fn stop_intercepting(&self) {
        *self.intercept.lock().unwrap() = None;
    }

    /// The refresh tokens that still work.
    pub fn sessions(&self) -> Vec<String> {
        self.state.lock().unwrap().sessions.keys().cloned().collect()
    }

    /// The forms that were sent to one address.
    pub fn forms(&self, path: &str) -> Vec<HashMap<String, String>> {
        self.server.requests(path).iter().map(form).collect()
    }

    /// Signs a person in and returns where the browser goes next.
    pub fn authorize(&self, url: &str, person: &Person) -> String {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let (address, query) = url.split_once('?').unwrap();
        assert_eq!(address, self.url() + AUTHORIZE);
        let asked = fields(query);
        for (name, value) in [("response_type", "code"), ("code_challenge_method", "S256"), ("resource", RESOURCE)] {
            assert_eq!(asked[name], value);
        }
        assert_eq!(asked["scope"], SCOPES);
        for name in ["state", "nonce", "code_challenge"] {
            assert_eq!(asked[name].len(), 43, "{name}");
        }
        let code = format!("code+{}", NEXT.fetch_add(1, Ordering::SeqCst));
        let mut back = format!(
            "{}?code={}&scope={}&state={}",
            asked["redirect_uri"],
            code.replace('+', "%2B"),
            person.scope.replace(' ', "+"),
            asked["state"]
        );
        // Only a new registration learns its name this way.
        if asked["client_id"] == "dynamic_agent_client" {
            back += &format!("&client_id={}", person.client_id);
        } else {
            assert_eq!(asked["client_id"], person.client_id, "a client stays with its person and workspace");
        }
        self.state.lock().unwrap().codes.insert(code, Attempt { asked, person: person.clone() });
        back
    }
}

fn token(known: &mut State, issuer: &str, request: &Received) -> Result<Value, &'static str> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    assert_eq!(request.header("content-type"), "application/x-www-form-urlencoded");
    let form = form(request);
    assert_eq!(form["resource"], RESOURCE);
    let (person, nonce) = match form["grant_type"].as_str() {
        "authorization_code" => {
            let attempt = known.codes.remove(&form["code"]).ok_or("invalid_grant")?;
            let challenge = URL_SAFE_NO_PAD.encode(digest(&SHA256, form["code_verifier"].as_bytes()));
            let same = form["client_id"] == attempt.person.client_id
                && form["redirect_uri"] == attempt.asked["redirect_uri"]
                && challenge == attempt.asked["code_challenge"];
            (same.then_some(attempt.person).ok_or("invalid_grant")?, Some(attempt.asked["nonce"].clone()))
        }
        "refresh_token" => {
            let old = &form["refresh_token"];
            if known.used.contains(old) {
                return Err("refresh_token_reused");
            }
            let person = known.sessions.remove(old).ok_or("refresh_token_invalidated")?;
            assert_eq!(person.client_id, form["client_id"]);
            known.used.push(old.clone());
            (Person { expires_in: 3600, ..person }, None)
        }
        other => panic!("{other}"),
    };
    let number = NEXT.fetch_add(1, Ordering::SeqCst);
    let mut tokens = json!({"access_token": format!("access-{number}"), "token_type": "Bearer",
        "expires_in": person.expires_in, "scope": person.scope, "earliest_refresh_at": 0});
    if let Some(nonce) = nonce {
        tokens["id_token"] = id_token(issuer, &person, Some(&nonce)).into();
    }
    if person.scope.contains("offline_access") {
        tokens["refresh_token"] = format!("refresh-{number}").into();
        known.sessions.insert(format!("refresh-{number}"), person);
    }
    Ok(tokens)
}

/// What the service signs to say who somebody is. With a renewal it usually leaves out the nonce.
pub fn id_token(issuer: &str, person: &Person, nonce: Option<&str>) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut claims = json!({"iss": issuer, "sub": person.subject, "aud": [person.client_id],
        "iat": now, "exp": now + 3600});
    if let Some(nonce) = nonce {
        claims["nonce"] = nonce.into();
    }
    if let Some(email) = &person.email {
        claims["email"] = email.as_str().into();
    }
    (person.claims)(&mut claims);
    let header = json!({"alg": "RS256", "kid": "k1", "typ": "JWT"});
    let signed = [header, claims].map(|part| URL_SAFE_NO_PAD.encode(part.to_string())).join(".");
    let key = if person.forged { &FORGER } else { &KEY };
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature).unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
}

fn public_key() -> Value {
    // A 2048-bit key has a fixed layout in DER.
    let modulus = URL_SAFE_NO_PAD.encode(&KEY.public_key().as_ref()[9..265]);
    json!({"kty": "RSA", "kid": "k1", "alg": "RS256", "use": "sig", "e": "AQAB", "n": modulus})
}

fn form(request: &Received) -> HashMap<String, String> {
    fields(&request.body)
}

/// The fields of a query or form. None may occur twice.
pub fn fields(text: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    for pair in text.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or_else(|| panic!("{pair:?} in {text:?}"));
        assert!(!value.contains([' ', '+']), "{pair} is not encoded");
        let value = percent_decode_str(value).decode_utf8().unwrap().into_owned();
        assert_eq!(fields.insert(name.to_owned(), value), None, "{name} twice");
    }
    fields
}

/// Goes to an address as a browser would. Returns the status and the page.
pub fn visit(url: &str) -> (u16, String) {
    let (host, target) = url.strip_prefix("http://").unwrap().split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /{target} HTTP/1.1\r\nHost: {host}\r\nSec-Fetch-Mode: navigate\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    (answer.split(' ').nth(1).unwrap().parse().unwrap(), answer)
}
