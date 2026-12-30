//! Who a saved key belongs to, as far as saved conversations are concerned.

mod support;

use std::fs;
use std::io::ErrorKind;
use std::sync::Arc;
use std::thread;

use lemma::cancel::Cancel;
#[cfg(feature = "chatgpt")]
use lemma::chatgpt::ChatGpt;
use lemma::connect::{Auth, Payer, SavedKey, Services};
use lemma::http::Client;
use lemma::provider::{Credential, Vendor};
use support::Scratch;
use support::vault::{Open, forget, save};

const KEY: &str = "sk-synthetic-first";
const OTHER: &str = "sk-synthetic-second";

fn services(scratch: &Scratch) -> (Services, Arc<Open>) {
    let home = scratch.path().join("home");
    let vault = Arc::new(Open::at(&home, None));
    let services = Services {
        #[cfg(feature = "chatgpt")]
        chatgpt: Arc::new(ChatGpt::new(
            home.clone(),
            vault.clone(),
            Client::new(false),
            "http://127.0.0.1:1".into(),
            Box::new(|_| Err(ErrorKind::Unsupported.into())),
        )),
        home,
        vault: vault.clone(),
        client: Arc::new(Client::new(false)),
        openai: "http://127.0.0.1:1".into(),
        anthropic: "http://127.0.0.1:1".into(),
        native: false,
        executes: false,
        compute: None,
    };
    (services, vault)
}

fn opened(services: &Services) -> Payer {
    Payer::open(services, Auth::ApiKey(Vendor::OpenAi), None).unwrap()
}

fn identity(services: &Services) -> String {
    opened(services).identify().unwrap()
}

fn code(payer: &mut Payer) -> String {
    match payer.bearer(None, &Cancel::default()) {
        Ok(_) => "ok".into(),
        Err(failure) => failure.code.into_owned(),
    }
}

#[test]
fn a_key_keeps_its_identity_until_it_is_replaced_or_deleted() {
    let scratch = Scratch::new();
    let (services, _) = services(&scratch);
    let enter = |key: &str| drop(SavedKey::save(&services, Vendor::OpenAi, key, None).unwrap());
    enter(KEY);
    let first = identity(&services);
    assert_eq!((first.len(), identity(&services)), (32, first.clone()));
    // Entering the same key once more changes nothing about who pays.
    enter(KEY);
    assert_eq!(identity(&services), first);

    let mut before = opened(&services);
    before.identify().unwrap();
    enter(OTHER);
    let second = identity(&services);
    assert_ne!(second, first);
    assert_eq!((code(&mut before).as_str(), before.identify().unwrap()), ("connection_changed", first.clone()));
    // Nobody can tell what has happened in between, so the first key does not get its old place back.
    enter(KEY);
    assert!(![&first, &second].contains(&&identity(&services)));
    assert_eq!(code(&mut before), "connection_changed");
}

#[test]
fn a_deleted_key_comes_back_as_another_payer() {
    let scratch = Scratch::new();
    let (services, _) = services(&scratch);
    let (key, lock) = SavedKey::save(&services, Vendor::OpenAi, KEY, None).unwrap();
    drop(lock);
    let first = identity(&services);
    let mut open = opened(&services);
    assert_eq!(code(&mut open), "ok");
    key.remove().unwrap();
    assert_eq!(code(&mut open), "api_key_required");
    drop(SavedKey::save(&services, Vendor::OpenAi, KEY, None).unwrap());
    assert_ne!(identity(&services), first);
    assert_eq!(code(&mut open), "connection_changed");
}

#[test]
fn a_key_from_before_gets_one_identity_and_goes_on_working() {
    let scratch = Scratch::new();
    let (services, vault) = services(&scratch);
    save(&*vault, "cli/openai", KEY.as_bytes());
    let mut early = opened(&services);
    let found: Vec<String> = thread::scope(|scope| {
        let threads: Vec<_> = (0..8).map(|_| scope.spawn(|| identity(&services))).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert!(found.iter().all(|id| *id == found[0] && id.len() == 32), "{found:?}");
    assert_eq!((code(&mut early).as_str(), early.identify().unwrap()), ("ok", found[0].clone()));
    assert_eq!(early.bearer(None, &Cancel::default()).unwrap().as_str(), KEY);
    // The store keeps both in one record, and the identity says nothing about the key.
    let record = fs::read_to_string(scratch.path().join("home/cli/openai.open")).unwrap();
    assert!(record.contains(KEY) && record.contains(&found[0]));

    forget(&*vault, "cli/openai");
    save(&*vault, "cli/openai", KEY.as_bytes());
    assert_ne!(identity(&services), found[0]);
}

#[test]
fn an_identity_that_cannot_be_saved_is_not_used() {
    let scratch = Scratch::new();
    let (services, vault) = services(&scratch);
    save(&*vault, "cli/openai", KEY.as_bytes());
    *vault.failing.lock().unwrap() = Some(("write", ErrorKind::PermissionDenied));
    let mut payer = opened(&services);
    assert_eq!(payer.identify().unwrap_err().code, "storage_unavailable");
    // Nothing is wrong with the key itself.
    assert_eq!(code(&mut payer), "ok");
    *vault.failing.lock().unwrap() = None;
    assert_eq!(payer.identify().unwrap(), identity(&services));
}
