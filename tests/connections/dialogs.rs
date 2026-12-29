//! Setting up and changing connections, as a person at a terminal sees it.

use std::time::Duration;
#[cfg(feature = "chatgpt")]
use std::time::Instant;

use super::*;
#[cfg(feature = "chatgpt")]
use support::PATIENCE;
#[cfg(feature = "chatgpt")]
use support::issuer::{AUTHORIZE, REVOKE, SCOPES};
use support::terminal::{Terminal, key};

pub const TESTS: &[(&str, fn())] = tests![
    a_key_is_connected_and_never_shown,
    a_key_is_only_saved_once_it_works,
    a_restricted_key_can_still_be_used,
    a_deleted_key_is_gone,
    another_key_is_another_payer,
    the_key_that_was_entered_is_the_one_that_pays,
    a_key_that_is_pasted_twice_stays_hidden,
    a_key_stays_hidden_in_a_burst,
    #[cfg(feature = "chatgpt")]
    holding_ctrl_c_goes_back_once,
    a_key_needs_a_terminal_that_can_hide_it,
    ctrl_c_works_without_a_console,
    what_is_typed_while_nobody_asks_is_void,
    a_paste_without_a_console_is_one_message,
    a_choice_that_cannot_be_saved_ends_with_lemma,
    another_effort_keeps_the_conversation_and_another_model_starts_one,
    a_held_answer_can_be_stopped,
    what_is_typed_during_an_answer_stays_out_of_it,
    a_paste_during_an_answer_stays_together,
    a_long_line_during_an_answer_arrives_whole,
    words_stay_whole_at_the_edge,
    letters_of_any_width_stay_in_place,
    the_console_is_left_as_it_was,
    persist_shows_who_pays,
    answers_can_go_to_a_file,
    without_protected_storage_nothing_is_asked_for,
    #[cfg(feature = "chatgpt")]
    a_plan_is_connected_in_a_few_steps,
    #[cfg(feature = "chatgpt")]
    a_sign_in_can_be_called_off,
    #[cfg(feature = "chatgpt")]
    enter_can_be_taken_back_before_the_browser_opens,
    #[cfg(feature = "chatgpt")]
    without_a_browser_the_address_is_shown,
    #[cfg(feature = "chatgpt")]
    a_plan_needs_permission_to_be_used,
    #[cfg(feature = "chatgpt")]
    signing_out_and_in_again_continues_the_conversation,
    #[cfg(feature = "chatgpt")]
    another_payer_gets_a_new_conversation,
    #[cfg(feature = "chatgpt")]
    a_payer_that_no_longer_works_stays_the_default,
    #[cfg(feature = "chatgpt")]
    another_account_is_another_payer,
    #[cfg(feature = "chatgpt")]
    a_limit_pauses_the_conversation_and_keeps_it,
    what_persist_may_use_is_shown_and_kept,
    #[cfg(feature = "chatgpt")]
    a_plan_has_no_limit_in_dollars,
    commands_answer_while_something_is_running,
    #[cfg(feature = "chatgpt")]
    an_interrupted_sign_out_is_finished_at_the_next_start,
    #[cfg(feature = "chatgpt")]
    a_rejection_that_lasts_is_not_blamed_on_the_sign_in,
    #[cfg(feature = "chatgpt")]
    a_permission_can_end_during_a_conversation,
    #[cfg(feature = "chatgpt")]
    leaving_during_a_renewal_keeps_the_session,
    #[cfg(feature = "chatgpt")]
    nobody_has_to_wait_for_a_renewal,
    #[cfg(feature = "chatgpt")]
    closing_the_window_during_a_renewal_keeps_the_session,
    #[cfg(feature = "chatgpt")]
    a_time_limit_covers_a_renewal,
];

/// What a new terminal usually has.
const COLUMNS: u16 = 80;

/// A person at a terminal.
pub struct Desk {
    pub terminal: Terminal,
    prompts: usize,
}

impl Desk {
    pub fn at(world: &World) -> Self {
        Self::with(world, &[], &[])
    }

    pub fn with(world: &World, arguments: &[&str], environment: &[(&str, &str)]) -> Self {
        Self::watching("lemma", world, arguments, environment)
    }

    fn watching(role: &str, world: &World, arguments: &[&str], environment: &[(&str, &str)]) -> Self {
        let (home, api) = (world.home(), world.server().url());
        let mut variables = vec![("LEMMA_HOME", home.to_str().unwrap()), ("API", &api)];
        variables.extend(environment);
        let program = std::env::current_exe().unwrap();
        let arguments = [&["--child", role], arguments].concat();
        let terminal = Terminal::start(&program, &arguments, world.scratch.path(), &variables, COLUMNS);
        Self { terminal, prompts: 0 }
    }

    /// Waits for the next prompt and returns what is new above it.
    pub fn ready(&mut self) -> String {
        let text = self.terminal.prompt(self.prompts);
        let mut seen = 0;
        let is_new = |line: &&str| {
            let is_earlier = seen < self.prompts;
            seen += usize::from(line.starts_with(['›', '>']));
            !is_earlier
        };
        let new = text.lines().filter(is_new).collect::<Vec<_>>().join("\n");
        self.prompts += 1;
        // The console paints a line that was erased up to its edge.
        let is_ragged =
            |line: &str| line.ends_with(' ') && !line.starts_with(['›', '>']) && line.chars().count() < COLUMNS.into();
        assert!(!new.lines().any(is_ragged), "spaces at the end of a line:\n{new}");
        // The terminal breaks what is too long wherever it happens to be. Only an address leaves no choice.
        let is_broken = |line: &str| line.chars().count() > COLUMNS.into() && line.trim().contains(' ');
        assert!(!new.lines().any(is_broken), "a line that is too long:\n{new}");
        new
    }

    pub fn enter(&mut self, line: &str) -> String {
        self.terminal.press(&format!("{line}\r"));
        self.ready()
    }

    pub fn interrupt(&mut self) -> String {
        self.terminal.interrupt();
        self.ready()
    }

    pub fn leave(mut self) {
        self.terminal.press("/quit\r");
        assert_eq!(self.terminal.exit(), 0);
    }

    /// Agrees to sign in, and returns the address that the browser gets.
    #[cfg(feature = "chatgpt")]
    pub fn agree(&mut self, world: &World) -> String {
        self.terminal.press("\r");
        let start = Instant::now();
        loop {
            let path = world.scratch.path().join("browser");
            if let Ok(address) = fs::read_to_string(&path) {
                fs::remove_file(path).unwrap();
                self.terminal.until("a way to cancel", |text| text.trim_end().ends_with("Press Ctrl+C to cancel."));
                return address;
            }
            assert!(start.elapsed() < PATIENCE, "no browser was opened:\n{}", self.terminal.text());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What the model was sent after Lemma's own instructions.
pub fn input(request: &Received) -> Vec<Value> {
    request.json()["input"].as_array().unwrap()[1..].to_vec()
}

pub fn user(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

/// Whether everything is there, wherever lines may break.
pub fn holds(text: &str, parts: &[&str]) {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for part in parts {
        assert!(text.contains(part) || flat.contains(part), "{part:?} is missing:\n{text}");
    }
}

const STATUS: &str = "Persist off · /help";
/// The same for somebody who has never said anything about the web.
pub const AT_FIRST: &str = "Persist off · Web live · /help";
/// Where the menu of a first start has the key.
const KEY: &str = if cfg!(feature = "chatgpt") { "2" } else { "1" };
/// Where the menu has it once somebody has signed in.
pub const SAVED_KEY: &str = if cfg!(feature = "chatgpt") { "3" } else { "1" };
const PAYER: &str = if cfg!(feature = "chatgpt") { "Using ChatGPT plan" } else { "OpenAI API key" };
#[cfg(feature = "chatgpt")]
const USAGE: &str = "Manage usage: https://chatgpt.com/settings/usage";

/// Goes to where a key is entered, from a first start.
fn start_with_a_key(desk: &mut Desk) -> String {
    let opening = desk.ready();
    // There is nothing to go back to yet.
    holds(&opening, &["Lemma CLI", "Not connected", "Ctrl+C leaves."]);
    assert!(!opening.contains("goes back"), "{opening}");
    let offered = format!("{KEY}  OpenAI API key · Pay for usage through your OpenAI API account.");
    assert_eq!(opening.contains("1  Continue with ChatGPT"), cfg!(feature = "chatgpt"), "{opening}");
    holds(
        &opening,
        &[
            "How should Lemma get its answers?",
            &offered,
            "Anthropic API key · Pay for usage through your Anthropic API account.",
        ],
    );
    let asked = desk.enter(KEY);
    holds(&asked, &["Ctrl+C goes back."]);
    asked
}

fn a_key_is_connected_and_never_shown() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    let asked = start_with_a_key(&mut desk);
    holds(&asked, &["invisible", "https://platform.openai.com/settings/organization/api-keys", "to OpenAI", "bills"]);
    assert_eq!(world.connections(), 0);

    // Only models that this key can use and Lemma knows are offered, what OpenAI recommends first.
    let models = desk.enter(&format!("  {OTHER_KEY} "));
    holds(&models, &["Which model should answer?\n", "1  GPT-6.2 Sol", "2  GPT-6.3 Astra", "3  GPT-6 Luna"]);
    assert!(!models.contains("whisper") && !models.contains("Terra"), "{models}");
    // The arrow key brings back what was typed earlier, but not this.
    let wrong = desk.enter("\x1b[A?");
    assert!(wrong.contains("cannot use"), "{wrong}");
    holds(&desk.enter("gpt-6.1-terra"), &["cannot use \"gpt-6.1-terra\"."]);
    let connected = desk.enter("");
    holds(&connected, &[&format!("GPT-6.2 Sol · Medium · {AT_FIRST}"), "OpenAI API key"]);
    assert!(!connected.contains("Manage usage"), "{connected}");
    holds(&desk.enter("hello"), &["Hello from the model."]);
    let screen = desk.terminal.text();
    desk.leave();

    assert!(!screen.contains("sk-") && !screen.contains("synthetic"), "{screen}");
    let settings = fs::read_to_string(world.home().join("cli/settings.json")).unwrap();
    assert!(!settings.contains("sk-") && settings.contains("gpt-6.2-sol"), "{settings}");
    assert_eq!(world.key("cli/openai"), OTHER_KEY);
    let questions = world.questions();
    assert_eq!((questions.len(), questions[0].header("authorization")), (1, &*format!("Bearer {OTHER_KEY}")));
    assert_eq!(questions[0].json()["reasoning"]["effort"], "medium");

    // The next start asks nobody.
    let before = world.connections();
    let mut desk = Desk::at(&world);
    holds(
        &desk.ready(),
        &["GPT-6.2 Sol with medium effort · OpenAI API key\n", "Try: Find a counterexample and check it"],
    );
    assert_eq!(world.connections(), before);
}

fn a_key_is_only_saved_once_it_works() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    start_with_a_key(&mut desk);
    holds(&desk.enter(""), &["Paste the key"]);
    holds(&desk.enter("my secret key"), &["does not look like"]);
    let wrong = desk.enter("sk-synthetic-wrong");
    holds(&wrong, &["OpenAI did not accept this API key.", "HTTP 401", "To try again, paste a key and press Enter."]);
    // There is no command to type here, the question is still open.
    assert!(!wrong.contains("/account"), "{wrong}");
    assert!(world.vault().read("cli/openai").unwrap().is_none());
    let text = desk.terminal.text();
    assert!(!text.contains("sk-") && !text.contains("secret key"), "{text}");
    holds(&desk.interrupt(), &["OpenAI API key · Pay for usage"]);
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
    assert!(!world.home().join("cli/settings.json").exists());
}

fn a_restricted_key_can_still_be_used() {
    let world = World::empty(|request, reply| match request.path.as_str() {
        "/v1/models" => reply.json(403, &json!({"error": {"message": "SECRET", "code": null}})),
        _ => model(request, reply),
    });
    let mut desk = Desk::at(&world);
    start_with_a_key(&mut desk);
    let models = desk.enter(OTHER_KEY);
    holds(&models, &["does not say which models", "1  GPT-6.2 Sol", "3  GPT-6.1 Terra"]);
    holds(&desk.enter("not a model"), &["cannot use"]);
    holds(&desk.enter("gpt-7-nova"), &[&format!("gpt-7-nova · {AT_FIRST}")]);
    holds(&desk.enter("/effort"), &["does not know"]);
    holds(&desk.enter("hello"), &["Hello from the model."]);
    let body = world.questions()[0].json();
    assert_eq!((&body["model"], body.get("reasoning")), (&json!("gpt-7-nova"), None));
    desk.leave();
}

fn a_deleted_key_is_gone() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let deleted = desk.enter("/logout");
    holds(&deleted, &["deleted from this computer", "https://platform.openai.com/settings/organization/api-keys"]);
    assert!(world.vault().read("cli/openai").unwrap().is_none());
    if cfg!(feature = "chatgpt") {
        // The plan is there, but nobody has chosen it.
        holds(&deleted, &["ada@example.com", "OpenAI API key"]);
    }
    desk.enter(SAVED_KEY);
    // Whether this is the same key is not known any more, so nothing that was said before is sent.
    holds(&desk.enter(OTHER_KEY), &["new conversation", "GPT-6.2 Sol · High"]);
    desk.enter("fresh");
    assert_eq!(input(&world.questions()[1]), [user("fresh")]);
    desk.leave();
}

fn another_key_is_another_payer() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let mut replace = |key| {
        let menu = desk.enter("/account");
        holds(&menu, &["Ctrl+C goes back."]);
        holds(&menu, &["OpenAI API key · in use", &format!("Press Enter for {SAVED_KEY}")]);
        holds(&desk.enter(""), &["keep the saved key"]);
        desk.enter(key)
    };
    for same in ["", OTHER_KEY] {
        assert!(!replace(same).contains("new conversation"), "{same}");
    }
    holds(&replace(NEW_KEY), &["new conversation", "GPT-6.2 Sol · High"]);
    assert_eq!(world.key("cli/openai"), NEW_KEY);
    desk.enter("fresh");
    let last = world.questions().pop().unwrap();
    assert_eq!(last.header("authorization"), format!("Bearer {NEW_KEY}"));
    assert_eq!(input(&last), [user("fresh")]);
    desk.leave();
}

/// Somebody enters the saved key again, and another window replaces it before they have chosen a model.
fn the_key_that_was_entered_is_the_one_that_pays() {
    let world = World::empty(model);
    world.save("cli/openai", OTHER_KEY);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter(KEY);
    holds(&desk.enter(OTHER_KEY), &["Which model should answer?"]);
    world.save("cli/openai", NEW_KEY);
    desk.enter("");
    holds(&desk.enter("hello"), &["Hello from the model."]);
    assert_eq!(world.questions()[0].header("authorization"), format!("Bearer {OTHER_KEY}"));
    desk.leave();
}

fn a_key_that_is_pasted_twice_stays_hidden() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::empty(move |request, reply| match request.path.as_str() {
        "/v1/models" => {
            held.hold();
            reply.json(403, &json!({"error": {"message": "SECRET", "code": null}}));
        }
        _ => model(request, reply),
    });
    let mut desk = Desk::at(&world);
    start_with_a_key(&mut desk);
    desk.terminal.press(&format!("{OTHER_KEY}\r"));
    gate.reached(1);
    desk.terminal.press(&format!("{OTHER_KEY}\r"));
    // Nobody can tell when it has arrived.
    std::thread::sleep(Duration::from_millis(300));
    gate.open();
    let models = desk.ready();
    holds(&models, &["does not say which models", "1  GPT-6.2 Sol"]);
    assert!(!models.contains("sk-"), "{models}");
    // Somebody who pastes it here can see it, but it is not taken for a model, which would be saved for all to read.
    for pasted in [OTHER_KEY.to_owned(), format!("\"{OTHER_KEY}\""), format!("OPENAI_API_KEY={OTHER_KEY}")] {
        let refused = desk.enter(&pasted);
        holds(&refused, &["That looks like an API key, not like a model."]);
        assert!(!refused.contains("sk-"), "{refused}");
    }
    holds(&desk.enter(""), &["GPT-6.2 Sol · Medium"]);
    desk.leave();
}

/// Something types faster than anybody can, or somebody pastes the wrong text and takes it back.
fn a_key_stays_hidden_in_a_burst() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    let refused = desk.enter(&format!("{KEY}\r{OTHER_KEY}"));
    holds(&refused, &["That was more than one line, so none of it was used."]);
    // With a pause that a slow connection can cause, the key comes after the answer has turned out to be none.
    desk.terminal.press_at_a_pace(&[&format!("{KEY}\r\r"), &format!("{OTHER_KEY}\r")], Duration::from_millis(60));
    holds(&desk.ready(), &["That was more than one line, so none of it was used."]);
    desk.enter(KEY);
    holds(&desk.enter(&format!("{OTHER_KEY}\r{NEW_KEY}")), &["That was more than one line, so none of it was used."]);
    desk.terminal.press(&format!("{}\x03", format!("{OTHER_KEY}\r").repeat(400)));
    holds(&desk.ready(), &["OpenAI API key · Pay for usage"]);
    desk.terminal.press("/quit\r");
    assert_eq!(desk.terminal.exit(), 0);
    let text = desk.terminal.text();
    assert!(!text.contains("sk-"), "{text}");
    assert_eq!(world.connections(), 0);
}

#[cfg(feature = "chatgpt")]
fn holding_ctrl_c_goes_back_once() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("2"), &["Paste the key"]);
    desk.terminal.hold();
    holds(&desk.ready(), &["1  Continue with ChatGPT"]);
    holds(&desk.enter("2"), &["Paste the key"]);
    desk.interrupt();
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
}

/// A child that starts Lemma like an older Git Bash. The keyboard is a pipe there, and the terminal shows whatever is
/// typed.
pub fn piped() -> i32 {
    let program = std::env::current_exe().unwrap();
    support::terminal::without_a_console(Command::new(program).args(["--child", "lemma"]))
}

/// The keyboard cannot report Ctrl+C there. It works all the same.
fn ctrl_c_works_without_a_console() {
    let world = World::new(model);
    let mut desk = Desk::watching("piped", &world, &[], &[]);
    desk.ready();
    holds(&desk.enter("/effort"), &["Ctrl+C goes back."]);
    holds(&desk.interrupt(), &[STATUS]);
    holds(&desk.interrupt(), &["Press Ctrl+C twice or type /quit to leave."]);
    // What is entered after that arrives in order.
    for line in ["one", "two", "three"] {
        holds(&desk.enter(line), &[&format!("You said {line}.")]);
    }
    assert_eq!(world.questions().len(), 3);
    desk.interrupt();
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
}

/// Nobody can answer a question before it is there.
fn what_is_typed_while_nobody_asks_is_void() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/models" {
            held.hold();
        }
        model(request, reply);
    });
    for (number, role) in ["lemma", "piped"].into_iter().enumerate() {
        let mut desk = Desk::watching(role, &world, &[], &[]);
        let text = desk.ready();
        let status = text.lines().find(|line| line.contains(STATUS)).unwrap();
        desk.terminal.press("/model\r");
        gate.reached(number as u32 + 1);
        for line in ["3\r", "2\r"] {
            desk.terminal.press(line);
            std::thread::sleep(Duration::from_millis(100));
        }
        gate.open();
        holds(&desk.ready(), &["Which model should answer?"]);
        // Nothing has been chosen.
        holds(&desk.interrupt(), &[status]);
        desk.leave();
    }
}

fn a_paste_without_a_console_is_one_message() {
    let world = World::new(model);
    let mut desk = Desk::watching("piped", &world, &[], &[]);
    desk.ready();
    desk.terminal.press("one¶two¶¶three\r");
    desk.terminal.shows("three.");
    let questions: Vec<_> = world.questions().iter().filter_map(|question| input(question).pop()).collect();
    assert_eq!(questions, [user("one\ntwo\n\nthree")]);
}

fn a_key_needs_a_terminal_that_can_hide_it() {
    let world = World::empty(model);
    let mut desk = Desk::watching("piped", &world, &[], &[]);
    let explained = ["This terminal cannot hide what you type", "Windows Terminal"];
    desk.ready();
    let answer = desk.enter(KEY);
    holds(&answer, &explained);
    holds(&answer, &["OpenAI API key · Pay for usage"]);
    assert!(!answer.contains("Paste"), "{answer}");
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
    assert_eq!(world.connections(), 0);
}

fn a_choice_that_cannot_be_saved_ends_with_lemma() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    let settings = world.home().join("cli/settings.json");
    let locked = |is_locked| {
        let mut permissions = fs::metadata(&settings).unwrap().permissions();
        permissions.set_readonly(is_locked);
        fs::set_permissions(&settings, permissions).unwrap();
    };
    locked(true);
    desk.enter("/effort");
    let changed = desk.enter("5");
    locked(false);
    holds(&changed, &["This choice could not be saved, so it only applies until you leave.", "· Max"]);
    desk.enter("hello");
    assert_eq!(world.questions()[0].json()["reasoning"]["effort"], "max");
    desk.leave();
    assert!(!Desk::at(&world).ready().contains("· Max"));
}

fn another_effort_keeps_the_conversation_and_another_model_starts_one() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let efforts = desk.enter("/effort");
    holds(&efforts, &["1  Low", "2  Medium", "3  High", "4  Extra High", "5  Max", "· in use"]);
    // A name works like its number.
    holds(&desk.enter("extra high"), &[&format!("· Extra High · {STATUS}")]);
    desk.enter("/effort");
    let changed = desk.enter("5");
    assert!(changed.contains(&format!("· Max · {STATUS}")) && !changed.contains("new conversation"), "{changed}");
    desk.enter("more");
    let last = world.questions().pop().unwrap();
    assert_eq!(last.json()["reasoning"]["effort"], "max");
    assert_eq!(input(&last), [user("hello"), message("Hello from the model."), user("more")]);

    let models = desk.enter("/model");
    holds(&models, &["1  GPT-6", "· in use", "2  GPT-6"]);
    holds(&models, &["Which model should answer? Another one starts a new conversation."]);
    // Going back changes nothing.
    assert!(!desk.interrupt().contains("new conversation"));
    desk.enter("/model");
    let (name, id) =
        if cfg!(feature = "chatgpt") { ("GPT-6.2 Sol", "gpt-6.2-sol") } else { ("GPT-6.3 Astra", "gpt-6.3-astra") };
    holds(&desk.enter("2"), &["new conversation", &format!("{name} · Max · {STATUS}"), PAYER]);
    desk.enter("fresh");
    let last = world.questions().pop().unwrap();
    assert_eq!((&last.json()["model"], input(&last)), (&json!(id), vec![user("fresh")]));
    // Choosing the same one again is no change, and Enter alone does that.
    for same in ["2", "", &name.to_lowercase()] {
        holds(&desk.enter("/model"), &["Press Enter for 2"]);
        assert!(!desk.enter(same).contains("new conversation"));
    }
    desk.leave();
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &[&format!("{name} · Max")]);
    // Leaving it to the model is a choice as well, and another model does not take it back.
    desk.enter("/effort");
    holds(&desk.enter("model default"), &[&format!("{name} · {STATUS}")]);
    desk.enter("/model");
    holds(&desk.enter("1"), &[&format!(" · {STATUS}")]);
    desk.enter("free");
    assert!(world.questions().pop().unwrap().json()["reasoning"].get("effort").is_none());
    desk.leave();

    // Nobody has chosen that for a model of which Lemma does not know any efforts.
    world.choose("api_key", |settings| {
        let choice = settings.api_key.as_mut().unwrap();
        (choice.model, choice.name, choice.effort, choice.traits) = ("other-1".into(), "other-1".into(), None, None);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/model");
    holds(&desk.enter("GPT-6.2 Sol"), &["GPT-6.2 Sol · Medium"]);
    desk.leave();
}

fn a_held_answer_can_be_stopped() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path != "/v1/responses" || input(request).last() != Some(&user("hold")) {
            return model(request, reply);
        }
        reply.stream();
        reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": "Half an"}));
        held.hold();
    });
    let payers = if cfg!(feature = "chatgpt") { &["chatgpt", "api_key"][..] } else { &["api_key"] };
    for (number, payer) in payers.iter().enumerate() {
        world.choose(payer, |_| {});
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.terminal.press("hold\r");
        desk.terminal.shows("Half an");
        gate.reached(number as u32 + 1);
        holds(&desk.interrupt(), &["Stopped."]);
        gate.open();
        let before = world.questions().len();
        holds(&desk.enter("hello"), &["Hello from the model."]);
        let questions = world.questions();
        assert_eq!(questions.len(), before + 1);
        assert!(!questions[before].body.contains("Half an"), "{}", questions[before].body);
        desk.leave();
    }
    let mut desk = Desk::with(&world, &["run", "hold"], &[]);
    desk.terminal.shows("Half an");
    gate.reached(payers.len() as u32 + 1);
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 130);
    gate.open();
}

/// Answers "hold" in two parts. Each waits for its gate.
fn in_two_parts() -> (World, [Arc<Gate>; 2]) {
    let gates = [Gate::new(), Gate::new()];
    let [first, second] = gates.clone();
    let world = World::new(move |request, reply| {
        if request.path != "/v1/responses" || input(request).last() != Some(&user("hold")) {
            return model(request, reply);
        }
        first.hold();
        reply.stream();
        for (gate, piece) in [(None, "The first ha"), (Some(&second), "lf and the second.")] {
            gate.inspect(|gate| gate.hold());
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": piece}));
        }
        let whole = message("The first half and the second.");
        reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": whole}));
        reply.event(&json!({"type": "response.completed", "response": {"status": "completed"}}));
        reply.end();
    });
    (world, gates)
}

fn what_is_typed_during_an_answer_stays_out_of_it() {
    let (world, [first, second]) = in_two_parts();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    first.reached(1);
    desk.terminal.shows("Thinking. Ctrl+C stops.");
    first.open();
    second.reached(1);
    let half = desk.terminal.shows("The first ha");
    assert!(!half.contains("Thinking"), "{half}");
    // A line is shown once it is complete, with every correction, and what has no end yet waits for the prompt.
    let word = key(8, '\x7f', true);
    for typed in ["something else", "\x1b", "a wrong word", &word, &word, "quip\x7f\x7fest"] {
        desk.terminal.press(typed);
        std::thread::sleep(Duration::from_millis(200));
    }
    desk.terminal.press("ion\r");
    let noted = desk.terminal.shows("Queued until this answer is finished: a question");
    holds(&noted, &["\nThe first ha\n  Queued until this answer is finished: a question"]);
    assert_eq!(noted.matches("a quest").count(), 1, "{noted}");
    desk.terminal.press("unfin");
    std::thread::sleep(Duration::from_millis(200));
    second.open();
    let next = desk.terminal.until("the unfinished line", |text| text.ends_with("› unfin"));
    holds(&next, &["\nhalf and the second.\n", "\nYou said a question.\n"]);
    assert_eq!(next.matches("unfin").count(), 1, "{next}");
    desk.prompts = 2;
    desk.terminal.press("ished\r");
    holds(&desk.ready(), &["You said unfinished."]);
    let questions: Vec<_> = world.questions().iter().filter_map(|question| input(question).pop()).collect();
    assert_eq!(questions, ["hold", "a question", "unfinished"].map(user));
    desk.leave();
}

fn a_paste_during_an_answer_stays_together() {
    let (world, [first, second]) = in_two_parts();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    first.reached(1);
    first.open();
    second.reached(1);
    desk.terminal.press("one\rtwo\rthr");
    std::thread::sleep(Duration::from_millis(300));
    assert!(!desk.terminal.text().contains("Queued"), "{}", desk.terminal.text());
    second.open();
    desk.terminal.until("the paste", |text| text.ends_with("› one\ntwo\nthr"));
    desk.prompts = 2;
    desk.terminal.press("ee\r");
    desk.ready();
    assert_eq!(input(world.questions().last().unwrap()).pop(), Some(user("one\ntwo\nthree")));
    desk.leave();
}

fn a_long_line_during_an_answer_arrives_whole() {
    let (world, [first, second]) = in_two_parts();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    first.reached(1);
    first.open();
    second.reached(1);
    let long = "a long question ".repeat(300) + "ends";
    desk.terminal.press(&format!("{long}\r"));
    desk.terminal.shows("question ends");
    second.open();
    desk.ready();
    assert_eq!(input(world.questions().last().unwrap()).pop(), Some(user(&long)));
    desk.leave();
}

fn words_stay_whole_at_the_edge() {
    const LINK: &str = "https://example.com/a/rather/long/address/that/fits/into/a/line/of/its/own";
    let text =
        format!("{} {LINK} {}", "Every nilpotent element is a zero divisor. ".repeat(4), "As shown. ".repeat(12));
    let answer = text.clone();
    let world = World::new(move |request, reply| {
        if request.path != "/v1/responses" {
            return model(request, reply);
        }
        reply.stream();
        // The first piece is longer than a line.
        let (first, rest) = answer.split_at(130);
        for piece in [first].into_iter().chain(rest.split_inclusive(' ')) {
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": piece}));
        }
        reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": message(&answer)}));
        reply.event(&json!({"type": "response.completed", "response": {"status": "completed"}}));
        reply.end();
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("explain\r");
    desk.terminal.prompt(1);
    let rows = desk.terminal.rows();
    let start = rows.iter().position(|row| row.starts_with("Every")).unwrap();
    let shown = rows[start..].iter().take_while(|row| !row.trim().is_empty());
    let shown: Vec<_> = shown.map(|row| row.trim_end()).collect();
    assert!(shown.len() > 4 && shown.iter().any(|row| row.starts_with(LINK)), "{shown:#?}");
    for rows in shown.windows(2) {
        let next = rows[1].split(' ').next().unwrap();
        assert!(rows[0].len() + 1 + next.len() >= COLUMNS.into(), "there was room for {next:?}: {shown:#?}");
    }
    let words = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(words(&shown.join("\n")), words(&text), "{shown:#?}");
    desk.leave();
}

/// Consoles do not agree how wide some of these are. Whatever they do, nothing may be left over from a word that has moved.
fn letters_of_any_width_stay_in_place() {
    let texts = [
        "⚠️ The hypothesis that the ring is Noetherian cannot be dropped here, because otherwise the chain need not stop.",
        "✔️ Step 1 holds. ✔️ Step 2 holds. ✔️ Step 3 holds too, and that finishes the proof of the main theorem.",
        "Let x\u{304} and y\u{302} be the classes of x and y. Then x\u{304}y\u{302} = 0, though neither x\u{304} nor y\u{302} is zero in this ring.",
    ];
    let world = World::new(move |request, reply| {
        if request.path != "/v1/responses" {
            return model(request, reply);
        }
        let Some(Value::String(number)) = input(request).pop().map(|message| message["content"].clone()) else {
            panic!()
        };
        let text = texts[number.parse::<usize>().unwrap()];
        reply.stream();
        for piece in text.chars().collect::<Vec<_>>().chunks(4) {
            let piece: String = piece.iter().collect();
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 0, "delta": piece}));
        }
        reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": message(text)}));
        reply.event(&json!({"type": "response.completed", "response": {"status": "completed"}}));
        reply.end();
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    for (number, text) in texts.iter().enumerate() {
        let shown = desk.enter(&number.to_string());
        let answer = shown.trim_start().split("\n\n").next().unwrap();
        // What a console makes of a mark that belongs to the letter before it is its own business.
        let letters = |text: &str| -> String { text.chars().filter(|letter| letter.is_ascii()).collect() };
        let words = |text: &str| letters(text).split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(words(answer), words(text), "{answer}");
        assert_eq!(answer.lines().count(), 2, "{answer}");
    }
    desk.leave();
}

/// A child that starts Lemma from a console with unusual modes.
pub fn particular() -> i32 {
    let program = std::env::current_exe().unwrap();
    support::terminal::with_other_modes(|| {
        assert!(Command::new(program).args(["--child", "lemma"]).status().unwrap().success())
    })
}

fn the_console_is_left_as_it_was() {
    let world = World::new(model);
    let mut desk = Desk::watching("particular", &world, &[], &[]);
    desk.ready();
    desk.enter("hello");
    desk.terminal.press("/quit\r");
    assert_eq!(desk.terminal.exit(), 0, "{}", desk.terminal.text());
}

fn what_persist_may_use_is_shown_and_kept() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("/limits"), &["Persist may use up to 15 minutes, 24 requests or $2.00 for one question."]);
    holds(&desk.enter("/limits 30m 40 $5"), &["up to 30 minutes, 40 requests or $5.00 for one question."]);
    holds(&desk.enter("/limits 5 dollars"), &["Give a time, a number of requests or an amount"]);
    holds(
        &desk.enter("/status"),
        &["Persist off. /persist gives your next question up to 30 minutes, 40 requests or $5.00."],
    );
    // One command, and no form.
    holds(&desk.enter("/persist"), &["Persist on · 30 minutes · 40 requests · $5.00", "OpenAI API key"]);
    let done = desk.enter("think");
    holds(
        &done,
        &[
            "attempt 2 · request 2 of 40 · 29 minutes left · $",
            " of $5.00",
            "2 requests, 0 checks, 2 attempts, $",
            STATUS,
        ],
    );
    // The next question is an ordinary one again.
    let done = desk.enter("hello");
    assert!(!done.contains("attempt"), "{done}");
    let limits =
        "SELECT group_concat(max_requests || '-' || coalesce(cap, 'none') || '-' || (deadline IS NULL)) FROM run";
    let database = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
    let limits: String = database.query_row(limits, [], |row| row.get(0)).unwrap();
    assert_eq!(limits, "40-5000000000000-0,24-none-1");
    holds(&desk.enter("/usage"), &["For what nobody knows, Lemma has set $1."]);
    desk.leave();
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("/limits $off"), &["up to 30 minutes or 40 requests for one question."]);
    holds(&desk.enter("/limits default"), &["up to 15 minutes, 24 requests or $2.00 for one question."]);
    desk.leave();
}

#[cfg(feature = "chatgpt")]
fn a_plan_has_no_limit_in_dollars() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    let shown = desk.enter("/persist");
    let why = "A plan has no price for each request, so there is no limit in dollars.";
    holds(&shown, &["for up to 15 minutes or 24 requests.", why, "Persist on · 15 minutes · 24 requests · /help"]);
    assert!(!shown.contains('$'), "{shown}");
    holds(&desk.enter("/limits $1"), &["up to 15 minutes or 24 requests for one question.", why]);
    holds(&desk.enter("/status"), &["Using ChatGPT plan", "Persist on for your next question", why]);
    desk.leave();
}

fn commands_answer_while_something_is_running() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && input(request).last() == Some(&user("hold")) {
            held.hold();
        }
        model(request, reply);
    });
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    gate.reached(1);
    for (line, answer) in [
        ("/status", "Working, attempt 1, request 1 of 24"),
        ("/queue", "Nothing is queued."),
        ("/queue first", "Queued until this answer is finished: first"),
        ("second", "Queued until this answer is finished: second"),
        ("/queue", "Queued: second"),
        ("/status", "Persist off, 2 queued. GPT-6.2 Sol, High, OpenAI API key."),
        ("/persist", "Persist on for this question: request 1 of 24, 14 minutes left, $"),
        ("/limits", "Persist may use up to 15 minutes, 24 requests or $2.00"),
        ("/limits 1m", "What is running keeps its limits."),
    ] {
        desk.terminal.press(&format!("{line}\r"));
        desk.terminal.until(answer, |text| text.split_whitespace().collect::<Vec<_>>().join(" ").contains(answer));
    }
    gate.open();
    // The question is not settled, so what was queued waits. It has gained nothing from the one before it.
    desk.terminal.shows("Not sent: second");
    let database = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
    let kept = "SELECT group_concat(prompt || persist || (cap IS NOT NULL)) FROM run";
    assert_eq!(database.query_row(kept, [], |row| row.get::<_, String>(0)).unwrap(), "hold11,first00,second00");
}

fn persist_shows_who_pays() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("/persist"), &["Persist on", PAYER]);
    let done = desk.enter("think");
    holds(&done, &["attempt 2 · request 2 of 24 · 14 minutes left ·", PAYER, "2 requests", STATUS, PAYER]);
    assert_eq!(world.questions().len(), 2);
    desk.leave();
}

/// A child that starts Lemma like a shell does for `lemma > FILE` or `lemma > FILE 2> FILE`.
pub fn redirected() -> i32 {
    let mut files = std::env::args_os().skip(3).map(|path| fs::File::create(path).unwrap());
    let mut lemma = Command::new(std::env::current_exe().unwrap());
    lemma.args(["--child", "lemma"]).stdout(files.next().unwrap());
    if let Some(errors) = files.next() {
        lemma.stderr(errors);
    }
    lemma.status().unwrap().code().unwrap()
}

fn answers_can_go_to_a_file() {
    let world = World::empty(model);
    let read = |name| fs::read_to_string(world.scratch.path().join(name)).unwrap();
    // Nobody would see these questions.
    let mut blind = Desk::watching("redirected", &world, &["answers", "errors"], &[]);
    assert_eq!(blind.terminal.exit(), 2);
    assert_eq!(read("answers"), "");
    assert!(read("errors").contains("Start `lemma` in a terminal"), "{}", read("errors"));

    let mut desk = Desk::watching("redirected", &world, &["answers"], &[]);
    // Somebody still watches, so everything but the answers looks as usual.
    let opening = desk.ready();
    assert!(!opening.contains("Lemma CLI") && !opening.contains("lemma: "), "{opening}");
    holds(&opening, &[&format!("\n  {KEY}  OpenAI API key - Pay for usage through your OpenAI API account.\n")]);
    desk.enter(KEY);
    desk.enter(OTHER_KEY);
    holds(&desk.enter(""), &["  OpenAI API key\n", "  Try: "]);
    assert!(!desk.enter("hello").contains("Hello from"));
    desk.enter("again");
    desk.leave();
    assert_eq!(read("answers"), "Hello from the model.\nYou said again.\n");
}

fn without_protected_storage_nothing_is_asked_for() {
    let world = World::empty(model);
    let mut desk = Desk::with(&world, &[], &[("LOCKED_OUT", "1")]);
    desk.ready();
    for choice in ["1", "2"] {
        let answer = desk.enter(choice);
        holds(&answer, &["protected storage", "Anthropic API key · Pay for usage"]);
        assert_eq!(answer.matches("protected storage").count(), 1, "{answer}");
        assert!(!answer.contains("Paste") && !answer.contains("browser"), "{answer}");
    }
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
    holds(&desk.terminal.text(), &["protected storage"]);
    assert_eq!(world.connections(), 0);
    assert!(!world.home().join("cli/settings.json").exists());
}

#[cfg(feature = "chatgpt")]
fn a_plan_is_connected_in_a_few_steps() {
    let world = World::empty(model).without_the_web();
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &["Not connected", "1  Continue with ChatGPT", "2  OpenAI API key"]);
    let terms = desk.enter("");
    holds(&terms, &["Lemma CLI", "to OpenAI", "credits", USAGE, "/logout", "Press Enter to open your browser"]);
    // Nothing happens before the person agrees, and only Enter means yes.
    holds(&desk.enter("no"), &["Press Enter to open your browser"]);
    assert_eq!((world.connections(), world.scratch.path().join("browser").exists()), (0, false));

    let address = desk.agree(&world);
    visit(&world.issuer.authorize(&address, &Person::new("ada")));
    let models = desk.ready();
    holds(&models, &["Signed in as ada@example.com"]);
    // That is only so once a model is chosen.
    assert!(!models.contains("You're using"), "{models}");
    // In the server's order. A name that could upset the terminal gives way to the ID.
    holds(&models, &["1  GPT-6.3 Astra", "2  GPT-6.2 Sol", "3  new-thing"]);
    assert!(!models.contains("Internal"), "{models}");
    let connected = desk.enter("");
    holds(&connected, &["You're using your ChatGPT plan", &format!("GPT-6.3 Astra · Medium · {STATUS}")]);
    holds(&connected, &[&format!("Using ChatGPT plan · {USAGE}")]);
    holds(&desk.enter("hello"), &["Hello from the model."]);
    holds(&desk.enter("and now?"), &["You said and now?."]);
    let screen = desk.terminal.text();
    desk.leave();

    for secret in ["access-", "refresh-", "code=", "state="] {
        assert!(!screen.contains(secret), "{secret}: {screen}");
    }
    let questions = world.questions();
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().all(|question| question.header("authorization").starts_with("Bearer access-")));
    assert_eq!(input(&questions[1]), [user("hello"), message("Hello from the model."), user("and now?")]);
    assert!(!world.accesses().iter().any(|access| access.contains("cli/openai") && !access.starts_with("read")));

    // The next start asks nobody and explains nothing again.
    let before = world.connections();
    let mut desk = Desk::at(&world);
    let opening = desk.ready();
    holds(&opening, &["GPT-6.3 Astra · Medium", "Using ChatGPT plan", "Try: Find a counterexample and check it"]);
    assert!(!opening.contains("You're using"), "{opening}");
    assert_eq!(world.connections(), before);
}

#[cfg(feature = "chatgpt")]
fn a_sign_in_can_be_called_off() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("1");
    holds(&desk.interrupt(), &["1  Continue with ChatGPT"]);
    assert!(!world.scratch.path().join("browser").exists());

    desk.enter("1");
    let late = world.issuer.authorize(&desk.agree(&world), &Person::new("ada"));
    holds(&desk.interrupt(), &["Canceled.", "1  Continue with ChatGPT"]);
    // Nobody waits for that visit any more.
    let port = late.split(['/', ':']).nth(4).unwrap().parse::<u16>().unwrap();
    std::net::TcpListener::bind(("127.0.0.1", port)).expect("the port is free again");

    desk.enter("1");
    let back = world.issuer.authorize(&desk.agree(&world), &Person::new("ada"));
    visit(&back.replace("code=", "error=access_denied&x="));
    holds(&desk.ready(), &["you declined", "1  Continue with ChatGPT"]);

    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
    assert!(world.issuer.forms(TOKEN).is_empty());
    assert!(world.vault().list("cli").unwrap().is_empty());
    assert!(!world.home().join("cli/settings.json").exists());
}

#[cfg(feature = "chatgpt")]
fn enter_can_be_taken_back_before_the_browser_opens() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("1");
    desk.terminal.press("\r\x03");
    holds(&desk.ready(), &["1  Continue with ChatGPT"]);
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
}

#[cfg(feature = "chatgpt")]
fn without_a_browser_the_address_is_shown() {
    let world = World::empty(model);
    let mut desk = Desk::with(&world, &[], &[("NO_BROWSER", "1")]);
    desk.ready();
    desk.enter("1");
    desk.terminal.press("\r");
    let screen = desk.terminal.until("the address", |text| text.trim_end().ends_with("agent_name_hint=Lemma%20CLI"));
    holds(&screen, &["No browser opened. Open this address in a browser on this computer:"]);
    let address = screen.split_whitespace().find(|word| word.contains(AUTHORIZE)).unwrap();
    visit(&world.issuer.authorize(address, &Person::new("ada")));
    holds(&desk.ready(), &["Signed in as ada@example.com"]);
}

#[cfg(feature = "chatgpt")]
fn a_plan_needs_permission_to_be_used() {
    let world = World::empty(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("1");
    let ada = Person::new("ada");
    let without = Person { scope: SCOPES.replace(" chatgpt.tokens.use.direct", ""), ..ada.clone() };
    visit(&world.issuer.authorize(&desk.agree(&world), &without));
    let menu = desk.ready();
    holds(
        &menu,
        &[
            "permission",
            "ada@example.com · plan use is off",
            "Another ChatGPT account · Use its subscription.",
            "OpenAI API key",
        ],
    );
    assert!(!menu.contains("You're using"), "{menu}");
    desk.enter("1");
    let address = desk.agree(&world);
    assert!(address.contains("&prompt=consent"), "{address}");
    visit(&world.issuer.authorize(&address, &ada));
    holds(&desk.ready(), &["1  GPT-6.3 Astra"]);
    holds(&desk.enter(""), &["You're using your ChatGPT plan"]);
}

#[cfg(feature = "chatgpt")]
fn signing_out_and_in_again_continues_the_conversation() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let menu = desk.enter("/logout");
    holds(&menu, &["Signed out of ChatGPT.", "1  ChatGPT plan · ada@example.com · signed out"]);
    assert_eq!((world.issuer.forms(REVOKE).len(), world.issuer.sessions().len()), (1, 0));

    desk.enter("");
    visit(&world.issuer.authorize(&desk.agree(&world), &Person::new("ada")));
    let connected = desk.ready();
    holds(&connected, &["Signed in as ada@example.com", "GPT-6.3 Astra · Medium", "Using ChatGPT plan"]);
    assert!(!connected.contains("new conversation") && !connected.contains("You're using"), "{connected}");
    desk.enter("more");
    let last = world.questions().pop().unwrap();
    assert_eq!(input(&last), [user("hello"), message("Hello from the model."), user("more")]);

    // If the service cannot be asked, that is said, and the session is gone from here all the same.
    world.issuer.intercept(|request, reply| {
        let is_revocation = request.path == REVOKE;
        if is_revocation {
            reply.full(503, &[], "");
        }
        is_revocation
    });
    holds(&desk.enter("/logout"), &["has not confirmed", "ada@example.com · signed out"]);
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 0);
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &["You are signed out of ChatGPT.", "ada@example.com · signed out"]);
}

#[cfg(feature = "chatgpt")]
fn another_payer_gets_a_new_conversation() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let menu = desk.enter("/account");
    holds(&menu, &["1  ChatGPT plan · ada@example.com · in use", "2  Another ChatGPT", "3  OpenAI API key · saved"]);
    // Staying is the default.
    let connections = world.connections();
    assert!(!desk.enter("").contains("new conversation"));
    assert_eq!(world.connections(), connections);
    desk.enter("more");
    assert_eq!(input(world.questions().last().unwrap()).len(), 3);

    desk.enter("/account");
    holds(&desk.enter("3"), &["keep the saved key"]);
    holds(&desk.enter(""), &["new conversation", "GPT-6.2 Sol · High", "OpenAI API key"]);
    desk.enter("fresh");
    let last = world.questions().pop().unwrap();
    assert_eq!((last.header("authorization"), input(&last)), (&*format!("Bearer {OTHER_KEY}"), vec![user("fresh")]));
    // And back, with the model that this account had.
    holds(&desk.enter("/account"), &["3  OpenAI API key · in use"]);
    holds(&desk.enter("1"), &["new conversation", "GPT-6.3 Astra · Medium", "Using ChatGPT plan"]);
    desk.enter("again");
    let last = world.questions().pop().unwrap();
    assert!(last.header("authorization").starts_with("Bearer access-"));
    assert_eq!(input(&last), [user("again")]);
    desk.leave();
}

#[cfg(feature = "chatgpt")]
fn a_payer_that_no_longer_works_stays_the_default() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    world.forget("cli/openai");
    let mut desk = Desk::at(&world);
    // The plan is ready and comes first. Still, somebody who just presses Enter must not end up paying with it.
    holds(&desk.ready(), &["no OpenAI API key", "1  ChatGPT plan · ada@example.com", "Press Enter for 3"]);
    holds(&desk.enter(""), &["OpenAI bills", "Paste the key"]);
    assert_eq!(world.connections(), 0);
}

#[cfg(feature = "chatgpt")]
fn another_account_is_another_payer() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    desk.enter("/account");
    desk.enter("2");
    let address = desk.agree(&world);
    assert!(address.contains("client_id=dynamic_agent_client") && !address.contains("login_hint"), "{address}");
    visit(&world.issuer.authorize(&address, &Person::new("bob")));
    let models = desk.ready();
    holds(&models, &["Signed in as bob@example.com", "1  GPT-6.3 Astra"]);
    // The first account stays in use until everything about the new one is settled.
    holds(&desk.interrupt(), &["ada@example.com · in use", "2  ChatGPT plan · bob@example.com"]);
    assert!(!desk.interrupt().contains("new conversation"));
    desk.enter("more");
    assert_eq!(input(world.questions().last().unwrap()).len(), 3);
    desk.enter("/account");
    desk.enter("2");
    holds(&desk.enter("1"), &["new conversation", "Using ChatGPT plan"]);
    desk.enter("fresh");
    assert_eq!(input(world.questions().last().unwrap()), [user("fresh")]);
    // Enter keeps the account in use, also when it is not the first.
    holds(&desk.enter("/account"), &["bob@example.com · in use", "Press Enter for 2"]);
}

#[cfg(feature = "chatgpt")]
fn a_limit_pauses_the_conversation_and_keeps_it() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    for question in ["limit", "late limit"] {
        let before = world.questions().len();
        let limit = desk.enter(question);
        holds(&limit, &["Usage limit reached", USAGE, "request req_", STATUS, "Using ChatGPT plan"]);
        let row = desk.terminal.rows().iter().rposition(|row| row.contains("Usage limit reached")).unwrap();
        assert!(!desk.terminal.cell(row as u16, 2).dim(), "easy to miss");
        assert_eq!(world.questions().len(), before + 1, "{question}");
    }
    desk.enter("go on");
    let last = world.questions().pop().unwrap();
    assert!(last.header("authorization").starts_with("Bearer access-"));
    assert_eq!(input(&last)[..2], [user("hello"), message("Hello from the model.")]);
    assert!(!last.body.contains("Half an"), "{}", last.body);
    desk.leave();
}

#[cfg(feature = "chatgpt")]
fn an_interrupted_sign_out_is_finished_at_the_next_start() {
    let world = World::new(model);
    let gate = Gate::new();
    let held = gate.clone();
    world.issuer.intercept(move |request, reply| {
        let is_revocation = request.path == REVOKE;
        if is_revocation {
            held.hold();
            reply.hang_up();
        }
        is_revocation
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("/logout\r");
    gate.reached(1);
    // This ends the process at once, like a power failure.
    drop(desk);
    world.issuer.stop_intercepting();
    gate.open();
    assert_eq!(world.issuer.sessions().len(), 1);

    let opening = Desk::at(&world).ready();
    holds(&opening, &["You are signed out of ChatGPT.", "Finishing the sign-out of ada@example.com."]);
    holds(&opening, &["Signed out of ChatGPT.", "1  ChatGPT plan · ada@example.com · signed out"]);
    assert_eq!((world.issuer.forms(REVOKE).len(), world.issuer.sessions().len()), (2, 0));
    assert!(!Desk::at(&world).ready().contains("Finishing"));
}

/// A plan whose sign-in has to be renewed before the next question. The gate holds that.
#[cfg(feature = "chatgpt")]
pub fn in_need_of_a_renewal() -> (World, Arc<Gate>) {
    let world = World::empty(model);
    let account = world.sign_in(&Person { expires_in: 60, ..Person::new("ada") });
    let plan = Choice { account: Some(account), ..choice("gpt-6.3-astra", "GPT-6.3 Astra", "medium") };
    world.choose("chatgpt", |settings| settings.chatgpt = Some(plan));
    let gate = Gate::new();
    let held = gate.clone();
    world.issuer.intercept(move |request, _| {
        if request.path == TOKEN {
            held.hold();
        }
        false
    });
    (world, gate)
}

/// The old refresh token is used up. Without the new one this would be the end of the session.
#[cfg(feature = "chatgpt")]
pub fn still_works(world: &World) {
    let done = finish(&mut world.lemma(&["run", "hello"]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (0, "Hello from the model.\n"), "{}", done.stderr);
    assert_eq!(world.issuer.forms(TOKEN).iter().filter(|form| form["grant_type"] == "refresh_token").count(), 1);
}

/// OpenAI rejects every token of this account. The sign-in is not the reason, as far as anybody can tell.
#[cfg(feature = "chatgpt")]
fn a_rejection_that_lasts_is_not_blamed_on_the_sign_in() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    let first = desk.enter("unknown user");
    holds(&first, &["OpenAI did not accept this sign-in, so Lemma has renewed it. Send the message again."]);
    for _ in 0..2 {
        let refused = desk.enter("unknown user");
        holds(
            &refused,
            &[
                "OpenAI did not accept this ChatGPT account. Type /account to use",
                &format!("(HTTP 401, request {REQUEST_ID}, subscription_sharing_invalid_user)"),
            ],
        );
        assert!(!refused.contains("renewed"), "{refused}");
    }
    // The message was sent three times, but the conversation contains it once.
    let questions = world.questions();
    assert_eq!((questions.len(), input(&questions[2])), (3, vec![user("unknown user")]));
    desk.leave();
}

/// Somebody takes the permission back in the settings of ChatGPT.
#[cfg(feature = "chatgpt")]
fn a_permission_can_end_during_a_conversation() {
    let (world, _) = in_need_of_a_renewal();
    world.issuer.intercept(|request, reply| {
        let is_renewal = request.body.contains("grant_type=refresh_token");
        if is_renewal {
            reply.json(200, &json!({"access_token": "access-x", "refresh_token": "refresh-x", "scope": "openid"}));
        }
        is_renewal
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("hello"), &["has not given Lemma permission to use its plan. Type /account"]);
    // Lemma has no use for that session, so it ends it before anything else.
    let menu = desk.enter("/account");
    holds(
        &menu,
        &["Finishing the sign-out of ada@example.com.", "1  ChatGPT plan · ada@example.com · plan use is off"],
    );
    let revoked: Vec<_> = world.issuer.forms(REVOKE).iter().map(|form| form["token"].clone()).collect();
    assert_eq!((revoked, world.questions().len()), (vec!["refresh-x".to_owned()], 0));
}

#[cfg(feature = "chatgpt")]
fn closing_the_window_during_a_renewal_keeps_the_session() {
    for arguments in [&["run", "hello"][..], &[]] {
        let (world, gate) = in_need_of_a_renewal();
        let mut desk = Desk::with(&world, arguments, &[]);
        if arguments.is_empty() {
            desk.ready();
            desk.terminal.press("hello\r");
        }
        gate.reached(1);
        let opening = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            gate.open();
        });
        desk.terminal.close();
        desk.terminal.exit();
        opening.join().unwrap();
        assert_eq!(world.questions().len(), 0);
        still_works(&world);
    }
}

#[cfg(feature = "chatgpt")]
fn a_time_limit_covers_a_renewal() {
    let (world, gate) = in_need_of_a_renewal();
    let mut desk = Desk::with(&world, &["run", "--time", "1s", "hello"], &[]);
    desk.terminal.shows("Time limit reached.");
    gate.open();
    assert_eq!(desk.terminal.exit(), 1);
    assert_eq!(world.questions().len(), 0);
    still_works(&world);
}

#[cfg(feature = "chatgpt")]
fn nobody_has_to_wait_for_a_renewal() {
    let (world, gate) = in_need_of_a_renewal();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hello\r");
    gate.reached(1);
    desk.terminal.press("/quit\r");
    desk.terminal.shows("Finishing the renewal of your sign-in. Press Ctrl+C to leave without it.");
    desk.terminal.interrupt();
    assert_eq!(desk.terminal.exit(), 130);
    gate.open();
}

#[cfg(feature = "chatgpt")]
fn leaving_during_a_renewal_keeps_the_session() {
    for (role, arguments, is_quitting, status) in [
        ("lemma", &["run", "hello"][..], true, 130),
        ("lemma", &[], true, 0),
        ("lemma", &[], false, 0),
        ("piped", &[], false, 0),
    ] {
        let (world, gate) = in_need_of_a_renewal();
        let mut desk = Desk::watching(role, &world, arguments, &[]);
        if arguments.is_empty() {
            desk.ready();
            desk.terminal.press("hello\r");
        }
        gate.reached(1);
        desk.terminal.interrupt();
        desk.terminal.shows("Stopped.");
        match (arguments.is_empty(), is_quitting) {
            (false, _) => {}
            (true, true) => {
                desk.ready();
                desk.terminal.press("/quit\r");
            }
            (true, false) => {
                desk.ready();
                desk.interrupt();
                // Somebody presses this one for too long.
                desk.terminal.hold();
            }
        }
        desk.terminal.shows("Finishing the renewal");
        gate.open();
        assert_eq!(desk.terminal.exit(), status);
        assert_eq!(world.questions().len(), 0);
        still_works(&world);
    }
}
