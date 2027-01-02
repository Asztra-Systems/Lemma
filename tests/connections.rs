//! Every connection from end to end, against servers on this computer. The children run the real entry point. Only
//! the addresses are replaced, and every access to a stored secret is written down.

#[macro_use]
mod support;

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use lemma::cancel::Cancel;
#[cfg(feature = "chatgpt")]
use lemma::chatgpt::ChatGpt;
use lemma::connect::Services;
use lemma::http::{Client, Request};
use lemma::settings::{self, Choice, Settings};
use lemma::vault::Vault;
use serde_json::{Value, json};
use support::dialect::{Dialect, Turn};
use support::fixture::{self, child};
#[cfg(feature = "chatgpt")]
use support::issuer::{Issuer, Person, TOKEN, visit};
use support::server::{Gate, REQUEST_ID, Received, Reply, Server};
use support::tls::Trap;
use support::vault::Open;
use support::{Host, Scratch, finish, text};

#[cfg(windows)]
#[path = "connections/account.rs"]
mod account;
#[cfg(windows)]
#[path = "connections/acquire.rs"]
mod acquire;
#[path = "connections/actions.rs"]
mod actions;
#[cfg(windows)]
#[path = "connections/artifacts.rs"]
mod artifacts;
#[cfg(windows)]
#[path = "connections/claude.rs"]
mod claude;
#[cfg(windows)]
#[path = "connections/compute.rs"]
mod compute;
#[cfg(windows)]
#[path = "connections/cpp.rs"]
mod cpp;
#[cfg(windows)]
#[path = "connections/desktop.rs"]
mod desktop;
#[path = "connections/diagnostics.rs"]
mod diagnostics;
#[cfg(windows)]
#[path = "connections/dialogs.rs"]
mod dialogs;
#[cfg(windows)]
#[path = "connections/evidence.rs"]
mod evidence;
#[cfg(windows)]
#[path = "connections/executable.rs"]
mod executable;
#[path = "connections/experiments.rs"]
mod experiments;
#[path = "connections/failures.rs"]
mod failures;
#[cfg(windows)]
#[path = "connections/folder.rs"]
mod folder;
#[cfg(windows)]
#[path = "connections/helped.rs"]
mod helped;
#[cfg(windows)]
#[path = "connections/helpers.rs"]
mod helpers;
#[path = "connections/hosts.rs"]
mod hosts;
#[cfg(windows)]
#[path = "connections/isolated.rs"]
mod isolated;
#[cfg(windows)]
#[path = "connections/lean.rs"]
mod lean;
#[cfg(windows)]
#[path = "connections/libraries.rs"]
mod libraries;
#[path = "connections/native.rs"]
mod native;
#[cfg(windows)]
#[path = "connections/packages.rs"]
mod packages;
#[cfg(windows)]
#[path = "connections/panels.rs"]
mod panels;
#[path = "connections/papers.rs"]
mod papers;
#[cfg(windows)]
#[path = "connections/payers.rs"]
mod payers;
#[path = "connections/providers.rs"]
mod providers;
#[path = "connections/recovery.rs"]
mod recovery;
#[cfg(feature = "chatgpt")]
#[path = "connections/replay.rs"]
mod replay;
#[path = "connections/research.rs"]
mod research;
#[cfg(windows)]
#[path = "connections/reviews.rs"]
mod reviews;
#[path = "connections/ring.rs"]
mod ring;
#[cfg(feature = "chatgpt")]
#[path = "connections/safeguard.rs"]
mod safeguard;
#[cfg(windows)]
#[path = "connections/sat.rs"]
mod sat;
#[cfg(windows)]
#[path = "connections/saved.rs"]
mod saved;
#[cfg(windows)]
#[path = "connections/seams.rs"]
mod seams;
#[cfg(windows)]
#[path = "connections/second.rs"]
mod second;
#[cfg(windows)]
#[path = "connections/sessions.rs"]
mod sessions;
#[cfg(windows)]
#[path = "connections/sources.rs"]
mod sources;
#[cfg(windows)]
#[path = "connections/statements.rs"]
mod statements;
#[path = "connections/thoughts.rs"]
mod thoughts;
#[cfg(windows)]
#[path = "connections/together.rs"]
mod together;
#[path = "connections/web.rs"]
mod web;
#[path = "connections/workspace.rs"]
mod workspace;

fn main() {
    std::process::exit(match fixture::role().as_deref() {
        Some("lemma") => lemma::cli::run(std::env::args_os().skip(3), services),
        Some("fetch") => fetch(),
        Some("ring") => ring::serve(),
        #[cfg(windows)]
        Some("example") => desktop::example(),
        #[cfg(windows)]
        Some("redirected") => dialogs::redirected(),
        #[cfg(windows)]
        Some("piped") => dialogs::piped(),
        #[cfg(windows)]
        Some("particular") => dialogs::particular(),
        Some(role) => panic!("{role}"),
        None => run_tests(),
    });
}

fn run_tests() -> i32 {
    let mut tests: Vec<(&str, fn())> = Vec::from(tests![
        some_commands_need_nothing_from_outside,
        a_host_without_a_key_is_told_so_and_can_go_on,
        a_host_run_uses_its_own_key_once,
        a_rejected_host_key_has_no_replacement,
        a_host_profile_is_only_a_name,
        a_host_key_that_changes_ends_its_run,
        a_host_can_stop_an_answer_that_is_stuck,
        a_one_shot_pays_with_what_was_chosen,
        a_one_shot_never_sets_anything_up,
        a_choice_that_no_longer_works_is_not_replaced,
        a_dollar_limit_that_nobody_can_keep_to_is_refused_before_anything_is_sent,
        a_key_that_has_run_out_ends_the_run,
        a_proxy_is_used_but_not_trusted,
        #[cfg(feature = "chatgpt")]
        a_plan_and_a_key_get_the_same_request,
        #[cfg(feature = "chatgpt")]
        a_limit_never_changes_who_pays,
    ]);
    tests.extend(diagnostics::TESTS);
    tests.extend(experiments::TESTS);
    tests.extend(failures::TESTS);
    tests.extend(hosts::TESTS);
    tests.extend(workspace::TESTS);
    tests.extend(papers::TESTS);
    tests.extend(web::TESTS);
    tests.extend(native::TESTS);
    tests.extend(providers::TESTS);
    tests.extend(thoughts::TESTS);
    tests.extend(recovery::TESTS);
    tests.extend(ring::TESTS.iter().chain(actions::TESTS).chain(research::TESTS));
    #[cfg(feature = "chatgpt")]
    tests.extend(replay::TESTS);
    #[cfg(feature = "chatgpt")]
    tests.extend(safeguard::TESTS);
    #[cfg(windows)]
    tests.extend(dialogs::TESTS.iter().chain(payers::TESTS).chain(executable::TESTS).chain(saved::TESTS));
    #[cfg(windows)]
    tests.extend(recovery::windows::TESTS.iter().chain(native::windows::TESTS).chain(web::windows::TESTS));
    #[cfg(windows)]
    tests.extend(
        claude::TESTS.iter().chain(panels::TESTS).chain(helpers::TESTS).chain(isolated::TESTS).chain(reviews::TESTS),
    );
    #[cfg(windows)]
    tests.extend(compute::TESTS.iter().chain(folder::TESTS).chain(desktop::TESTS).chain(sessions::TESTS));
    #[cfg(all(windows, feature = "chatgpt"))]
    tests.extend(desktop::PLANS.iter().chain(sessions::PLANS));
    #[cfg(windows)]
    match compute::pack() {
        Some(_) => {
            tests.extend(compute::REAL.iter().chain(packages::REAL).chain(artifacts::REAL).chain(evidence::REAL));
            tests.extend(
                account::REAL
                    .iter()
                    .chain(folder::REAL)
                    .chain(desktop::REAL)
                    .chain(acquire::REAL)
                    .chain(sessions::REAL),
            );
        }
        None => {
            let count = compute::REAL.len() + packages::REAL.len() + artifacts::REAL.len() + evidence::REAL.len();
            let count = count
                + account::REAL.len()
                + folder::REAL.len()
                + desktop::REAL.len()
                + acquire::REAL.len()
                + sessions::REAL.len();
            println!("{count} tests need programs that really run, see compute.rs");
        }
    }
    #[cfg(windows)]
    match compute::pack().filter(|pack| pack.join("sat").exists()) {
        Some(_) => tests.extend(sat::REAL.iter().chain(helped::REAL).chain(desktop::SOLVED)),
        None => println!("{} tests need a package with the solver, see sat.rs", sat::REAL.len() + helped::REAL.len()),
    }
    #[cfg(windows)]
    if packages::real_packages().and(cpp::real_tools()).and(compute::pack()).is_some() {
        tests.extend(folder::WHOLE);
    }
    #[cfg(windows)]
    match packages::real_packages().and(compute::pack()) {
        Some(_) => tests.extend(packages::SCIENCE),
        None => println!("{} tests need the real packages, see packages.rs", packages::SCIENCE.len()),
    }
    #[cfg(windows)]
    match cpp::real_tools().and(compute::pack()) {
        Some(_) => tests.extend(
            cpp::REAL
                .iter()
                .chain(libraries::REAL)
                .chain(sources::REAL)
                .chain(account::COMPILED)
                .chain(folder::COMPILED)
                .chain(desktop::COMPILED),
        ),
        None => println!(
            "{} tests need the C++ compiler, see cpp.rs",
            cpp::REAL.len()
                + libraries::REAL.len()
                + sources::REAL.len()
                + account::COMPILED.len()
                + folder::COMPILED.len()
        ),
    }
    #[cfg(windows)]
    match cpp::real_tools().and(compute::pack()).filter(|pack| pack.join("sat").exists()) {
        Some(_) => tests.extend([together::REAL, seams::REAL, second::REAL].concat()),
        None => {
            let count = together::REAL.len() + seams::REAL.len();
            println!("{count} tests need the solver and the compiler, see together.rs");
        }
    }
    #[cfg(windows)]
    match lean::real_lean().and(compute::pack()) {
        Some(_) => tests.extend(
            lean::REAL
                .iter()
                .chain(statements::REAL)
                .chain(second::LEAN)
                .chain(desktop::PROVED)
                .chain(together::PROVED),
        ),
        None => {
            let count = lean::REAL.len() + statements::REAL.len();
            println!("{count} tests need Lean and files of Mathlib, see lean.rs");
        }
    }
    #[cfg(windows)]
    if compute::pack().is_some() && std::env::var_os("LEMMA_LARGE").is_some() {
        tests.extend(artifacts::LARGE);
        if compute::pack().is_some_and(|pack| pack.join("sat").exists()) {
            tests.extend(sat::LARGE);
        }
        if lean::real_lean().is_some() {
            tests.extend(lean::LARGE.iter().chain(statements::LARGE));
        }
    }
    fixture::run(&tests)
}

/// The world of a child: its parent's servers, and a store in its parent's scratch directory.
fn services() -> io::Result<Services> {
    let home = PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap());
    fs::write(home.join("../services"), "").unwrap();
    let server = std::env::var("API").unwrap();
    let vault = Arc::new(Open::at(&home, Some(home.join("../vault.log"))));
    vault.unprotected.store(std::env::var_os("LOCKED_OUT").is_some(), Ordering::SeqCst);
    Ok(Services {
        #[cfg(windows)]
        compute: compute::installed(&home),
        #[cfg(not(windows))]
        compute: None,
        #[cfg(feature = "chatgpt")]
        chatgpt: Arc::new(ChatGpt::new(
            home.clone(),
            vault.clone(),
            Client::new(false),
            server.clone(),
            // The parent is the person in front of the browser.
            Box::new(|address| match std::env::var_os("NO_BROWSER") {
                Some(_) => Err(io::ErrorKind::Unsupported.into()),
                None => lemma::vault::replace(&browser(), address.as_bytes()),
            }),
        )),
        home,
        vault,
        client: Arc::new(Client::new(false)),
        openai: format!("{server}/v1"),
        anthropic: format!("{server}/v1"),
        native: std::env::var_os("NATIVE").is_some(),
        executes: std::env::var_os("EXECUTES").is_some(),
    })
}

/// Where a child leaves the address that it wants to have opened.
#[cfg(feature = "chatgpt")]
fn browser() -> PathBuf {
    PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap()).join("../browser")
}

const HOST_KEY: &str = "sk-synthetic-host-key";
const OTHER_KEY: &str = "sk-synthetic-key-of-the-cli";
const NEW_KEY: &str = "sk-synthetic-replacement";
/// A home directory, and everything that Lemma can reach from it.
struct World {
    scratch: Scratch,
    /// Connections made while this was set up.
    before: u32,
    #[cfg(feature = "chatgpt")]
    issuer: Issuer,
    #[cfg(not(feature = "chatgpt"))]
    server: Server,
}

impl World {
    fn empty(answer: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) -> Self {
        Self {
            scratch: Scratch::new(),
            before: 0,
            #[cfg(feature = "chatgpt")]
            issuer: Issuer::start(answer),
            #[cfg(not(feature = "chatgpt"))]
            server: Server::start(answer),
        }
    }

    /// What a person has who uses the CLI every day: a saved key, a plan that is signed in, and a choice. The web is off,
    /// because nearly nothing is about that.
    fn new(answer: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) -> Self {
        Self::searching(answer).without_the_web()
    }

    fn without_the_web(self) -> Self {
        settings::update(&self.home(), |settings| settings.web = Some("off".into())).unwrap();
        self
    }

    /// The same for somebody who has never said anything about the web.
    fn searching(answer: impl Fn(&Received, &mut Reply) + Send + Sync + 'static) -> Self {
        let mut world = Self::empty(answer);
        world.save("cli/openai", OTHER_KEY);
        world.choose("api_key", |settings| settings.api_key = Some(choice("gpt-6.2-sol", "GPT-6.2 Sol", "high")));
        #[cfg(feature = "chatgpt")]
        {
            let account = world.sign_in(&Person::new("ada"));
            let plan = Choice { account: Some(account), ..choice("gpt-6.3-astra", "GPT-6.3 Astra", "medium") };
            world.choose("chatgpt", |settings| {
                settings.chatgpt = Some(plan);
                settings.welcomed = true;
            });
        }
        // This build cannot use a plan, but another one may have left something behind.
        #[cfg(not(feature = "chatgpt"))]
        world.save("cli/chatgpt-0123456789abcdef", "access-of-a-full-build");
        world.before = world.server().connections();
        world
    }

    fn connections(&self) -> u32 {
        self.server().connections() - self.before
    }

    fn home(&self) -> PathBuf {
        self.scratch.path().join("home")
    }

    fn vault(&self) -> Open {
        Open::at(&self.home(), None)
    }

    /// Changes a stored secret, like another process.
    fn save(&self, name: &str, secret: &str) {
        support::vault::save(&self.vault(), name, secret.as_bytes());
    }

    /// The key of a record, whatever else is in there.
    #[cfg(windows)]
    fn key(&self, name: &str) -> String {
        let record = self.vault().read(name).unwrap().unwrap();
        let known = serde_json::from_slice::<Value>(&record).ok().map(|record| record["key"].as_str().unwrap().into());
        known.unwrap_or_else(|| String::from_utf8(record.to_vec()).unwrap())
    }

    fn forget(&self, name: &str) {
        support::vault::forget(&self.vault(), name);
    }

    #[cfg(feature = "chatgpt")]
    fn server(&self) -> &Server {
        &self.issuer.server
    }

    #[cfg(not(feature = "chatgpt"))]
    fn server(&self) -> &Server {
        &self.server
    }

    /// Changes the saved choice, and makes this the one that pays.
    fn choose(&self, auth: &str, change: impl FnOnce(&mut Settings)) {
        settings::update(&self.home(), |settings| {
            settings.auth = Some(auth.into());
            change(settings);
        })
        .unwrap();
    }

    /// Signs somebody in without a child. Returns the account.
    #[cfg(feature = "chatgpt")]
    fn sign_in(&self, person: &Person) -> String {
        let (opened, address) = std::sync::mpsc::channel();
        let service = ChatGpt::new(
            self.home(),
            Arc::new(self.vault()),
            Client::new(false),
            self.issuer.url(),
            Box::new(move |url| opened.send(url.to_owned()).map_err(|_| io::ErrorKind::Other.into())),
        );
        std::thread::scope(|scope| {
            scope.spawn(move || visit(&self.issuer.authorize(&address.recv().unwrap(), person)));
            service.sign_in(None, &Cancel::default(), &mut |_| {}).unwrap().id
        })
    }

    fn lemma(&self, arguments: &[&str]) -> Command {
        let mut command = child(&self.scratch, "lemma");
        command.env("API", self.server().url()).args(arguments);
        command
    }

    /// Every access to a stored secret since the last call.
    fn accesses(&self) -> Vec<String> {
        let path = self.scratch.path().join("vault.log");
        let log = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        log.lines().map(str::to_owned).collect()
    }

    /// Whether a child has needed more than its arguments and streams since the last call.
    fn was_needed(&self) -> bool {
        fs::remove_file(self.scratch.path().join("services")).is_ok()
    }

    /// The requests that asked a model for something.
    fn questions(&self) -> Vec<Received> {
        self.server().requests("/v1/responses")
    }
}

fn choice(model: &str, name: &str, effort: &str) -> Choice {
    Choice { account: None, model: model.into(), name: name.into(), effort: Some(effort.into()), traits: None }
}

fn message(text: &str) -> Value {
    json!({"type": "message", "id": "msg_1", "role": "assistant", "phase": "final_answer",
        "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

fn say(reply: &mut Reply, text: &str) {
    reply.stream();
    for piece in text.split_inclusive(' ') {
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": piece}));
    }
    reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": message(text)}));
    reply.event(&json!({"type": "response.completed", "response": {"status": "completed"}}));
    reply.end();
}

fn start(id: &str, auth: Option<&str>) -> String {
    let mut start = json!({"v": 1, "op": "start", "id": id, "prompt": "hello"});
    if let Some(auth) = auth {
        start["auth"] = auth.into();
    }
    start.to_string()
}

fn error(id: &str, code: &str) -> String {
    format!(r#"{{"v":1,"event":"error","id":"{id}","code":"{code}","retryable":false}}"#)
}

const READY: &str = r#"{"v":1,"event":"ready","id":"h1","demo":false,"durable":false,"auth_methods":["api_key"],"capabilities":["start","stop","shutdown","cost_limit"]}"#;

/// Ends the session and returns what it wrote to standard error.
fn shut_down(mut host: Host) -> String {
    host.send(r#"{"v":1,"op":"shutdown","id":"q1"}"#);
    assert_eq!(host.event()["event"], "ack");
    let (status, stderr) = host.end();
    assert_eq!(status.code(), Some(0));
    stderr
}

fn some_commands_need_nothing_from_outside() {
    let world = World::new(|_, reply| say(reply, "No."));
    let mut commands = vec![
        (&["--help"][..], 0),
        (&["run", "--help"], 0),
        (&["--version"], 0),
        (&["--unknown"], 2),
        (&["run", "--max-cost", "much", "hello"], 2),
        (&["serve", "--stdio"], 0),
    ];
    if cfg!(feature = "demo") {
        commands.extend([
            (&["--demo"][..], 0),
            (&["run", "--demo", "--persist", "hello"], 0),
            (&["serve", "--stdio", "--demo"], 0),
        ]);
    }
    for (arguments, code) in commands {
        // A host asks for an answer without having named a key. To everything else this is a prompt or nothing.
        let input = format!("{{\"v\":1,\"op\":\"hello\",\"id\":\"h1\"}}\n{}\n", start("s1", None));
        let done = finish(&mut world.lemma(arguments), input.as_bytes());
        assert_eq!(done.code(), code, "{arguments:?}: {}", done.stderr);
        assert!(!world.was_needed(), "{arguments:?}");
    }
    assert_eq!((world.accesses().len(), world.connections()), (0, 0));
    // This is how it looks when something is needed.
    finish(&mut world.lemma(&["run", "hello"]), b"");
    assert!(world.was_needed());
}

fn a_host_without_a_key_is_told_so_and_can_go_on() {
    let world = World::new(|_, reply| say(reply, "No."));
    for (arguments, reads) in [
        (&["serve", "--stdio"][..], vec![]),
        (&["serve", "--stdio", "--profile", "exposition"][..], vec!["read host-exposition/openai"; 2]),
    ] {
        let mut host = Host::start(&mut world.lemma(arguments));
        // A client cannot talk its way into the CLI's sign-in.
        host.send(r#"{"v":1,"op":"hello","id":"h1","client":"lemma-cli","capabilities":["chatgpt","auth"]}"#);
        assert_eq!(host.line(), READY);
        for auth in ["chatgpt", "ChatGPT", "cli", "", "api_key "] {
            host.send(&start("s2", Some(auth)));
            assert_eq!(host.line(), error("s2", "auth_not_allowed"));
        }
        assert_eq!(world.accesses(), Vec::<String>::new());
        for auth in [Some("api_key"), None] {
            host.send(&start("s3", auth));
            assert_eq!(host.line(), error("s3", "api_key_required"));
        }
        assert_eq!(world.accesses(), reads);
        assert_eq!(shut_down(host), "");
    }
    assert_eq!(world.connections(), 0);
}

fn a_host_run_uses_its_own_key_once() {
    let world = World::new(|_, reply| say(reply, "Hello from the model."));
    world.save("host-exposition/openai", HOST_KEY);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.hello();
    let mut output = String::new();
    for (id, auth) in [("s1", Some("api_key")), ("s2", None)] {
        host.send(&start(id, auth));
        let events = host.until("finished");
        assert_eq!((&events[0]["event"], &events[0]["auth"]), (&json!("accepted"), &json!("api_key")));
        assert_eq!(text(&events), "Hello from the model.");
        let end = events.last().unwrap();
        assert_eq!((&end["reason"], end.get("detail")), (&json!("answered"), None));
        output += &json!(events).to_string();
    }
    let requests = world.questions();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/v1/responses"));
        assert_eq!(request.header("authorization"), format!("Bearer {HOST_KEY}"));
        let body = request.json();
        // Runs of one host are independent, and the model is Lemma's own choice for now.
        assert_eq!((&body["model"], body["input"].as_array().unwrap().len()), (&json!("gpt-6.2-sol"), 2));
        assert_eq!(body["input"][1], json!({"role": "user", "content": "hello"}));
    }
    assert!(world.accesses().iter().all(|access| access == "read host-exposition/openai"));
    output += &shut_down(host);
    for secret in ["sk-", "access-", "refresh-", "Bearer"] {
        assert!(!output.contains(secret), "{secret} in {output}");
    }
}

fn a_rejected_host_key_has_no_replacement() {
    let world = World::new(|_, reply| {
        let error = json!({"code": "invalid_api_key", "message": format!("Incorrect API key provided: {HOST_KEY}")});
        reply.full(401, &[("x-request-id", REQUEST_ID)], &json!({"error": error}).to_string());
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.hello();
    host.send(&start("s1", None));
    assert_eq!(host.event()["event"], "accepted");
    assert_eq!(
        host.line(),
        r#"{"v":1,"event":"finished","run":"r1","seq":2,"reason":"paused","code":"invalid_api_key","detail":"HTTP 401, request ID"}"#
            .replace("ID", REQUEST_ID)
    );
    assert_eq!(world.questions().len(), 1);
    assert!(world.accesses().iter().all(|access| access == "read host-exposition/openai"));
    assert_eq!(shut_down(host), "");
}

fn a_host_profile_is_only_a_name() {
    let world = World::new(|_, reply| say(reply, "No."));
    let long = "x".repeat(65);
    for name in ["", "cli/openai", "../cli", "cli\\openai", "CLI", "a b", "é", ".", &long] {
        let done = support::finish(&mut world.lemma(&["serve", "--stdio", "--profile", name]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{name:?}");
        assert!(done.stderr.contains("--profile takes a name"), "{name:?}: {}", done.stderr);
    }
    // The CLI's own name is just another host here.
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile=cli"]));
    host.hello();
    host.send(&start("s1", None));
    assert_eq!(host.line(), error("s1", "api_key_required"));
    assert_eq!(world.accesses(), ["read host-cli/openai"]);
    // Without protected storage there is no key either, and the host learns the difference.
    let mut command = world.lemma(&["serve", "--stdio", "--profile", "exposition"]);
    let mut host = Host::start(command.env("LOCKED_OUT", "1"));
    host.hello();
    host.send(&start("s1", None));
    assert_eq!(host.line(), error("s1", "storage_unavailable"));
    assert_eq!(world.connections(), 0);
}

fn a_host_key_that_changes_ends_its_run() {
    let gate = Gate::new();
    let held = gate.clone();
    // A report without an answer makes Lemma ask for one, so this run needs a second request.
    let world = World::new(move |_, reply| {
        reply.stream();
        let report = json!({"type": "function_call", "call_id": "c1", "name": "report",
            "arguments": "{\"status\":\"complete\"}"});
        reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": report}));
        held.hold();
        reply.event(&json!({"type": "response.completed", "response": {}}));
        reply.end();
    });
    for (run, replacement, code) in [(1, Some(OTHER_KEY), "connection_changed"), (2, None, "api_key_required")] {
        world.save("host-exposition/openai", HOST_KEY);
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
        host.hello();
        host.send(&start("s1", None));
        gate.reached(run);
        match replacement {
            Some(key) => world.save("host-exposition/openai", key),
            None => world.forget("host-exposition/openai"),
        }
        gate.open();
        let end = host.until("finished").pop().unwrap();
        assert_eq!((&end["reason"], &end["code"]), (&json!("paused"), &json!(code)));
        assert_eq!(world.questions().len(), run as usize, "sent with a key that is gone");
    }
}

fn a_host_can_stop_an_answer_that_is_stuck() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |_, reply| {
        reply.stream();
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Half an"}));
        held.hold();
    });
    world.save("host-exposition/openai", HOST_KEY);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.hello();
    host.send(&start("s1", None));
    host.until("text");
    gate.reached(1);
    host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
    assert_eq!(host.until("finished").pop().unwrap()["reason"], "stopped");
    assert_eq!(shut_down(host), "");
    gate.open();
}

/// A model service that is as strict about a plan as the real one.
fn model(request: &Received, reply: &mut Reply) {
    let is_plan = request.header("authorization").starts_with("Bearer access-");
    let is_key =
        [OTHER_KEY, NEW_KEY].map(|key| format!("Bearer {key}")).contains(&request.header("authorization").into());
    if !is_plan && !is_key {
        return reply.json(401, &json!({"error": {"code": "invalid_api_key", "message": "SECRET"}}));
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/models") if is_plan => reply.json(
            200,
            &json!({"models": [
                {"slug": "gpt-6.3-astra", "display_name": "GPT-6.3 Astra", "visibility": "list"},
                {"slug": "internal", "display_name": "Internal", "visibility": "hide"},
                {"slug": "gpt-6.2-sol", "display_name": "GPT-6.2 Sol", "visibility": "list"},
                {"slug": "new-thing", "display_name": "New \u{1b}[2JThing", "visibility": "list"},
            ]}),
        ),
        ("GET", "/v1/models") => {
            let models = ["whisper-9", "gpt-6.2-sol", "gpt-6-luna", "gpt-6.3-astra"].map(|id| json!({"id": id}));
            reply.json(200, &json!({"object": "list", "data": models}));
        }
        ("POST", "/v1/responses") => {
            let body = request.json();
            let fields: Vec<_> = body.as_object().unwrap().keys().map(String::as_str).collect();
            let known = ["input", "model", "reasoning", "store", "stream"];
            if is_plan && !(fields.iter().all(|field| known.contains(field)) && body["store"] == false) {
                let error = json!({"code": "subscription_sharing_unsupported_capability", "param": fields.join(".")});
                return reply.json(400, &json!({"error": error}));
            }
            let input = body["input"].as_array().unwrap();
            let last = input.iter().rfind(|item| item["role"] == "user").unwrap()["content"].as_str().unwrap();
            let refuse = |reply: &mut Reply, status, code: &str| {
                let error = json!({"code": code, "message": "SECRET", "type": "error"});
                reply.full(status, &[("x-request-id", REQUEST_ID)], &json!({"error": error}).to_string());
            };
            match last {
                "hello" => say(reply, "Hello from the model."),
                "limit" => refuse(reply, 429, "subscription_sharing_usage_limit_exceeded"),
                "unchecked" => refuse(reply, 503, "subscription_sharing_usage_unavailable"),
                "late limit" => {
                    reply.stream();
                    reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Half an"}));
                    let error = json!({"code": "subscription_sharing_usage_limit_exceeded", "message": "SECRET"});
                    reply.event(&json!({"type": "response.failed", "response": {"status": "failed", "error": error}}));
                    reply.end();
                }
                "not eligible" => refuse(reply, 403, "subscription_sharing_user_not_eligible"),
                "region" => reply.json(403, &json!({"detail": "SECRET"})),
                "unknown user" => refuse(reply, 401, "subscription_sharing_invalid_user"),
                "no credit" => refuse(reply, 429, "insufficient_quota"),
                other => say(reply, &format!("You said {other}.")),
            }
        }
        _ => reply.full(404, &[], ""),
    }
}

fn a_one_shot_pays_with_what_was_chosen() {
    let world = World::new(model);
    let saved = fs::read(world.home().join("cli/settings.json")).unwrap();
    let key = ("GPT-6.2 Sol - High - OpenAI API key", "Bearer sk-", "openai", ["gpt-6.2-sol", "high"]);
    let plan =
        ("GPT-6.3 Astra - Medium - Using ChatGPT plan", "Bearer access-", "chatgpt-", ["gpt-6.3-astra", "medium"]);
    let chosen = if cfg!(feature = "chatgpt") { plan } else { key };
    let mut cases = vec![
        (&["run", "hello"][..], "", chosen),
        (&[], "hello", chosen),
        (&["run", "-"], "hello", chosen),
        (&["run", "--auth", "api-key", "hello"], "", key),
    ];
    if cfg!(feature = "chatgpt") {
        cases.push((&["run", "--auth=chatgpt", "hello"], "", plan));
    }
    world.accesses();
    for (number, (arguments, input, (line, bearer, record, asked))) in cases.iter().enumerate() {
        let done = finish(&mut world.lemma(arguments), input.as_bytes());
        assert_eq!((done.code(), done.stdout.as_str()), (0, "Hello from the model.\n"), "{}", done.stderr);
        assert_eq!(done.stderr, format!("lemma: {line}\n"));
        let questions = world.questions();
        assert_eq!(questions.len(), number + 1);
        assert!(questions[number].header("authorization").starts_with(bearer), "{arguments:?}");
        let body = questions[number].json();
        assert_eq!([&body["model"], &body["reasoning"]["effort"]], *asked, "{arguments:?}");
        let accesses = world.accesses();
        assert!(accesses.iter().all(|access| access.starts_with(&format!("read cli/{record}"))), "{accesses:?}");
    }
    assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), saved);
}

fn a_one_shot_never_sets_anything_up() {
    let world = World::empty(model);
    for (arguments, input) in [
        (&["run", "hello"][..], ""),
        (&["run", "--persist", "hello"], ""),
        (&["run", "--auth", "api-key", "hello"], ""),
        (&["run", "--auth", "chatgpt", "hello"], ""),
        // Redirected input is a prompt. It answers no questions and holds no keys.
        (&[], "1\n\n"),
        (&[], "/account\n2\nsk-synthetic-typed\n"),
    ] {
        let done = finish(&mut world.lemma(arguments), input.as_bytes());
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        let expected = if arguments.contains(&"chatgpt") && !cfg!(feature = "chatgpt") {
            "This build uses API keys only."
        } else {
            "Start `lemma` in a terminal"
        };
        assert!(done.stderr.contains(expected), "{arguments:?}: {}", done.stderr);
    }
    assert_eq!(world.connections(), 0);
    let left: Vec<_> = fs::read_dir(world.scratch.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert!(left.iter().all(|name| name == "vault.log" || name == "services"), "{left:?}");
    let wrong = finish(&mut world.lemma(&["run", "--auth", "anthropic", "hello"]), b"");
    assert_eq!(wrong.code(), 2);
    let expected =
        if cfg!(feature = "chatgpt") { "--auth takes chatgpt or api-key" } else { "This build uses API keys only." };
    assert!(wrong.stderr.contains(expected), "{}", wrong.stderr);
}

fn a_choice_that_no_longer_works_is_not_replaced() {
    let world = World::new(model);
    // The key-only build finds a choice that only the full build can honor.
    world.choose("chatgpt", |_| {});
    #[cfg(feature = "chatgpt")]
    {
        let account = settings::load(&world.home()).chatgpt.unwrap().account.unwrap();
        let record = format!("cli/{account}");
        let content = world.vault().read(&record).unwrap().unwrap();
        let mut content: Value = serde_json::from_slice(&content).unwrap();
        assert!(content["standing"].take().is_object());
        content["standing"] = "signed_out".into();
        world.save(&record, &content.to_string());
    }
    world.accesses();
    let done = finish(&mut world.lemma(&["run", "hello"]), b"");
    let expected = if cfg!(feature = "chatgpt") { "signed out of ChatGPT" } else { "This build uses API keys only." };
    assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
    assert!(done.stderr.contains(expected), "{}", done.stderr);
    assert!(!world.accesses().contains(&"read cli/openai".into()), "it looked at the key");
    // And the other way round.
    world.forget("cli/openai");
    let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "hello"]), b"");
    assert_eq!(done.code(), 2);
    assert!(done.stderr.contains("no OpenAI API key"), "{}", done.stderr);
    assert_eq!(world.accesses(), ["read cli/openai"]);
    // Without protection there is nothing to use either.
    let done = finish(world.lemma(&["run", "--auth", "api-key", "hello"]).env("LOCKED_OUT", "1"), b"");
    assert_eq!(done.code(), 2);
    assert!(done.stderr.contains("protected storage"), "{}", done.stderr);
    assert_eq!(world.questions().len(), 0);
}

fn a_dollar_limit_that_nobody_can_keep_to_is_refused_before_anything_is_sent() {
    let world = World::new(model);
    if cfg!(feature = "chatgpt") {
        // Not even if the plan is only what was chosen last.
        for arguments in
            [&["run", "--max-cost", "2", "hello"][..], &["run", "--auth", "chatgpt", "--max-cost=2", "hello"]]
        {
            let done = finish(&mut world.lemma(arguments), b"");
            assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
            assert!(done.stderr.contains("A ChatGPT plan has no price for each request"), "{}", done.stderr);
        }
    }
    world.choose("api_key", |settings| {
        settings.api_key = Some(Choice { effort: None, ..choice("gpt-unpriced", "GPT Unpriced", "") })
    });
    for more in [&[][..], &["--persist"]] {
        let arguments = [&["run", "--auth", "api-key", "--max-cost", "2", "hello"][..], more].concat();
        let done = finish(&mut world.lemma(&arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
        assert!(done.stderr.contains("does not know what this model costs"), "{}", done.stderr);
    }
    assert_eq!(world.questions().len(), 0);
}

fn a_key_that_has_run_out_ends_the_run() {
    let world = World::new(model);
    world.accesses();
    let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--persist", "no credit"]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (1, ""));
    assert!(
        done.stderr.contains("no credit left") && done.stderr.contains(&format!("HTTP 429, request {REQUEST_ID}")),
        "{}",
        done.stderr
    );
    assert!(!done.stderr.contains("SECRET"));
    assert_eq!(world.questions().len(), 1);
    assert!(world.accesses().iter().all(|access| access == "read cli/openai"));
}

#[cfg(feature = "chatgpt")]
fn a_plan_and_a_key_get_the_same_request() {
    let world = World::new(model);
    world.choose("chatgpt", |settings| {
        settings.api_key = Some(choice("gpt-6.3-astra", "GPT-6.3 Astra", "medium"));
    });
    let answers = ["chatgpt", "api-key"].map(|auth| finish(&mut world.lemma(&["run", "--auth", auth, "hello"]), b""));
    assert_eq!(answers[0].stdout, answers[1].stdout);
    let [plan, key] = &world.questions()[..] else { panic!("two requests") };
    assert_eq!(plan.json(), key.json());
    assert_eq!(key.header("authorization"), format!("Bearer {OTHER_KEY}"));
    assert!(plan.header("authorization").starts_with("Bearer access-"));
    for (request, stranger) in [(plan, "sk-"), (key, "access-")] {
        let everything = format!("{request:?}");
        assert!(!everything.contains(stranger) && !everything.contains("refresh-"), "{everything}");
        assert!(!request.body.contains("sk-") && !request.body.contains("access-"), "{}", request.body);
    }
}

#[cfg(feature = "chatgpt")]
fn a_limit_never_changes_who_pays() {
    let world = World::new(model);
    world.accesses();
    let usage = "Manage usage: https://chatgpt.com/settings/usage";
    for (question, stdout, expected, trace) in [
        ("limit", "", usage, "HTTP 429, request req_0"),
        ("late limit", "Half an\n", usage, "HTTP 200, request req_0"),
        ("not eligible", "", "does not allow", "HTTP 403, request req_0"),
        ("region", "", "from this account or region", "HTTP 403"),
        ("unknown user", "", "OpenAI did not accept this", "HTTP 401, request req_0"),
    ] {
        for persist in [&[][..], &["--persist"]] {
            let before = world.questions().len();
            let done = finish(&mut world.lemma(&[&["run"], persist, &[question]].concat()), b"");
            assert_eq!((done.code(), done.stdout.as_str()), (1, stdout), "{question}: {}", done.stderr);
            assert!(done.stderr.contains(expected) && done.stderr.contains(trace), "{question}: {}", done.stderr);
            assert!(!done.stderr.contains("SECRET"), "{}", done.stderr);
            assert_eq!(world.questions().len(), before + 1, "{question}");
        }
    }
    // The first of these processes has renewed the sign-in. The next one knows that this was not the reason.
    let done = finish(&mut world.lemma(&["run", "unknown user"]), b"");
    let expected =
        "did not accept this ChatGPT account. Start `lemma` in a terminal to use another account or an API key.";
    assert!(done.stderr.contains(expected), "{}", done.stderr);
    assert!(world.questions().iter().all(|request| request.header("authorization").starts_with("Bearer access-")));
    assert!(!world.accesses().contains(&"read cli/openai".into()), "it looked at the key");
    // Once the session is over, nothing is sent at all.
    world.issuer.intercept(|request, reply| {
        let renewal = request.path == TOKEN;
        if renewal {
            reply.json(400, &json!({"error": "invalid_grant"}));
        }
        renewal
    });
    let before = world.questions().len();
    for (question, requests) in [("unknown user", 1), ("hello", 0)] {
        let done = finish(&mut world.lemma(&["run", question]), b"");
        assert!(done.code() != 0 && done.stderr.contains("signed out of ChatGPT"), "{}", done.stderr);
        assert_eq!(world.questions().len(), before + 1, "{question}: {requests}");
    }
}

/// A child that sends something with what the executable uses.
fn fetch() -> i32 {
    let url = std::env::args().nth(3).unwrap();
    let post = Request {
        url: &url,
        bearer: Some("synthetic-token"),
        headers: &[],
        body: Some(("application/json", b"{}".to_vec())),
    };
    let client = Services::real().unwrap().client;
    println!("{:?}", client.send(post, None, &Cancel::default()).map(|response| response.status));
    0
}

/// A proxy learns where a request goes. If it opens the connection to learn more, there is no request.
fn a_proxy_is_used_but_not_trusted() {
    for variable in ["ALL_PROXY", "HTTPS_PROXY"] {
        let (scratch, trap) = (Scratch::new(), Trap::set());
        let mut fetch = child(&scratch, "fetch");
        // A name that no network can ever resolve.
        let done = finish(fetch.arg("https://lemma.invalid/v1/responses").env(variable, trap.url()), b"");
        assert_eq!(done.stdout, "Err(Untrusted)\n", "{variable}: {}", done.stderr);
        let visits = trap.visits();
        let [visit] = &visits[..] else { panic!("{visits:?}") };
        assert!(visit.head.starts_with("CONNECT lemma.invalid:443 HTTP/1.1\r\n"), "{visit:?}");
        assert!(visit.was_shown && visit.heard.is_empty() && !visit.head.contains("synthetic"), "{visit:?}");
    }
}
