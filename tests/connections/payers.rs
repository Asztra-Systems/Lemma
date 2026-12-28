//! What happens to who pays when several Lemma processes share one computer. Every window, run and host here is a process
//! of its own, and they meet only in the files.

use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::dialogs::{Desk, SAVED_KEY, holds, input, user};
#[cfg(feature = "chatgpt")]
use super::dialogs::{in_need_of_a_renewal, still_works};
use super::*;
use support::PATIENCE;
#[cfg(feature = "chatgpt")]
use support::issuer::{REVOKE, id_token};

pub const TESTS: &[(&str, fn())] = tests![
    a_key_from_another_window_waits_until_somebody_chooses_it,
    a_key_that_is_replaced_during_a_choice_is_not_adopted,
    #[cfg(feature = "chatgpt")]
    a_key_that_is_replaced_behind_the_menu_is_not_adopted,
    a_key_that_does_not_work_replaces_nothing,
    #[cfg(feature = "chatgpt")]
    a_refused_renewal_leaves_no_persist_behind,
    logging_out_deletes_only_the_key_in_use,
    a_key_that_cannot_be_deleted_is_not_called_deleted,
    a_one_shot_stays_with_the_key_it_began_with,
    a_host_beside_a_window_has_only_its_own_key,
    #[cfg(feature = "chatgpt")]
    two_processes_share_one_renewal,
    #[cfg(feature = "chatgpt")]
    signing_out_during_a_renewal_ends_what_it_brings,
    #[cfg(feature = "chatgpt")]
    nothing_brings_back_a_session_that_is_signed_out,
];

const CHANGED: &str = "The saved account or key has changed in the meantime, so nothing was sent.";

/// Where the menu of payers has the key, and the way from there to where one is entered.
fn to_the_key(desk: &mut Desk) -> String {
    let menu = desk.enter("/account");
    menu + &desk.enter(SAVED_KEY)
}

/// How many requests of any kind this key has signed.
fn signed(world: &World, key: &str) -> usize {
    let bearer = format!("Bearer {key}");
    world.server().received().iter().filter(|request| request.header("authorization") == bearer).count()
}

fn settings_of(world: &World) -> Vec<u8> {
    fs::read(world.home().join("cli/settings.json")).unwrap()
}

/// Waits until the log of the store has this line so many times.
fn logged(world: &World, line: &str, times: usize) {
    let start = Instant::now();
    let count = || {
        let log = fs::read_to_string(world.scratch.path().join("vault.log")).unwrap_or_default();
        log.lines().filter(|entry| entry.starts_with(line)).count()
    };
    while count() < times {
        assert!(start.elapsed() < PATIENCE, "{line:?} happened {} times, not {times}", count());
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn a_key_from_another_window_waits_until_somebody_chooses_it() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let (mut first, mut second) = (Desk::at(&world), Desk::at(&world));
    first.ready();
    second.ready();
    first.enter("hello");
    to_the_key(&mut second);
    holds(&second.enter(NEW_KEY), &["GPT-6.2 Sol · High", "OpenAI API key"]);

    let (requests, saved) = (world.server().received().len(), settings_of(&world));
    for line in ["more", "/effort", "/model", "again"] {
        holds(&first.enter("/persist on"), &["Persist on"]);
        let refused = first.enter(line);
        assert_eq!((signed(&world, NEW_KEY), world.server().received().len()), (1, requests), "{line}");
        holds(&refused, &[CHANGED, "Type /account to begin a new conversation with it.", "Persist off · /help"]);
        assert!(settings_of(&world) == saved, "{line} changed the settings");
    }
    first.enter("/persist on");
    holds(&to_the_key(&mut first), &["to use the saved key. It is not the one that this window has used."]);
    assert_eq!(world.server().received().len(), requests);
    holds(&first.enter(""), &["This is a new conversation.", "GPT-6.2 Sol · High", "Persist off · /help"]);
    assert_eq!(world.server().received().len(), requests, "something was sent before anybody asked for it");
    holds(&first.enter("fresh"), &["You said fresh."]);
    let questions = world.questions();
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].header("authorization"), format!("Bearer {OTHER_KEY}"));
    assert_eq!(questions[1].header("authorization"), format!("Bearer {NEW_KEY}"));
    assert_eq!(input(&questions[1]), [user("fresh")]);

    // A key that is gone is no reason to look for another one either.
    world.forget("cli/openai");
    for line in ["more", "/effort", "/model"] {
        holds(&first.enter(line), &["There is no OpenAI API key saved. Type /account to enter one."]);
    }
    assert_eq!(world.questions().len(), 2);
    first.leave();
    second.leave();
}

fn a_key_that_is_replaced_during_a_choice_is_not_adopted() {
    let (gate, is_held) = (Gate::new(), Arc::new(AtomicBool::new(false)));
    let (held, holding) = (gate.clone(), is_held.clone());
    let world = World::new(move |request, reply| {
        if request.path == "/v1/models" && holding.load(Ordering::SeqCst) {
            held.hold();
        }
        model(request, reply);
    });
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let saved = settings_of(&world);
    let first = String::from_utf8(world.vault().read("cli/openai").unwrap().unwrap().to_vec()).unwrap();
    for (command, choice, during_the_list) in [("/effort", "5", false), ("/model", "2", false), ("/model", "2", true)] {
        is_held.store(during_the_list, Ordering::SeqCst);
        if during_the_list {
            desk.terminal.press(&format!("{command}\r"));
            gate.reached(1);
            world.save("cli/openai", NEW_KEY);
            gate.open();
            desk.ready();
        } else {
            desk.enter(command);
            world.save("cli/openai", NEW_KEY);
        }
        let refused = desk.enter(choice);
        holds(&refused, &[CHANGED, "GPT-6.2 Sol · High"]);
        assert!(!refused.contains("This is a new conversation"), "{refused}");
        assert!(settings_of(&world) == saved, "{command} changed the settings");
        // Once the first record is back, so is the conversation.
        world.save("cli/openai", &first);
        let before = world.questions().len();
        desk.enter("more");
        let questions = world.questions();
        assert_eq!((questions.len(), &input(&questions[before])[0]), (before + 1, &user("hello")));
    }
    // The key that somebody agrees to use is the one that was there when they were asked.
    to_the_key(&mut desk);
    world.save("cli/openai", NEW_KEY);
    let requests = world.server().received().len();
    let again = desk.enter("");
    holds(&again, &[CHANGED, "to use the saved key. It is not the one that this window has used."]);
    assert!(!again.contains("This is a new conversation"), "{again}");
    assert_eq!((signed(&world, NEW_KEY), world.server().received().len()), (0, requests));
    assert!(settings_of(&world) == saved);
    holds(&desk.enter(""), &["This is a new conversation."]);
    desk.enter("fresh");
    assert_eq!((signed(&world, NEW_KEY), input(world.questions().last().unwrap())), (1, vec![user("fresh")]));
    desk.leave();
}

/// The menu says that a key is saved, and that is the one somebody means.
#[cfg(feature = "chatgpt")]
fn a_key_that_is_replaced_behind_the_menu_is_not_adopted() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let saved = settings_of(&world);
    holds(&desk.enter("/account"), &["3  OpenAI API key · saved"]);
    world.save("cli/openai", NEW_KEY);
    holds(&desk.enter("3"), &["Press Enter alone to keep the saved key."]);
    let refused = desk.enter("");
    holds(&refused, &[CHANGED, "Press Enter alone to keep the saved key."]);
    assert!(!refused.contains("This is a new conversation") && settings_of(&world) == saved, "{refused}");
    holds(&desk.enter(""), &["This is a new conversation.", "OpenAI API key"]);
    desk.enter("fresh");
    assert_eq!((signed(&world, OTHER_KEY), signed(&world, NEW_KEY)), (0, 1));
    desk.leave();
}

fn a_key_that_does_not_work_replaces_nothing() {
    let world = World::new(|request, reply| {
        if request.header("authorization") == "Bearer sk-synthetic-blocked" {
            return reply.json(403, &json!({"error": {"code": "something_new", "message": "SECRET"}}));
        }
        model(request, reply);
    });
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let saved = settings_of(&world);
    to_the_key(&mut desk);
    // Only a key that OpenAI calls restricted, or calls nothing, can be used without a list of models.
    let refused = desk.enter("sk-synthetic-blocked");
    holds(&refused, &["OpenAI does not allow this request", "To try again, paste a key"]);
    // One that works but cannot be saved is not used either.
    const FILE_SHARE_READ: u32 = 1;
    let path = world.home().join("cli/openai.open");
    let open = File::options().read(true).share_mode(FILE_SHARE_READ).open(path).unwrap();
    holds(&desk.enter(NEW_KEY), &["The protected storage of this computer is not available."]);
    drop(open);
    desk.interrupt();
    assert_eq!(world.key("cli/openai"), OTHER_KEY);
    assert!(settings_of(&world) == saved);
    desk.enter("more");
    let questions = world.questions();
    assert_eq!((questions.len(), &input(&questions[1])[0]), (2, &user("hello")));
    assert_eq!(questions[1].header("authorization"), format!("Bearer {OTHER_KEY}"));
    desk.leave();
}

/// Asking for the models can be what ends a session.
#[cfg(feature = "chatgpt")]
fn a_refused_renewal_leaves_no_persist_behind() {
    let (world, gate) = in_need_of_a_renewal();
    gate.open();
    world.issuer.intercept(|request, reply| {
        let is_renewal = request.path == TOKEN;
        if is_renewal {
            let person = Person { claims: |claims| claims["exp"] = 1.into(), ..Person::new("ada") };
            let token = id_token(&format!("http://{}", request.header("host")), &person, None);
            reply.json(200, &json!({"access_token": "access-new", "refresh_token": "refresh-new", "id_token": token}));
        }
        is_renewal
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist on");
    holds(&desk.enter("/model"), &["Is the clock of this computer right?", "Persist off · /help"]);
    holds(&desk.enter("hello"), &["You are signed out of ChatGPT."]);
    assert_eq!(world.questions().len(), 0);
    desk.leave();
}

fn logging_out_deletes_only_the_key_in_use() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let (mut first, mut second) = (Desk::at(&world), Desk::at(&world));
    first.ready();
    second.ready();
    first.enter("hello");
    first.enter("/persist on");
    to_the_key(&mut second);
    second.enter(NEW_KEY);
    let left = first.enter("/logout");
    holds(&left, &["Another window has replaced the key of this one", "The new key stays"]);
    assert!(!left.contains("is deleted"), "{left}");
    assert_eq!(world.key("cli/openai"), NEW_KEY);
    holds(&second.enter("mine"), &["You said mine."]);
    assert_eq!(world.questions().last().unwrap().header("authorization"), format!("Bearer {NEW_KEY}"));
    // The first window uses nothing until somebody chooses again, and then it begins anew.
    first.enter(SAVED_KEY);
    holds(&first.enter(""), &["This is a new conversation.", "Persist off · /help"]);
    first.enter("fresh");
    assert_eq!(input(world.questions().last().unwrap()), [user("fresh")]);

    // Somebody else has already deleted it.
    world.forget("cli/openai");
    let left = first.enter("/logout");
    holds(&left, &["There was no key left to delete on this computer."]);
    assert!(!left.contains("is deleted"), "{left}");
    assert!(world.vault().read("cli/openai").unwrap().is_none());
    assert_eq!(world.questions().len(), 3);
}

fn a_key_that_cannot_be_deleted_is_not_called_deleted() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    // Others may read the file as long as this is open, but not delete it.
    const FILE_SHARE_READ: u32 = 1;
    let path = world.home().join("cli/openai.open");
    let open = File::options().read(true).share_mode(FILE_SHARE_READ).open(path).unwrap();
    let kept = desk.enter("/logout");
    holds(&kept, &["Nothing was deleted, and this window still uses the key.", "GPT-6.2 Sol · High"]);
    assert!(!kept.contains("is deleted"), "{kept}");
    drop(open);
    assert_eq!(world.key("cli/openai"), OTHER_KEY);
    desk.enter("more");
    assert_eq!(
        input(world.questions().last().unwrap()),
        [user("hello"), message("Hello from the model."), user("more")]
    );
    holds(&desk.enter("/logout"), &["is deleted from this computer"]);
}

/// Its prompt can take a while to arrive.
fn a_one_shot_stays_with_the_key_it_began_with() {
    let world = World::new(model);
    world.accesses();
    for (replacement, expected) in [(Some(NEW_KEY), CHANGED), (None, "There is no OpenAI API key saved.")] {
        world.save("cli/openai", OTHER_KEY);
        let mut run = Host::start(&mut world.lemma(&["run", "--auth", "api-key", "-"]));
        logged(&world, "read cli/openai", 1);
        match replacement {
            Some(key) => world.save("cli/openai", key),
            None => world.forget("cli/openai"),
        }
        run.write(b"hello");
        drop(run.stdin.take());
        let (status, stderr) = run.end();
        assert_eq!(status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(world.accesses().iter().all(|access| access == "read cli/openai"));
    }
    assert_eq!(world.connections(), 0);
}

fn a_host_beside_a_window_has_only_its_own_key() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("hello"), &["Hello from the model."]);
    world.accesses();
    let (before, connections) = (world.server().received().len(), world.connections());
    let host = || {
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
        host.hello();
        host.send(&start("s1", Some("chatgpt")));
        assert_eq!(host.line(), error("s1", "auth_not_allowed"));
        host
    };
    let mut asking = host();
    asking.send(&start("s2", None));
    assert_eq!(asking.line(), error("s2", "api_key_required"));
    assert_eq!((world.server().received().len(), world.connections()), (before, connections));

    // One that OpenAI does not know, and one that works. In between, the host asks again on its own.
    let end = |host: &mut Host, id: &str| {
        host.send(&start(id, Some("api_key")));
        host.until("finished").pop().unwrap()
    };
    world.save("host-exposition/openai", "sk-synthetic-wrong");
    let refused = end(&mut asking, "s3");
    assert_eq!((&refused["reason"], &refused["code"]), (&json!("paused"), &json!("invalid_api_key")));
    world.save("host-exposition/openai", NEW_KEY);
    assert_eq!(end(&mut asking, "s4")["reason"], "answered");
    assert_eq!((signed(&world, "sk-synthetic-wrong"), signed(&world, NEW_KEY)), (1, 1));
    assert_eq!(world.server().received().len(), before + 2, "more than the two questions");
    shut_down(asking);

    let accesses = world.accesses();
    assert!(accesses.iter().all(|access| access == "read host-exposition/openai"), "{accesses:?}");
    assert!(!world.scratch.path().join("browser").exists());
    holds(&desk.enter("mine"), &["You said mine."]);
    desk.leave();
}

#[cfg(feature = "chatgpt")]
fn renewals(world: &World) -> usize {
    world.issuer.forms(TOKEN).iter().filter(|form| form["grant_type"] == "refresh_token").count()
}

#[cfg(feature = "chatgpt")]
fn session(world: &World) -> Value {
    let account = settings::load(&world.home()).chatgpt.unwrap().account.unwrap();
    let record = world.vault().read(&format!("cli/{account}")).unwrap().unwrap();
    serde_json::from_slice::<Value>(&record).unwrap()["standing"].take()
}

#[cfg(feature = "chatgpt")]
fn two_processes_share_one_renewal() {
    let (world, gate) = in_need_of_a_renewal();
    let run = || finish(&mut world.lemma(&["run", "hello"]), b"");
    std::thread::scope(|scope| {
        let both = [scope.spawn(run), scope.spawn(run)];
        gate.reached(1);
        // One has the lock and waits for the service. The other one waits for the lock.
        logged(&world, "lock cli/chatgpt", 2);
        assert_eq!((renewals(&world), world.questions().len()), (1, 0));
        gate.open();
        for done in both.map(|run| run.join().unwrap()) {
            assert_eq!((done.code(), done.stdout.as_str()), (0, "Hello from the model.\n"), "{}", done.stderr);
        }
    });
    let bearer = format!("Bearer {}", session(&world)["signed_in"]["access"].as_str().unwrap());
    let questions = world.questions();
    assert_eq!((questions.len(), renewals(&world)), (2, 1));
    assert!(questions.iter().all(|question| question.header("authorization") == bearer), "not the same session");
    still_works(&world);
    assert_eq!(world.questions().last().unwrap().header("authorization"), bearer);
}

/// The renewal comes first, so signing out waits for it and ends the session that it brings.
#[cfg(feature = "chatgpt")]
fn signing_out_during_a_renewal_ends_what_it_brings() {
    let (world, gate) = in_need_of_a_renewal();
    let mut desk = Desk::at(&world);
    desk.ready();
    std::thread::scope(|scope| {
        let run = scope.spawn(|| finish(&mut world.lemma(&["run", "hello"]), b""));
        gate.reached(1);
        desk.terminal.press("/logout\r");
        logged(&world, "lock cli/chatgpt", 2);
        assert!(!desk.terminal.text().contains("Signed out"), "it did not wait");
        gate.open();
        holds(&desk.ready(), &["Signed out of ChatGPT.", "ada@example.com · signed out"]);
        // This question was admitted before that.
        let done = run.join().unwrap();
        assert_eq!((done.code(), done.stdout.as_str()), (0, "Hello from the model.\n"), "{}", done.stderr);
    });
    assert_eq!((session(&world), world.issuer.sessions().len()), (json!("signed_out"), 0));
    let done = finish(&mut world.lemma(&["run", "hello"]), b"");
    assert!(done.code() == 2 && done.stderr.contains("You are signed out of ChatGPT."), "{}", done.stderr);
    assert_eq!((world.questions().len(), renewals(&world)), (1, 1));
}

/// Signing out comes first, and the service cannot be asked to confirm it.
#[cfg(feature = "chatgpt")]
fn nothing_brings_back_a_session_that_is_signed_out() {
    let (world, _) = in_need_of_a_renewal();
    let gate = Gate::new();
    let held = gate.clone();
    world.issuer.intercept(move |request, reply| {
        let is_revocation = request.path == REVOKE;
        if is_revocation {
            held.hold();
            reply.full(503, &[], "");
        }
        is_revocation
    });
    let (mut first, mut second) = (Desk::at(&world), Desk::at(&world));
    first.ready();
    second.ready();
    first.terminal.press("/logout\r");
    gate.reached(1);
    // The other window and a new process find out at once. Neither renews anything.
    holds(&second.enter("hello"), &["You are signed out of ChatGPT. Type /account to sign in again."]);
    let done = finish(&mut world.lemma(&["run", "hello"]), b"");
    assert!(done.code() == 2 && done.stderr.contains("You are signed out of ChatGPT."), "{}", done.stderr);
    for attempt in 1..=3 {
        gate.reached(attempt);
        gate.open();
    }
    let left = first.ready();
    holds(&left, &["OpenAI has not confirmed the end of the session", "ada@example.com · signed out"]);
    assert_eq!((session(&world), renewals(&world), world.questions().len()), (json!("signed_out"), 0, 0));
    holds(&Desk::at(&world).ready(), &["You are signed out of ChatGPT."]);
}
