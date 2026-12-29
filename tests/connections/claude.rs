//! Setting up and changing a second provider, as a person at a terminal sees it.

use super::dialogs::{Desk, SAVED_KEY, holds, input, user};
use super::providers::{
    CLAUDE_KEY, NEW_CLAUDE_KEY, WIDE_KEY, asked_claude, claude, claude_says, either, with_everything,
};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_key_for_anthropic_is_connected_like_any_other,
    a_key_for_an_organization_needs_a_workspace,
    another_provider_gets_a_new_conversation,
    a_setup_that_fails_changes_nothing,
    a_key_that_is_replaced_during_a_choice_is_not_used,
    an_effort_that_is_gone_is_corrected_before_anything_is_sent,
    a_conversation_opens_with_the_provider_it_began_with,
];

/// Where the menu of a first start has Anthropic, and where it is once somebody has signed in.
const FIRST: &str = if cfg!(feature = "chatgpt") { "3" } else { "2" };
const SECOND: &str = if cfg!(feature = "chatgpt") { "4" } else { "2" };

fn a_key_for_anthropic_is_connected_like_any_other() {
    let world = World::empty(either).without_the_web();
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &[&format!("{FIRST}  Anthropic API key · Pay for usage through your Anthropic API account.")]);
    let asked = desk.enter(FIRST);
    holds(&asked, &["invisible", "https://platform.claude.com/settings/keys", "go to Anthropic", "Anthropic bills"]);
    assert!(!asked.contains("OpenAI") && world.connections() == 0, "{asked}");
    let models = desk.enter(CLAUDE_KEY);
    holds(&models, &["Which model should answer?\n", "1  Claude Opus 5.6"]);
    // This one is on the second page.
    let connected = desk.enter("claude-new-1");
    holds(&connected, &["Claude New 1 · Persist off · /help", "Anthropic API key"]);
    holds(&desk.enter("hello"), &["Hello from Claude."]);
    // Only what the model offers, and leaving it to the model.
    let efforts = desk.enter("/effort");
    holds(&efforts, &["1  Low", "2  High", "3  Model default · in use"]);
    assert!(!efforts.contains("Max") && !efforts.contains("Medium"), "{efforts}");
    let changed = desk.enter("2");
    assert!(changed.contains("Claude New 1 · High") && !changed.contains("new conversation"), "{changed}");
    holds(&desk.enter("/persist"), &["Persist on", "Anthropic API key"]);
    desk.enter("/persist off");
    desk.enter("more");
    let screen = desk.terminal.text();
    desk.leave();

    assert!(!screen.contains("sk-") && !screen.contains("synthetic"), "{screen}");
    assert_eq!(world.key("cli/anthropic"), CLAUDE_KEY);
    let settings = fs::read_to_string(world.home().join("cli/settings.json")).unwrap();
    assert!(!settings.contains("sk-") && settings.contains("claude-new-1"), "{settings}");
    let questions = asked_claude(&world);
    let bodies: Vec<_> = questions.iter().map(Received::json).collect();
    assert_eq!((bodies.len(), bodies[0].get("output_config")), (2, None));
    assert_eq!(bodies[1]["output_config"]["effort"], "high");
    assert_eq!(bodies[1]["messages"].as_array().unwrap().len(), 3);
    assert_eq!(world.server().requests("/v1/models").len(), 2, "one list in two pages");

    let before = world.connections();
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &["Claude New 1 with high effort · Anthropic API key\n"]);
    assert_eq!(world.connections(), before);
    // Everything about it is deleted by one command.
    holds(&desk.enter("/logout"), &["deleted from this computer", "https://platform.claude.com/settings/keys"]);
    assert!(world.vault().read("cli/anthropic").unwrap().is_none());
}

fn a_key_for_an_organization_needs_a_workspace() {
    let world = World::empty(either).without_the_web();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter(FIRST);
    let asked = desk.enter(WIDE_KEY);
    holds(&asked, &["Which workspace pays?", "https://platform.claude.com/settings/workspaces"]);
    let before = world.server().received().len();
    holds(&desk.enter("the big one"), &["Paste the ID of the workspace"]);
    assert_eq!(world.server().received().len(), before);
    // A wrong one is not replaced by a guess, and nothing is saved.
    let wrong = desk.enter("wrkspc_wrong");
    holds(&wrong, &["To try again, paste a key"]);
    assert_eq!(world.server().received().len(), before + 1);
    assert!(world.vault().read("cli/anthropic").unwrap().is_none());
    desk.enter(WIDE_KEY);
    holds(&desk.enter(" wrkspc_right "), &["Which model should answer?"]);
    desk.enter("");
    holds(&desk.enter("hello"), &["Hello from Claude."]);
    desk.leave();
    // It stays with the key, in protected storage.
    let settings = fs::read_to_string(world.home().join("cli/settings.json")).unwrap();
    assert!(!settings.contains("wrkspc"), "{settings}");
    assert_eq!(finish(&mut world.lemma(&["run", "hello"]), b"").stdout, "Hello from Claude.\n");
    let questions = asked_claude(&world);
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().all(|question| question.header("anthropic-workspace-id") == "wrkspc_right"));
}

fn another_provider_gets_a_new_conversation() {
    let world = with_everything();
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    holds(&desk.enter("/persist on"), &["Persist on"]);
    let menu = desk.enter("/account");
    holds(&menu, &["OpenAI API key · in use", &format!("{SECOND}  Anthropic API key · saved")]);
    holds(&menu, &["Another choice starts a new conversation."]);
    holds(&desk.enter(SECOND), &["keep the saved key"]);
    let changed = desk.enter("");
    holds(&changed, &["This is a new conversation.", "Claude Opus 5.6 · High · Persist off", "Anthropic API key"]);
    desk.enter("fresh");
    let body = asked_claude(&world)[0].json();
    assert_eq!(body["messages"].as_array().unwrap().len(), 1, "{body}");
    assert!(!body.to_string().contains("hello"), "{body}");
    // And back. What Claude has heard stays there.
    desk.enter("/account");
    desk.enter(SAVED_KEY);
    holds(&desk.enter(""), &["This is a new conversation.", "OpenAI API key"]);
    desk.enter("again");
    assert_eq!(input(world.questions().last().unwrap()), [user("again")]);
    // Leaving one provider leaves the other alone.
    holds(&desk.enter("/logout"), &["The key is deleted from this computer."]);
    assert!(world.vault().read("cli/openai").unwrap().is_none());
    assert_eq!(world.key("cli/anthropic"), CLAUDE_KEY);
    let everything = format!("{:?}", world.questions());
    assert!(!everything.contains("sk-ant") && !everything.contains("Claude"), "{everything}");
    assert!(!format!("{:?}", asked_claude(&world)).contains(OTHER_KEY));
}

fn a_setup_that_fails_changes_nothing() {
    let world = World::new(|request, reply| match request.header("authorization") {
        "Bearer sk-ant-synthetic-empty" => reply.json(200, &json!({"data": [], "has_more": false})),
        "Bearer sk-ant-synthetic-endless" => {
            reply.json(200, &json!({"data": [], "has_more": true, "last_id": "claude-same"}));
        }
        _ => either(request, reply),
    });
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let saved = fs::read(world.home().join("cli/settings.json")).unwrap();
    for (key, expected) in [
        ("sk-ant-synthetic-wrong", "Anthropic did not accept this API key."),
        ("sk-ant-synthetic-empty", "This key has no models for Lemma right now."),
        ("sk-ant-synthetic-endless", "Anthropic"),
        // Somebody has mixed them up. It goes nowhere else to find out.
        (OTHER_KEY, "Anthropic did not accept this API key."),
    ] {
        desk.enter("/account");
        desk.enter(SECOND);
        holds(&desk.enter(key), &[expected]);
        // Back to the menu, and from there to the conversation.
        while !desk.interrupt().contains("Persist off · /help") {}
        assert!(world.vault().read("cli/anthropic").unwrap().is_none(), "{key}");
        assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), saved, "{key}");
    }
    desk.enter("more");
    let last = world.questions().pop().unwrap();
    assert_eq!((input(&last).len(), last.header("authorization")), (3, &*format!("Bearer {OTHER_KEY}")));
    assert_eq!(asked_claude(&world).len(), 0);
    desk.leave();
}

fn a_key_that_is_replaced_during_a_choice_is_not_used() {
    let world = with_everything();
    world.choose("anthropic_api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let saved = fs::read(world.home().join("cli/settings.json")).unwrap();
    let first = String::from_utf8(world.vault().read("cli/anthropic").unwrap().unwrap().to_vec()).unwrap();
    for (command, choice) in [("/model", "claude-new-1"), ("/effort", "1")] {
        desk.enter(command);
        world.save("cli/anthropic", NEW_CLAUDE_KEY);
        holds(&desk.enter(choice), &["The saved account or key has changed in the meantime, so nothing was sent."]);
        holds(&desk.enter("more"), &["The saved account or key has changed in the meantime, so nothing was sent."]);
        assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), saved);
        world.save("cli/anthropic", &first);
    }
    // An old window signs out. The key that has come since is not its own.
    world.save("cli/anthropic", NEW_CLAUDE_KEY);
    holds(&desk.enter("/logout"), &["Another window has replaced the key of this one"]);
    assert_eq!(world.key("cli/anthropic"), NEW_CLAUDE_KEY);
    assert_eq!(world.key("cli/openai"), OTHER_KEY);
    let everyone = world.server().received();
    assert!(everyone.iter().all(|request| !request.header("authorization").contains(NEW_CLAUDE_KEY)));
    assert_eq!(asked_claude(&world).len(), 1);
}

fn an_effort_that_is_gone_is_corrected_before_anything_is_sent() {
    let world = with_everything();
    world.choose("anthropic_api_key", |settings| {
        let choice = claude("claude-new-1", "Claude New 1", Some("max"));
        let traits = lemma::provider::Traits { efforts: vec!["low".into()], tools: true, ..Default::default() };
        settings.anthropic_api_key = Some(Choice { traits: Some(traits), ..choice });
    });
    let mut desk = Desk::at(&world);
    let opening = desk.ready();
    holds(&opening, &["Max effort is not available for Claude New 1", "/effort", "Claude New 1 · Persist off"]);
    assert_eq!(asked_claude(&world).len(), 0);
    let hello = desk.enter("hello");
    assert!(!hello.contains("Max effort"), "{hello}");
    assert!(asked_claude(&world)[0].json().get("output_config").is_none());
    // Everybody has been told, so nothing else stumbles over it.
    assert_eq!(finish(&mut world.lemma(&["run", "hello"]), b"").stdout, "Hello from Claude.\n");
    holds(&desk.enter("/effort"), &["1  Low", "2  Model default · in use"]);
    holds(&desk.enter("1"), &["Claude New 1 · Low"]);
    desk.leave();
    assert_eq!(settings::load(&world.home()).anthropic_api_key.unwrap().effort.as_deref(), Some("low"));
}

fn a_conversation_opens_with_the_provider_it_began_with() {
    let world = World::new(|request, reply| match request.body.contains("think of a ring") {
        true if request.headers.contains_key("anthropic-version") => claude_says(reply, "A ring from Claude."),
        true => say(reply, "A ring from OpenAI."),
        false => either(request, reply),
    });
    world.save("cli/anthropic", CLAUDE_KEY);
    for (auth, answer) in [("api_key", "A ring from OpenAI."), ("anthropic_api_key", "A ring from Claude.")] {
        world.choose(auth, |settings| {
            settings.anthropic_api_key = Some(claude("claude-opus-5-6", "Claude Opus 5.6", None));
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        holds(&desk.enter("think of a ring"), &[answer]);
        desk.leave();
    }
    let list = finish(&mut world.lemma(&["history"]), b"").stdout;
    let is_id = |word: &&str| word.len() == 13 && word.starts_with('c');
    let ids: Vec<_> = list.lines().filter_map(|line| line.split_whitespace().next()).filter(is_id).collect();
    assert_eq!(ids.len(), 2, "{list}");
    // The last choice is Claude. The older conversation belongs to OpenAI, and it stays there.
    let (before, saved) = (world.server().received().len(), settings::load(&world.home()).auth);
    let mut desk = Desk::with(&world, &["resume", ids[1]], &[]);
    holds(&desk.ready(), &["A ring from OpenAI.", "OpenAI API key"]);
    assert_eq!(world.server().received().len(), before);
    desk.enter("What is it called?");
    let last = world.server().received().pop().unwrap();
    assert_eq!((last.path.as_str(), last.header("authorization")), ("/v1/responses", &*format!("Bearer {OTHER_KEY}")));
    assert!(!last.body.contains("Claude"), "{}", last.body);
    // Another effort for this conversation says nothing about who pays for the next one.
    desk.enter("/effort");
    holds(&desk.enter("1"), &["Low"]);
    desk.leave();
    let settings = settings::load(&world.home());
    assert_eq!((settings.auth, settings.api_key.unwrap().effort.as_deref()), (saved, Some("low")));
    // Without its key it stays closed, whoever else could pay.
    world.forget("cli/openai");
    let before = world.server().received().len();
    let done = finish(&mut world.lemma(&["history", ids[1]]), b"");
    assert_eq!((done.stdout.as_str(), world.server().received().len()), ("", before), "{}", done.stderr);
    assert!(done.stderr.contains("an account or key that is not connected"), "{}", done.stderr);
}
