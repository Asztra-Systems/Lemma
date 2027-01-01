//! Choosing who answers and writing while an answer comes, in a terminal that can show more than lines.

use std::time::Duration;

use super::dialogs::input;
use super::experiments::play;
use super::*;
use support::terminal::{Terminal, key};
use support::window::{DELETE, DOWN, UP, Window, enter, escape, send_now};

pub const TESTS: &[(&str, fn())] = tests![
    a_first_start_asks_below_the_header,
    a_key_that_is_typed_is_never_shown_or_kept,
    whoever_goes_back_finds_everything_as_it_was,
    another_effort_and_another_model_take_a_few_keys,
    a_key_that_is_replaced_behind_a_panel_is_not_used,
    without_a_key_nothing_is_sent,
    #[cfg(feature = "chatgpt")]
    a_plan_is_connected_below_the_conversation,
    #[cfg(feature = "chatgpt")]
    a_sign_in_is_called_off_with_one_key,
    a_paused_question_takes_what_is_written,
    what_has_no_answer_yet_can_be_read,
    a_question_without_an_answer_holds_what_was_queued,
    what_is_written_at_the_last_moment_is_neither_lost_nor_doubled,
    what_is_written_before_a_question_begins_waits_for_it_or_comes_back,
    what_is_written_while_an_answer_is_saved_follows_it_or_is_held,
    what_comes_back_together_is_in_its_order,
    an_addition_at_the_last_moment_is_neither_lost_nor_doubled,
    a_message_that_is_moved_at_the_last_moment_is_sent_once,
    a_model_cannot_do_anything_to_the_terminal,
    closing_the_window_keeps_what_was_said,
    an_answer_reads_like_a_text,
    a_key_in_the_wrong_place_is_not_remembered,
    the_console_is_left_as_somebody_had_it,
    a_key_chooses_nothing,
    a_key_before_the_panel_is_not_kept,
    a_message_with_a_key_in_it_stays,
    #[cfg(feature = "chatgpt")]
    a_small_window_says_that_there_is_more_to_read,
    what_could_not_be_saved_is_still_there,
    what_was_dropped_was_not_asked,
    a_message_that_could_not_be_moved_waits,
    words_outlive_their_command,
    what_is_being_saved_at_the_end_is_not_lost,
    a_problem_stands_out,
    a_selection_stays_with_its_message,
    a_key_for_a_message_that_has_left_is_for_nothing_else,
    what_was_taken_back_leaves_nothing,
    a_store_that_is_busy_sends_nothing_twice,
    another_attempt_says_what_the_others_have_cost,
];

pub const SIZE: (u16, u16) = (100, 30);
const QUESTION: &str = "How should Lemma get its answers?";

pub fn open(world: &World, arguments: &[&str], size: (u16, u16)) -> Window {
    open_as("lemma", world, arguments, size)
}

fn open_as(role: &str, world: &World, arguments: &[&str], size: (u16, u16)) -> Window {
    let (home, api) = (world.home(), world.server().url());
    let variables = [("LEMMA_HOME", home.to_str().unwrap()), ("API", &api)];
    let program = std::env::current_exe().unwrap();
    let arguments = [&["--child", role], arguments].concat();
    Window::over(Terminal::sized(&program, &arguments, world.scratch.path(), &variables, size))
}

/// A window with a connection, as soon as somebody can write there.
pub fn at(world: &World) -> Window {
    let mut window = open(world, &[], SIZE);
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
    window
}

/// What somebody has said in a request, in its order.
pub fn said(request: &Received) -> Vec<String> {
    let mine = input(request).into_iter().filter(|item| item["role"] == "user");
    mine.map(|item| item["content"].as_str().unwrap().to_owned()).collect()
}

pub fn choose(window: &mut Window, option: &str) {
    let is_chosen = |window: &Window| {
        let panel = window.panel().unwrap_or_default();
        panel.lines().any(|line| line.starts_with('›') && line.contains(option))
    };
    for _ in 0..12 {
        if is_chosen(window) {
            return window.agree();
        }
        window.terminal.press(DOWN);
        window.terminal.listen(Duration::from_millis(60));
    }
    panic!("no {option}:\n{}", window.terminal.text());
}

fn a_first_start_asks_below_the_header() {
    let world = World::empty(model);
    let mut window = open(&world, &[], SIZE);
    let panel = window.asks(QUESTION);
    assert_eq!(panel.contains("Continue with ChatGPT"), cfg!(feature = "chatgpt"), "{panel}");
    assert!(panel.contains("OpenAI API key") && panel.contains("Anthropic API key"), "{panel}");
    assert!(panel.contains("Pay for usage through your OpenAI API account."), "{panel}");
    assert!(window.terminal.text().contains("Not connected"), "{}", window.terminal.text());
    // It stays open for somebody who only wants to look around.
    window.terminal.press(&escape());
    window.until("a place to write", |window| window.panel().is_none() && window.place().is_some());
    window.write("hello");
    window.terminal.press(&enter());
    // Whatever was written waits below.
    window.asks(QUESTION);
    choose(&mut window, "OpenAI API key");
    window.asks("Paste the key");
    assert_eq!(world.connections(), 0);
    window.terminal.press(OTHER_KEY);
    window.asks("••••");
    window.agree();
    window.asks("Which model should answer?");
    window.agree();
    window.until("the message", |window| window.place().is_some() && window.written() == "hello");
    assert_eq!(world.questions().len(), 0);
    window.until("the header", |window| window.above().contains("GPT-6.2 Sol with medium effort · OpenAI API key"));
    window.agree();
    window.shows("Hello from the model.");
    window.leave();
    assert_eq!(world.key("cli/openai"), OTHER_KEY);
}

fn a_key_that_is_typed_is_never_shown_or_kept() {
    let world = World::empty(model);
    let mut window = open(&world, &[], SIZE);
    window.asks(QUESTION);
    choose(&mut window, "OpenAI API key");
    window.asks("Paste the key");
    // Somebody thinks better of it.
    window.terminal.press("sk-synthetic-first");
    window.asks("••••");
    window.terminal.press(&escape());
    window.asks(QUESTION);
    choose(&mut window, "OpenAI API key");
    let panel = window.asks("Paste the key");
    assert!(!panel.contains('•'), "{panel}");
    // How long it is stays a secret as well.
    window.terminal.press(&"x".repeat(200));
    let panel = window.asks("••••");
    assert_eq!(panel.matches('•').count(), 24);
    window.terminal.press(&key(85, '\x15', true));
    window.until("nothing", |window| !window.terminal.text().contains('•'));
    window.terminal.press(OTHER_KEY);
    window.asks("••••");
    window.agree();
    window.asks("Which model should answer?");
    window.agree();
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    // The arrow brings back what was written, and this was not.
    window.terminal.press(UP);
    window.terminal.listen(Duration::from_millis(100));
    assert!(window.written().starts_with("Try"), "{}", window.written());
    window.send("/status");
    window.send("/help");
    let shown = window.terminal.received();
    window.leave();
    for part in ["synthetic", "sk-", "xxx"] {
        assert!(!shown.contains(part), "{part}");
    }
    for file in ["settings.json", "conversations.db", "conversations.db-wal"] {
        let content = fs::read(world.home().join("cli").join(file)).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&content).contains("synthetic"), "{file}");
    }
}

fn whoever_goes_back_finds_everything_as_it_was() {
    let world = World::new(model);
    let mut window = at(&world);
    window.send("hello");
    window.shows("Hello from the model.");
    window.write("a draft");
    let (text, settings) = (window.above(), fs::read(world.home().join("cli/settings.json")).unwrap());
    window.interrupt();
    for (command, title) in [
        ("/login", "Choose who pays."),
        ("/account", "Choose who pays."),
        ("/model", "Which model should answer?"),
        ("/effort", "How much should the model think?"),
        ("/limits", "What may Persist use"),
    ] {
        window.write(command);
        window.terminal.press(&enter());
        window.asks(title);
        // The conversation is still there and steps back.
        let row = window.terminal.rows().iter().position(|row| row.contains("Hello from the model.")).unwrap();
        assert!(window.terminal.cell(row as u16, 0).dim(), "{command}");
        window.terminal.press(&escape());
        window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
        window.terminal.listen(Duration::from_millis(50));
        assert_eq!(window.above(), text, "{command}");
        assert!(!window.terminal.cell(row as u16, 0).dim(), "{command}");
    }
    assert!(fs::read(world.home().join("cli/settings.json")).unwrap() == settings);
    window.send("more");
    window.shows("You said more.");
    assert_eq!(said(world.questions().last().unwrap()), ["hello", "more"]);
    window.leave();
}

fn another_effort_and_another_model_take_a_few_keys() {
    let world = World::new(model);
    let mut window = at(&world);
    window.send("hello");
    window.shows("Hello from the model.");
    window.write("/effort");
    window.agree();
    let panel = window.asks("How much should the model think?");
    for effort in ["Low", "Medium", "High", "Extra High", "Max"] {
        assert!(panel.contains(effort), "{panel}");
    }
    choose(&mut window, "Max");
    window.until("Max", |window| window.place().is_some() && window.below().contains("· Max ·"));
    window.send("more");
    window.shows("You said more.");
    let last = world.questions().pop().unwrap();
    assert_eq!((&last.json()["reasoning"]["effort"], said(&last).len()), (&json!("max"), 2));
    window.write("/model");
    window.agree();
    window.asks("Another one starts a new conversation.");
    choose(&mut window, if cfg!(feature = "chatgpt") { "GPT-6.2 Sol" } else { "GPT-6.3 Astra" });
    window.shows("This is a new conversation.");
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.send("fresh");
    window.shows("You said fresh.");
    assert_eq!(said(world.questions().last().unwrap()), ["fresh"]);
    window.leave();
}

fn a_key_that_is_replaced_behind_a_panel_is_not_used() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut window = at(&world);
    window.send("hello");
    window.shows("Hello from the model.");
    let settings = fs::read(world.home().join("cli/settings.json")).unwrap();
    let first = String::from_utf8(world.vault().read("cli/openai").unwrap().unwrap().to_vec()).unwrap();
    for (command, option) in [("/effort", "Max"), ("/model", "GPT-6.3 Astra")] {
        window.write(command);
        window.agree();
        window.asks(option);
        world.save("cli/openai", NEW_KEY);
        choose(&mut window, option);
        window.shows("The saved account or key has changed in the meantime, so nothing was sent.");
        window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
        assert!(fs::read(world.home().join("cli/settings.json")).unwrap() == settings, "{command}");
        world.save("cli/openai", &first);
    }
    assert!(world.questions().iter().all(|question| !question.header("authorization").contains(NEW_KEY)));
    // Nor is it used for something that was only written before.
    world.save("cli/openai", NEW_KEY);
    window.write("more");
    window.agree();
    window.until("a reason", |window| window.terminal.text().matches("changed in the meantime").count() >= 3);
    assert_eq!(world.questions().len(), 1);
    world.save("cli/openai", &first);
    window.interrupt();
    window.leave();
}

fn without_a_key_nothing_is_sent() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut window = at(&world);
    window.write("/logout");
    window.agree();
    window
        .until("no connection", |window| window.terminal.text().contains("Not connected") || window.panel().is_some());
    if window.panel().is_some() {
        window.terminal.press(&escape());
    }
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.write("hello");
    window.agree();
    window.asks("OpenAI API key");
    window.terminal.press(&escape());
    window.until("the message", |window| window.place().is_some() && window.written() == "hello");
    assert_eq!(world.questions().len(), 0);
}

#[cfg(feature = "chatgpt")]
fn address(world: &World, window: &mut Window) -> String {
    let path = world.scratch.path().join("browser");
    window.until("the browser", |_| path.exists());
    std::thread::sleep(Duration::from_millis(50));
    let address = fs::read_to_string(&path).unwrap();
    fs::remove_file(path).unwrap();
    address
}

#[cfg(feature = "chatgpt")]
fn a_plan_is_connected_below_the_conversation() {
    let world = World::empty(model).without_the_web();
    let mut window = open(&world, &[], SIZE);
    window.asks(QUESTION);
    window.agree();
    window.asks("Manage usage: https://chatgpt.com/settings/usage");
    // Nothing happens before somebody agrees.
    assert_eq!((world.connections(), world.scratch.path().join("browser").exists()), (0, false));
    window.agree();
    let address = address(&world, &mut window);
    visit(&world.issuer.authorize(&address, &Person::new("ada")));
    let panel = window.asks("Which model should answer?");
    assert!(panel.contains("GPT-6.3 Astra") && !panel.contains("Internal"), "{panel}");
    window.agree();
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.until("the header", |window| window.above().contains("GPT-6.3 Astra with medium effort · ChatGPT plan"));
    window.until("the address", |window| window.below().contains("Manage usage: https://chatgpt.com/settings/usage"));
    window.send("hello");
    window.shows("Hello from the model.");
    let shown = window.terminal.received();
    window.leave();
    for secret in ["access-", "refresh-", "code=", "state="] {
        assert!(!shown.contains(secret), "{secret}");
    }
}

#[cfg(feature = "chatgpt")]
fn a_sign_in_is_called_off_with_one_key() {
    let world = World::new(model);
    let mut window = at(&world);
    window.send("hello");
    window.shows("Hello from the model.");
    let settings = fs::read(world.home().join("cli/settings.json")).unwrap();
    window.write("/login");
    window.agree();
    window.asks("Choose who pays.");
    choose(&mut window, "Another ChatGPT account");
    window.asks("Enter");
    window.agree();
    address(&world, &mut window);
    window.terminal.press(&escape());
    window.asks("Choose who pays.");
    window.terminal.press(&escape());
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    assert!(fs::read(world.home().join("cli/settings.json")).unwrap() == settings);
    window.send("more");
    window.shows("You said more.");
    assert_eq!(said(world.questions().last().unwrap()), ["hello", "more"]);
    window.leave();
}

/// A model that keeps the first answers back until the test lets them go.
fn holding(which: impl Fn(&str) -> bool + Send + Sync + 'static) -> (World, Arc<Gate>) {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && said(request).last().is_some_and(|text| which(text)) {
            waiting.hold();
        }
        model(request, reply);
    });
    (world, gate)
}

fn a_paused_question_takes_what_is_written() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("/persist");
    window.send("hold");
    gate.reached(1);
    window.send("/pause");
    window.shows("Pausing once this step is finished");
    // Even now it belongs to this question.
    window.write("over the rationals");
    window.terminal.press(&send_now());
    window.shows("› over the rationals");
    gate.open();
    window.shows("Type /resume to go on");
    window.send("and over the integers");
    window.shows("Added to this question. Type /resume to go on with it.");
    window.terminal.listen(Duration::from_millis(300));
    assert_eq!(world.questions().len(), 1, "something was sent although nobody has allowed it");
    window.send("/resume");
    window.shows("You said and over the integers.");
    assert_eq!(said(&world.questions()[1]), ["hold", "over the rationals", "and over the integers"]);
    window.leave();
}

fn what_has_no_answer_yet_can_be_read() {
    let count = std::sync::atomic::AtomicU32::new(0);
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && count.fetch_add(1, Ordering::SeqCst) == 1 {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut window = at(&world);
    window.send("/persist");
    window.send("first thoughts");
    window.shows("You said first thoughts.");
    gate.reached(1);
    window.shows("attempt 2");
    window.interrupt();
    window.shows("Stopped.");
    gate.open();
    window.send("/attempt");
    window.until("the attempt", |window| window.terminal.text().matches("You said first thoughts.").count() == 2);
    let text = window.terminal.text();
    assert!(text.contains("no answer") || text.contains("not an answer") || text.contains("Attempt 1"), "{text}");
    window.leave();
}

fn a_question_without_an_answer_holds_what_was_queued() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("the next one");
    window.shows("queued  the next one");
    window.interrupt();
    window.shows("Not sent: the next one");
    gate.open();
    // Another model is another conversation, and nothing goes there by itself.
    window.write("/model");
    window.agree();
    window.asks("Which model should answer?");
    choose(&mut window, if cfg!(feature = "chatgpt") { "GPT-6.2 Sol" } else { "GPT-6.3 Astra" });
    window.shows("This is a new conversation.");
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.send("/resume");
    window.terminal.listen(Duration::from_millis(500));
    assert_eq!(world.questions().len(), 1, "{}", window.terminal.text());
    window.send("fresh");
    window.shows("You said fresh.");
    assert_eq!(said(world.questions().last().unwrap()), ["fresh"]);
    window.leave();
}

/// Writes something around the moment at which an answer ends, and returns how often each of it was sent and how often
/// it came back.
fn at_the_last_moment(mut write: impl FnMut(&mut Window, &str)) -> Vec<(usize, usize)> {
    let world = World::new(|request, reply| {
        if request.path == "/v1/responses" {
            std::thread::sleep(Duration::from_millis(120));
        }
        model(request, reply);
    });
    let mut window = at(&world);
    let mut returned = Vec::new();
    for round in 0..24_u64 {
        window.send(&format!("question {round}"));
        std::thread::sleep(Duration::from_millis(round * 6));
        let text = format!("then {round}");
        write(&mut window, &text);
        // Whatever is going on ends, and then every message has its place. On a busy computer the window can still look as it did
        // before the question.
        let question = format!("question {round}");
        window.until("the end", |window| {
            let has_begun = world.questions().last().is_some_and(|last| said(last).contains(&question));
            let is_quiet = has_begun && window.place().is_some() && window.below().contains("Persist off");
            is_quiet && !window.above().contains("queued  ")
        });
        window.terminal.listen(Duration::from_millis(120));
        window.until("the end", |window| window.below().contains("Persist off"));
        returned.push(usize::from(window.written().trim() == text));
        // With nothing there, nobody could see when Windows has reported this, and it would hit the next question.
        if !window.written().trim().is_empty() {
            window.interrupt();
            window.until("nothing", |window| window.place().is_some() && window.written().trim().is_empty());
        }
        window.terminal.listen(Duration::from_millis(30));
    }
    window.send("the end");
    window.shows("You said the end.");
    let all = said(world.questions().last().unwrap());
    window.leave();
    let sent = (0..24).map(|round| all.iter().filter(|text| **text == format!("then {round}")).count());
    sent.zip(returned).collect()
}

fn what_is_written_at_the_last_moment_is_neither_lost_nor_doubled() {
    let ends = at_the_last_moment(|window, text| {
        window.terminal.press(text);
        std::thread::sleep(Duration::from_millis(12));
        window.terminal.press(&enter());
    });
    assert!(ends.iter().all(|(sent, returned)| sent + returned == 1), "{ends:?}");
}

/// The same moment with nothing left to chance: the store keeps the question from beginning, and nobody has got it yet.
fn what_is_written_before_a_question_begins_waits_for_it_or_comes_back() {
    for is_interrupted in [false, true] {
        let world = World::new(model);
        let mut window = at(&world);
        window.send("before");
        window.shows("You said before.");
        window.until("the end", |window| window.below().contains("Persist off"));
        let database = super::saved::database(&world);
        database.execute_batch("BEGIN EXCLUSIVE").unwrap();
        window.send("question");
        window.shows("› question");
        window.send("then");
        if is_interrupted {
            window.terminal.interrupt();
            // It has not become a part of anything, so it is here again before anybody can say what comes of the question.
            window.until("it again", |window| window.written() == "then");
        }
        assert_eq!(world.questions().len(), 1);
        database.execute_batch("COMMIT").unwrap();
        if is_interrupted {
            window.shows("Stopped.");
            window.until("the end", |window| window.below().contains("Persist off"));
            assert_eq!((world.questions().len(), &*window.written()), (1, "then"), "{}", window.terminal.text());
            window.terminal.press(&enter());
        }
        window.shows("You said then.");
        let all = said(world.questions().last().unwrap());
        assert_eq!(all, ["before", "question", "then"]);
        assert_eq!(world.questions().len(), if is_interrupted { 2 } else { 3 });
        window.until("nothing", |window| window.written().is_empty());
        window.leave();
    }
}

/// All of the answer is here, and the store keeps it from being finished.
fn what_is_written_while_an_answer_is_saved_follows_it_or_is_held() {
    for is_interrupted in [false, true] {
        let (world, gate) = holding(|text| text == "hold");
        let mut window = at(&world);
        window.send("hold");
        gate.reached(1);
        let database = super::saved::database(&world);
        database.execute_batch("BEGIN EXCLUSIVE").unwrap();
        gate.open();
        window.shows("You said hold.");
        window.send("then");
        window.shows("queued  then");
        if is_interrupted {
            window.terminal.interrupt();
            window.shows("Stopping");
        }
        database.execute_batch("COMMIT").unwrap();
        if is_interrupted {
            window.shows("Not sent: then");
            window.until("the end", |window| window.below().contains("Persist off"));
            assert_eq!((world.questions().len(), &*window.written()), (1, ""), "{}", window.terminal.text());
            window.send("/resume");
        }
        window.shows("You said then.");
        let asked: Vec<_> = world.questions().iter().map(|question| said(question).pop().unwrap()).collect();
        assert_eq!(asked, ["hold", "then"]);
        window.leave();
    }
}

/// Several messages can wait for a question that never begins. A command would only be a part of a message then.
fn what_comes_back_together_is_in_its_order() {
    for (texts, together) in [
        (&["one", "two", "three"][..], "one\ntwo\nthree"),
        (&["/web off", "one", "/usage", "two"], "one\ntwo"),
        (&["/web off", "/usage"], "/web off"),
    ] {
        let world = World::new(model);
        let mut window = at(&world);
        window.send("before");
        window.shows("You said before.");
        window.until("the end", |window| window.below().contains("Persist off"));
        let database = super::saved::database(&world);
        database.execute_batch("BEGIN EXCLUSIVE").unwrap();
        window.send("question");
        window.shows("› question");
        for text in texts {
            window.send(text);
        }
        window.terminal.interrupt();
        // Nothing takes any of it from here on, so it is as it stays as soon as the last of it is here.
        window.until("all of it", |window| {
            let written = window.written();
            together.lines().all(|text| written.contains(text))
        });
        database.execute_batch("COMMIT").unwrap();
        window.shows("Stopped.");
        assert_eq!((&*window.written(), world.questions().len()), (together, 1));
        window.terminal.press(&enter());
        if !together.starts_with('/') {
            window.shows("You said one");
            assert_eq!(said(world.questions().last().unwrap()), ["before", "question", together]);
        }
        window.until("nothing", |window| window.place().is_some() && window.written().trim().is_empty());
        window.leave();
    }
}

fn an_addition_at_the_last_moment_is_neither_lost_nor_doubled() {
    let ends = at_the_last_moment(|window, text| {
        window.terminal.press(text);
        std::thread::sleep(Duration::from_millis(12));
        window.terminal.press(&send_now());
    });
    assert!(ends.iter().all(|(sent, returned)| sent + returned == 1), "{ends:?}");
}

fn a_message_that_is_moved_at_the_last_moment_is_sent_once() {
    let ends = at_the_last_moment(|window, text| {
        for key in [text, &enter(), UP, &send_now()] {
            window.terminal.press(key);
            std::thread::sleep(Duration::from_millis(35));
        }
    });
    // If there was no queue any more, the arrow has brought back what was asked before, and that was sent again.
    assert!(ends.iter().all(|(sent, returned)| (1..=2).contains(&(sent + returned))), "{ends:?}");
}

fn a_model_cannot_do_anything_to_the_terminal() {
    let world = World::new(|request, reply| {
        if request.path == "/v1/responses" {
            return say(reply, "one \u{1b}[2Jtwo \u{1b}]0;title\u{7}three \u{9b}31mfour \u{202e}five \r\n six");
        }
        model(request, reply);
    });
    let mut window = at(&world);
    window.send("hello");
    window.shows("six");
    let (text, received) = (window.terminal.text(), window.terminal.received());
    assert!(text.contains("Lemma CLI") && text.contains("one") && text.contains("three"), "{text}");
    for harm in ["\u{1b}[2Jtwo", "\u{1b}]0;title", "\u{9b}", "\u{202e}"] {
        assert!(!received.contains(harm), "{harm:?}");
    }
    window.leave();
}

fn closing_the_window_keeps_what_was_said() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hello");
    window.shows("Hello from the model.");
    window.send("hold");
    gate.reached(1);
    window.send("the next one");
    window.shows("queued  the next one");
    window.terminal.close();
    window.terminal.exit();
    gate.open();
    let listed = finish(&mut world.lemma(&["history"]), b"").stdout;
    let id = listed.split_whitespace().find(|word| word.starts_with('c') && word.len() == 13).unwrap().to_owned();
    let mut window = open(&world, &["resume", &id], SIZE);
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("held"));
    window.shows("Hello from the model.");
    window.terminal.listen(Duration::from_millis(300));
    let text = window.terminal.text();
    assert!(text.contains("hold") && text.contains("the next one"), "{text}");
    assert_eq!(world.questions().len(), 2, "opening it has sent something");
    window.leave();
}

fn an_answer_reads_like_a_text() {
    let answer = "Let $f : ℝ → ℝ$ be smooth. This paragraph is long enough to need a second line in this window.\n\n\
        1. The first step has so many words that it needs a second line, too, which stands below its first word.\n\
        2. $$\\int_0^1 f(x)\\,dx = 0$$\n\n```lean\ntheorem t : 1 + 1 = 2 := by\n    rfl\n```\n\n\
        | a | b |\n|---|---|\n| ∅ | ∀x |\n\nDone. ∎";
    let world = World::new(
        move |request, reply| {
            if request.path == "/v1/responses" { say(reply, answer) } else { model(request, reply) }
        },
    );
    let mut window = open(&world, &[], (60, 40));
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
    window.send("show me");
    window.shows("Done. ∎");
    let above = window.above();
    let expected = "\
› show me

Let $f : ℝ → ℝ$ be smooth. This paragraph is long enough to
need a second line in this window.

1. The first step has so many words that it needs a second
   line, too, which stands below its first word.
2. $$\\int_0^1 f(x)\\,dx = 0$$

  lean
  theorem t : 1 + 1 = 2 := by
      rfl


┌───┬────┐
│ a │ b  │
╞═══╪════╡
│ ∅ │ ∀x │
└───┴────┘

Done. ∎
";
    assert!(above.contains(expected), "{above}");
    window.leave();
}

fn a_key_in_the_wrong_place_is_not_remembered() {
    let world = World::new(model);
    let mut window = at(&world);
    window.write("a question");
    window.interrupt();
    window.write(OTHER_KEY);
    window.interrupt();
    window.until("nothing", |window| window.written().starts_with("Try"));
    window.terminal.press(UP);
    window.until("the question", |window| window.written() == "a question");
    window.interrupt();
    window.leave();
}

fn the_console_is_left_as_somebody_had_it() {
    let world = World::new(model);
    let mut window = open_as("particular", &world, &[], SIZE);
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
    window.send("hello");
    window.shows("Hello from the model.");
    window.leave();
}

/// Somebody who thinks that the key is wanted already has not chosen anybody who pays.
fn a_key_chooses_nothing() {
    let world = World::empty(model);
    let mut window = open(&world, &[], SIZE);
    window.asks(QUESTION);
    window.terminal.press(&format!("{OTHER_KEY}3{}", enter()));
    window.asks("Nothing can be typed here.");
    let panel = window.panel().unwrap();
    assert!(panel.contains(QUESTION) && !panel.contains("sk-"), "{panel}");
    assert!(panel.lines().any(|line| line.starts_with("› 1.")), "{panel}");
    assert_eq!((world.connections(), world.scratch.path().join("browser").exists()), (0, false));
    #[cfg(feature = "chatgpt")]
    {
        window.agree();
        window.asks("Manage usage: https://chatgpt.com/settings/usage");
        window.terminal.press(&format!("{OTHER_KEY}{}", enter()));
        window.asks("Nothing can be typed here.");
        assert_eq!((world.connections(), world.scratch.path().join("browser").exists()), (0, false));
    }
    assert!(!window.terminal.received().contains("synthetic"));
}

fn a_key_before_the_panel_is_not_kept() {
    let world = World::empty(model);
    let mut window = open(&world, &[], SIZE);
    window.asks(QUESTION);
    window.terminal.press(&escape());
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.terminal.press("sk-synthetic-0123456789abcdef");
    window.until("the key", |window| window.written().contains("abcdef"));
    window.agree();
    window.asks(QUESTION);
    window.terminal.press(&escape());
    window.until("nothing", |window| window.place().is_some() && window.written().is_empty());
    assert!(!window.terminal.text().contains("synthetic"), "{}", window.terminal.text());
}

fn a_message_with_a_key_in_it_stays() {
    let world = World::empty(model);
    let mut window = open(&world, &[], SIZE);
    window.asks(QUESTION);
    window.terminal.press(&escape());
    window.until("a place to write", |window| window.place().is_some() && window.panel().is_none());
    window.write("why does sk-learn-contrib-lightning fail");
    window.terminal.press(&enter());
    window.until("a warning", |window| window.below().contains("looks like an API key"));
    assert_eq!(window.written(), "why does sk-learn-contrib-lightning fail");
}

/// Nobody should agree to something of which they cannot see the beginning.
#[cfg(feature = "chatgpt")]
fn a_small_window_says_that_there_is_more_to_read() {
    let world = World::empty(model);
    let mut window = open(&world, &[], (40, 14));
    window.agree();
    window.until("the page", |window| window.terminal.text().contains("A larger window shows more."));
    assert!(window.terminal.text().contains("Continue with ChatGPT"), "{}", window.terminal.text());
    window.terminal.press(&escape());
}

/// What could not be saved while there was a question is neither gone nor in two places.
fn what_could_not_be_saved_is_still_there() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("queued before");
    let database = super::saved::database(&world);
    let count = |sql: &str| database.query_row(sql, [], |row| row.get::<_, i64>(0));
    let queued = "SELECT count(*) FROM run WHERE status IN ('queued', 'held')";
    window.until("it is saved", |_| count(queued) == Ok(1));
    database.execute_batch("BEGIN EXCLUSIVE").unwrap();
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  queued before"));
    window.terminal.press(&send_now());
    window.shows("› queued before");
    window.write("an addition");
    window.terminal.press(&send_now());
    window.shows("› an addition");
    window.interrupt();
    window.until("the addition", |window| window.written() == "an addition");
    database.execute_batch("COMMIT").unwrap();
    gate.open();
    assert_eq!(count(queued), Ok(1), "{}", window.terminal.text());
    window.interrupt();
    // Windows reports this on a thread of its own, and whatever is typed before that would go as well.
    window.until("nothing", |window| window.place().is_some() && window.written().is_empty());
    // Before that, the command would be about the question that is just ending.
    window.shows("Type /resume to send it after all");
    window.send("/resume");
    window.shows("You said queued before.");
    let asked: Vec<_> = world.questions().iter().map(|question| said(question).pop().unwrap()).collect();
    assert_eq!(asked, ["hold", "queued before"]);
    window.leave();
}

/// Nothing is said to be in the conversation that is still in the queue.
fn a_message_that_could_not_be_moved_waits() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("queued before");
    let database = super::saved::database(&world);
    let queued =
        || database.query_row("SELECT count(*) FROM run WHERE status = 'queued'", [], |row| row.get::<_, i64>(0));
    window.until("it is saved", |_| queued() == Ok(1));
    database.execute_batch("BEGIN EXCLUSIVE").unwrap();
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  queued before"));
    window.terminal.press(&send_now());
    window.until("nothing", |window| !window.above().contains("queued  queued before"));
    window.interrupt();
    window.shows("Stopping");
    gate.open();
    window.shows("Stopped.");
    database.execute_batch("COMMIT").unwrap();
    window.shows("Not sent: queued before");
    assert!(!window.terminal.text().contains("It stays in this conversation"), "{}", window.terminal.text());
    window.leave();
}

/// A command that comes too late takes nothing with it that somebody has written.
fn words_outlive_their_command() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    let database = super::saved::database(&world);
    database.execute_batch("BEGIN EXCLUSIVE").unwrap();
    // As long as this is not saved, everything after it waits.
    window.write("first");
    window.terminal.press(&send_now());
    window.until("nothing", |window| window.written().is_empty());
    window.send("/now second");
    window.write("a draft");
    window.interrupt();
    window.until("everything", |window| {
        let written = window.written();
        ["first", "second", "a draft"].iter().all(|text| written.matches(text).count() == 1)
    });
    database.execute_batch("COMMIT").unwrap();
    gate.open();
    window.interrupt();
    window.leave();
}

/// Something can be on its way into the store at the moment at which nobody waits for it any more.
fn what_is_being_saved_at_the_end_is_not_lost() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    let database = super::saved::database(&world);
    database.execute_batch("BEGIN EXCLUSIVE").unwrap();
    window.write("first");
    window.terminal.press(&send_now());
    window.shows("it is not saved yet");
    window.send("second");
    window.shows("queued  second");
    window.terminal.listen(Duration::from_millis(500));
    window.interrupt();
    window.until("the first", |window| window.written().contains("first"));
    database.execute_batch("COMMIT").unwrap();
    gate.open();
    window.until("the second", |window| window.written().contains("second"));
    assert_eq!(window.written().matches("first").count(), 1, "{}", window.written());
    assert_eq!(window.terminal.text().matches("Lemma keeps trying").count(), 1, "{}", window.terminal.text());
    let saved: i64 = database.query_row("SELECT count(*) FROM amendment", [], |row| row.get(0)).unwrap();
    assert_eq!(saved, 0);
    window.interrupt();
    window.leave();
}

/// Nobody has asked what was dropped before it was sent.
fn what_was_dropped_was_not_asked() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("drop this");
    window.shows("queued  drop this");
    window.interrupt();
    window.shows("Not sent: drop this");
    gate.open();
    window.send("/stop");
    window.shows("Dropped: drop this");
    let database = super::saved::database(&world);
    let rows: i64 = database.query_row("SELECT count(*) FROM run", [], |row| row.get(0)).unwrap();
    assert_eq!(rows, 1);
    window.leave();
}

fn a_problem_stands_out() {
    let world = World::new(|request, reply| {
        if request.path != "/v1/responses" {
            return model(request, reply);
        }
        reply.json(401, &json!({"error": {"code": "invalid_api_key", "message": "SECRET"}}));
    });
    let mut window = at(&world);
    window.send("hello");
    window.until("a mark", |window| window.above().lines().any(|line| line.starts_with("  ! ")));
    assert!(!window.terminal.text().contains("SECRET"));
    window.leave();
}

fn a_selection_stays_with_its_message() {
    let (world, gate) = holding(|text| matches!(text, "first" | "second"));
    let mut window = at(&world);
    window.send("first");
    gate.reached(1);
    ["second", "third", "fourth"].iter().for_each(|text| window.send(text));
    window.terminal.press(UP);
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  third"));
    gate.open();
    window.until("the next question", |window| !window.above().contains("queued  second"));
    assert!(window.above().contains("› queued  third"), "{}", window.above());
    gate.open();
    window.until("the end", |window| window.terminal.text().contains("You said fourth."));
    let asked: Vec<_> = world.questions().iter().map(|question| said(question).pop().unwrap()).collect();
    assert_eq!(asked, ["first", "second", "third", "fourth"]);
    window.leave();
}

fn a_key_for_a_message_that_has_left_is_for_nothing_else() {
    let (world, gate) = holding(|text| text == "first");
    let mut window = at(&world);
    window.send("first");
    gate.reached(1);
    window.send("second");
    window.write("half a tho");
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  second"));
    gate.open();
    window.until("an empty queue", |window| !window.above().contains("queued"));
    window.terminal.press(&enter());
    window.shows("You said second.");
    window.terminal.listen(Duration::from_millis(200));
    assert_eq!((window.written().as_str(), world.questions().len()), ("half a tho", 2));
    window.interrupt();
    window.leave();
}

fn what_was_taken_back_leaves_nothing() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("a mistake");
    window.send("a thought");
    window.terminal.press(UP);
    window.terminal.press(&send_now());
    window.shows("› a thought");
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  a mistake"));
    window.terminal.press(DELETE);
    window.until("an empty queue", |window| !window.above().contains("queued"));
    gate.open();
    window.shows("You said a thought.");
    window.send("/usage");
    window.shows("Last question: 2 requests");
    assert!(!window.terminal.text().contains("questions:"), "{}", window.terminal.text());
    window.leave();
    let count = "SELECT count(*), sum(prompt = 'hold') FROM run";
    let read = |row: &rusqlite::Row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
    assert_eq!(super::saved::database(&world).query_row(count, [], read), Ok((1, 1)));
}

fn a_store_that_is_busy_sends_nothing_twice() {
    let (world, gate) = holding(|text| text == "hold");
    let mut window = at(&world);
    window.send("hold");
    gate.reached(1);
    window.send("one");
    window.send("two");
    let database = super::saved::database(&world);
    let queued =
        || database.query_row("SELECT count(*) FROM run WHERE status = 'queued'", [], |row| row.get::<_, i64>(0));
    window.until("both", |_| queued() == Ok(2));
    database.execute_batch("BEGIN EXCLUSIVE").unwrap();
    window.interrupt();
    window.shows("Not sent: two");
    database.execute_batch("COMMIT").unwrap();
    gate.open();
    // What may be saved does not come back here, or it would be sent from both places.
    assert!(!window.written().contains("one") && !window.written().contains("two"), "{}", window.written());
    // Only then is this about what waits, and no longer about the question that has ended.
    window.shows("/resume sends what was held");
    window.send("/resume");
    window.shows("You said two.");
    let asked: Vec<_> = world.questions().iter().map(|question| said(question).pop().unwrap()).collect();
    assert_eq!(asked, ["hold", "one", "two"]);
    window.leave();
}

/// What is set aside for the request that comes next is not spent.
fn another_attempt_says_what_the_others_have_cost() {
    let world = play(|dialect, _, reply| {
        dialect.play(reply, &Turn { text: &["Still at it."], tokens: (100, 10), ..Turn::default() });
    });
    world.choose("api_key", |_| {});
    let mut window = at(&world);
    window.send("/persist");
    window.until("Persist", |window| window.below().contains("Persist on"));
    window.send("Is 101 prime?");
    window.until("another attempt", |window| {
        let text = window.terminal.text().split_whitespace().collect::<Vec<_>>().join(" ");
        text.contains("attempt 2 · request 2 of 24 · 14 minutes left · $0.0004 of $2.00")
    });
    window.until("the end", |window| window.below().contains("commands"));
    window.leave();
}
