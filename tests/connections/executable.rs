//! The executable itself, with the real store and the real addresses. Its only way out is a proxy that answers in the
//! name of every server, so nothing gets past this computer.

use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;

use lemma::vault::Protected;
use support::vault::{forget, save};

use super::providers::{CLAUDE_KEY, HOST_CLAUDE_KEY, claude};
use super::*;

const OPENAI: &str = "api.openai.com";
const ANTHROPIC: &str = "api.anthropic.com";

pub const TESTS: &[(&str, fn())] = tests![
    a_host_gets_nothing_from_the_person_at_the_keyboard,
    a_credential_is_shown_to_nobody_but_its_provider,
    help_and_version_need_nothing,
    only_a_sign_in_loads_what_opens_browsers,
];

/// The home of a person who uses the CLI every day, as the executable keeps it.
struct Desk {
    world: World,
    trap: Trap,
}

impl Desk {
    fn new() -> Self {
        // Nothing below may depend on luck, so this comes first.
        a_proxy_is_used_but_not_trusted();
        let world = World::new(|_, reply| say(reply, "No."));
        let (open, protected) = (world.vault(), Protected::at(&world.home()));
        for name in open.list("cli").unwrap() {
            save(&protected, &name, &open.read(&name).unwrap().unwrap());
            forget(&open, &name);
        }
        Self { world, trap: Trap::set() }
    }

    fn vault(&self) -> Protected {
        Protected::at(&self.world.home())
    }

    fn lemma(&self, arguments: &[&str]) -> Command {
        let mut lemma = support::lemma(&self.world.scratch);
        for variable in ["ALL_PROXY", "HTTPS_PROXY"] {
            lemma.env(variable, self.trap.url());
        }
        // Other programs would take these as an invitation.
        for variable in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "OPENAI_ACCESS_TOKEN",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            lemma.env(variable, "sk-synthetic-from-the-environment");
        }
        for variable in ["OPENAI_BASE_URL", "OPENAI_API_BASE", "CODEX_REFRESH_TOKEN_URL_OVERRIDE", "ANTHROPIC_BASE_URL"]
        {
            lemma.env(variable, "http://lemma.invalid/v1");
        }
        lemma.args(arguments);
        lemma
    }

    /// Opens every file of the person in a way that keeps everybody else out.
    fn hold(&self) -> Vec<File> {
        let entries = fs::read_dir(self.world.home().join("cli")).unwrap();
        entries.map(|entry| File::options().read(true).share_mode(0).open(entry.unwrap().path()).unwrap()).collect()
    }
}

fn a_host_gets_nothing_from_the_person_at_the_keyboard() {
    let desk = Desk::new();
    let held = desk.hold();
    assert!(held.len() >= 3, "{held:?}");
    // This does keep everybody out.
    let done = finish(&mut desk.lemma(&["run", "--auth", "api-key", "hello"]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{}", done.stderr);
    for profile in [
        &[][..],
        &["--profile", "exposition"],
        &["--profile", "cli"],
        &["--profile", "exposition", "--provider", "anthropic"],
        &["--provider", "anthropic"],
    ] {
        let mut host = Host::start(&mut desk.lemma(&[&["serve", "--stdio"], profile].concat()));
        host.send(r#"{"v":1,"op":"hello","id":"h1","client":"lemma-cli","capabilities":["chatgpt","auth"]}"#);
        let ready = host.event();
        assert_eq!(ready["auth_methods"], json!(["api_key"]), "{ready}");
        let provider = profile.contains(&"--provider").then(|| json!("anthropic"));
        assert_eq!(ready.get("provider"), provider.as_ref(), "{ready}");
        host.send(&start("s1", Some("chatgpt")));
        assert_eq!(host.line(), error("s1", "auth_not_allowed"), "{profile:?}");
        for auth in [Some("api_key"), None] {
            host.send(&start("s1", auth));
            assert_eq!(host.line(), error("s1", "api_key_required"), "{profile:?}");
        }
        assert_eq!(shut_down(host), "", "{profile:?}");
    }
    let visits = desk.trap.visits();
    assert!(visits.is_empty(), "{visits:?}");
}

fn a_credential_is_shown_to_nobody_but_its_provider() {
    let desk = Desk::new();
    save(&desk.vault(), "host-exposition/openai", HOST_KEY.as_bytes());
    save(&desk.vault(), "host-exposition/anthropic", HOST_CLAUDE_KEY.as_bytes());
    save(&desk.vault(), "cli/anthropic", CLAUDE_KEY.as_bytes());
    let last = settings::load(&desk.world.home()).auth.unwrap();
    desk.world.choose(&last, |settings| {
        settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", None));
    });
    let mut output = String::new();
    for provider in ["openai", "anthropic"] {
        let arguments = ["serve", "--stdio", "--profile", "exposition", "--provider", provider];
        let mut host = Host::start(&mut desk.lemma(&arguments));
        host.hello();
        host.send(&start("s1", None));
        let events = host.until("finished");
        assert_eq!(events[0]["auth"], "api_key");
        assert_eq!(
            events[1..],
            [json!({"v": 1, "event": "finished", "run": "r1", "seq": 2, "reason": "failed", "code": "untrusted"})]
        );
        output += &json!(events).to_string();
        output += &shut_down(host);
    }

    let mut ask = |provider: &str, auth: &str| {
        let done = finish(&mut desk.lemma(&["run", "--provider", provider, "--auth", auth, "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (1, ""), "{}", done.stderr);
        output += &done.stderr;
    };
    ask("openai", "api-key");
    ask("anthropic", "api-key");
    #[cfg(feature = "chatgpt")]
    {
        ask("openai", "chatgpt");
        // A session whose time is up goes to the sign-in service, and survives the disappointment.
        let name = format!("cli/{}", settings::load(&desk.world.home()).chatgpt.unwrap().account.unwrap());
        let record = || serde_json::from_slice::<Value>(&desk.vault().read(&name).unwrap().unwrap()).unwrap();
        let mut expired = record();
        *expired.pointer_mut("/standing/signed_in/expires_at").unwrap() = 0.into();
        save(&desk.vault(), &name, expired.to_string().as_bytes());
        ask("openai", "chatgpt");
        assert_eq!(record(), expired);
    }
    let destinations: &[_] = if cfg!(feature = "chatgpt") {
        &[OPENAI, ANTHROPIC, OPENAI, ANTHROPIC, OPENAI, "auth.openai.com"]
    } else {
        &[OPENAI, ANTHROPIC, OPENAI, ANTHROPIC]
    };

    let visits = desk.trap.visits();
    assert_eq!(visits.len(), destinations.len(), "{visits:?}");
    for (visit, destination) in visits.iter().zip(destinations) {
        assert!(visit.head.starts_with(&format!("CONNECT {destination}:443 HTTP/1.1\r\n")), "{visit:?}");
        assert!(visit.was_shown && visit.heard.is_empty(), "{visit:?}");
        output += &visit.head;
    }
    for secret in ["sk-", "access-", "refresh-", "Bearer"] {
        assert!(!output.contains(secret), "{secret} in {output}");
    }
}

/// These libraries bring seven others. Every start would wait for them.
fn only_a_sign_in_loads_what_opens_browsers() {
    let executable = fs::read(env!("CARGO_BIN_EXE_lemma")).unwrap().to_ascii_lowercase();
    let is_imported = |library: &str| executable.windows(library.len()).any(|name| name == library.as_bytes());
    assert!(is_imported("crypt32.dll"));
    for library in ["shell32.dll", "ole32.dll", "user32.dll"] {
        assert!(!is_imported(library), "{library}");
    }
}

fn help_and_version_need_nothing() {
    let desk = Desk::new();
    let _held = desk.hold();
    let mut commands = vec![&["--help"][..], &["--version"], &["run", "--max-cost", "2", "hello"], &["--unknown"]];
    if cfg!(feature = "demo") {
        commands.extend([&["run", "--demo", "hello"][..], &["run", "--demo", "--persist", "hello"]]);
    }
    for arguments in commands {
        let nowhere = Scratch::new();
        let expected = finish(support::lemma(&nowhere).args(arguments), b"");
        let done = finish(&mut desk.lemma(arguments), b"");
        assert_eq!(
            (done.code(), done.stdout, done.stderr),
            (expected.code(), expected.stdout, expected.stderr),
            "{arguments:?}"
        );
    }
    let visits = desk.trap.visits();
    assert!(visits.is_empty(), "{visits:?}");
}
