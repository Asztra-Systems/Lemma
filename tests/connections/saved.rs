//! Conversations that outlive their window, as a person at a terminal sees them.

use super::dialogs::{Desk, holds, input, user};
use super::*;
use rusqlite::Connection;

pub const TESTS: &[(&str, fn())] = tests![
    a_conversation_goes_on_in_another_window,
    a_question_that_may_have_been_sent_is_never_sent_again,
    a_replaced_key_opens_nothing,
    #[cfg(feature = "chatgpt")]
    an_account_keeps_its_conversations_and_nobody_elses,
    #[cfg(feature = "chatgpt")]
    a_plan_without_anything_left_pauses_and_nobody_else_pays,
    a_window_has_its_conversation_for_itself,
    a_pause_outlives_the_window,
    a_paused_question_can_still_change,
    what_the_provider_refused_can_still_change,
    #[cfg(feature = "chatgpt")]
    a_plan_that_cannot_be_checked_can_wait,
    a_change_that_came_too_late_for_a_run_is_kept,
    a_stop_that_came_too_late_for_a_pause_is_kept,
    a_stop_that_could_not_be_saved_is_still_the_end,
    a_stop_during_a_failing_pause_is_the_end,
    an_end_that_could_not_be_read_is_read_later,
    what_was_queued_goes_out_once,
    an_addition_belongs_to_the_question,
    a_window_without_its_key_leaves_the_conversation_alone,
    what_cannot_be_kept_is_not_confirmed,
    a_conversation_is_deleted_and_nothing_else,
    whoever_updates_hears_where_everything_is_kept_as_it_was,
    without_a_place_to_save_nothing_is_sent,
    the_store_has_no_secrets,
];

/// What a shell gets to see, and the exit code.
fn shell(world: &World, arguments: &[&str]) -> (String, i32) {
    let done = finish(&mut world.lemma(arguments), b"");
    let code = done.code();
    (done.stdout + &done.stderr, code)
}

/// The IDs of the saved conversations, the latest first.
fn ids(world: &World) -> Vec<String> {
    let (list, code) = shell(world, &["history"]);
    assert_eq!(code, 0, "{list}");
    let is_id = |word: &&str| word.len() == 13 && word.starts_with('c');
    list.lines().filter_map(|line| line.split_whitespace().next()).filter(is_id).map(str::to_owned).collect()
}

fn resume(world: &World, id: &str) -> Desk {
    Desk::with(world, &["resume", id], &[])
}

/// Makes a new file as version 5 of it was.
pub const LIKE_5: &str = "DROP TABLE picture; ALTER TABLE run DROP COLUMN unlimited; DROP TRIGGER helper_ends; DROP TABLE objection; DROP TABLE helper; DROP TRIGGER unsearched; \
    ALTER TABLE dispatch DROP COLUMN web; ALTER TABLE dispatch DROP COLUMN looked; \
    ALTER TABLE conversation DROP COLUMN sealed; PRAGMA user_version = 5";

pub fn database(world: &World) -> Connection {
    Connection::open(world.home().join("cli/conversations.db")).unwrap()
}

fn assistant(text: &str) -> Value {
    message(text)
}

fn a_conversation_goes_on_in_another_window() {
    let world = World::new(model);
    assert_eq!(shell(&world, &["history"]), ("There are no saved conversations.\n".into(), 0));
    let mut desk = Desk::at(&world);
    desk.ready();
    assert!(!world.home().join("cli/conversations.db").exists(), "a window without a question has saved something");
    desk.enter("hello");
    desk.enter("Let t be the class of x modulo x².");
    desk.leave();
    assert!(!world.home().join("cli/conversations.db-wal").exists(), "the window has not closed its store");

    let (before, requests) = (world.connections(), world.server().received().len());
    let [id] = ids(&world).try_into().unwrap();
    let (printed, code) = shell(&world, &["history", &id]);
    let expected = "> hello\n\nHello from the model.\n\n> Let t be the class of x modulo x².\n\n\
        You said Let t be the class of x modulo x²..\n";
    assert_eq!((printed.as_str(), code), (expected, 0));
    let mut desk = resume(&world, &id);
    let opened = desk.ready();
    holds(&opened, &["hello", "Hello from the model.", "You said Let t be", "Persist off · /help"]);
    // Looking is free.
    assert_eq!((world.connections(), world.server().received().len()), (before, requests));

    desk.enter("What is t²?");
    let questions = world.questions();
    assert_eq!(questions.len(), 3);
    let expected = [
        user("hello"),
        assistant("Hello from the model."),
        user("Let t be the class of x modulo x²."),
        assistant("You said Let t be the class of x modulo x².."),
        user("What is t²?"),
    ];
    assert_eq!(input(&questions[2]), expected);
    holds(&desk.enter("/usage"), &["Last question: 1 request, 0 checks, 1 attempt", "All 3 questions: 3 requests"]);
    desk.leave();
    assert_eq!(ids(&world), [id]);

    // One answer for a script leaves nothing behind.
    assert_eq!(finish(&mut world.lemma(&["run", "hello"]), b"").stdout, "Hello from the model.\n");
    assert_eq!(ids(&world).len(), 1);
    let refused = shell(&world, &["resume", "c0123456789ab"]);
    assert_eq!((refused.0.contains("no such conversation"), refused.1), (true, 1), "{refused:?}");
}

/// Going on is another request, and only somebody who asks for it gets it.
fn a_question_that_may_have_been_sent_is_never_sent_again() {
    let (gate, held) = (Gate::new(), Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let (waiting, holding) = (gate.clone(), held.clone());
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && holding.load(Ordering::SeqCst) {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hello\r");
    gate.reached(1);
    // Somebody ends the process while its request is on the way.
    drop(desk);
    held.store(false, Ordering::SeqCst);
    gate.open();
    let [id] = ids(&world).try_into().unwrap();
    let mut desk = resume(&world, &id);
    holds(&desk.ready(), &["hello", "Nobody knows whether it was answered", "it is not sent again"]);
    let usage = desk.enter("/usage");
    holds(&usage, &["1 request, 0 checks, 1 attempt", "because nobody knows: the tokens of 1 request."]);
    assert_eq!(world.questions().len(), 1);
    // Something else can still be asked, and the model learns what happened.
    desk.enter("more");
    let last = input(&world.questions()[1]);
    assert_eq!((world.questions().len(), &last[0], last.last().unwrap()), (2, &user("hello"), &user("more")));
    assert_eq!(last.len(), 3, "{last:?}");
    holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
    desk.leave();
    let (refused, code) = shell(&world, &["delete", &id]);
    assert!(code == 1 && refused.contains("--anyway"), "{refused}");
    let (deleted, code) = shell(&world, &["delete", &id, "--anyway"]);
    assert!(code == 0 && deleted.contains("1 request without a known end stays on record"), "{deleted}");
    assert_eq!(ids(&world).len(), 0);
    let (list, _) = shell(&world, &["history"]);
    assert!(list.contains("Deleted conversations had 1 request without a known end."), "{list}");
}

fn a_replaced_key_opens_nothing() {
    let world = World::new(model);
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("a private question");
    desk.leave();
    let [id] = ids(&world).try_into().unwrap();
    let first = world.vault().read("cli/openai").unwrap().unwrap();
    let key = |id: &str, key: &str| json!({"id": id, "key": key}).to_string();
    let requests = world.questions().len();
    // Another key in the same place, the same key after it was deleted, one from an earlier version, and none.
    let records = [Some(key("another", NEW_KEY)), Some(key("another", OTHER_KEY)), Some(OTHER_KEY.into()), None];
    for record in records {
        match &record {
            Some(record) => world.save("cli/openai", record),
            None => world.forget("cli/openai"),
        }
        for arguments in [&["history"][..], &["history", &id], &["resume", &id]] {
            let (output, code) = shell(&world, arguments);
            assert!(output.contains("belongs to an account or key that is not connected"), "{record:?}: {output}");
            assert!(!output.contains("private") && !output.contains("GPT"), "{record:?}: {output}");
            assert_eq!(code, i32::from(arguments.len() > 1));
        }
    }
    // It was only closed, and nobody has to have the key to delete it.
    support::vault::save(&world.vault(), "cli/openai", &first);
    assert_eq!(shell(&world, &["history", &id]).1, 0);
    world.forget("cli/openai");
    let (output, code) = shell(&world, &["delete", &id]);
    assert!(code == 1 && output.contains("not connected") && output.contains("--anyway"), "{output}");
    assert_eq!(shell(&world, &["delete", &id, "--anyway"]).1, 0);
    assert_eq!(world.questions().len(), requests);
}

#[cfg(feature = "chatgpt")]
fn an_account_keeps_its_conversations_and_nobody_elses() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("for ada");
    desk.leave();
    let [id] = ids(&world).try_into().unwrap();
    // The session is renewed with other tokens, and the conversation stays.
    let account = settings::load(&world.home()).chatgpt.unwrap().account.unwrap();
    let name = format!("cli/{account}");
    let mut record: Value = serde_json::from_slice(&world.vault().read(&name).unwrap().unwrap()).unwrap();
    *record.pointer_mut("/standing/signed_in/expires_at").unwrap() = 0.into();
    world.save(&name, &record.to_string());
    let mut desk = resume(&world, &id);
    holds(&desk.ready(), &["for ada", "Using ChatGPT plan"]);
    assert_eq!(world.server().requests(TOKEN).len(), 1, "looking at it has renewed the session");
    desk.enter("more");
    assert_eq!((world.server().requests(TOKEN).len(), input(world.questions().last().unwrap()).len()), (2, 3));
    desk.leave();

    // Somebody else is signed in, and the key is still there. Neither of them is Ada.
    world.sign_in(&Person::new("bob"));
    world.forget(&name);
    let (output, code) = shell(&world, &["resume", &id]);
    assert!(code == 1 && output.contains("not connected") && !output.contains("ada"), "{output}");
    let questions = world.questions().len();
    let (output, _) = shell(&world, &["history"]);
    assert!(!output.contains("for ada"), "{output}");
    assert_eq!(world.questions().len(), questions);
}

#[cfg(feature = "chatgpt")]
fn a_plan_without_anything_left_pauses_and_nobody_else_pays() {
    let world = World::new(model);
    // There would be a key, and nobody has chosen it for this.
    world.save("cli/openai", OTHER_KEY);
    let mut desk = Desk::at(&world);
    holds(&desk.ready(), &["Using ChatGPT plan"]);
    desk.enter("limit");
    desk.leave();
    let [id] = ids(&world).try_into().unwrap();
    let sql = "SELECT count(*) FROM run WHERE status = 'paused' AND code = 'subscription_sharing_usage_limit_exceeded'";
    let paused = || database(&world).query_row(sql, [], |row| row.get::<_, i64>(0));
    assert_eq!((world.questions().len(), paused()), (1, Ok(1)));
    let mut desk = resume(&world, &id);
    holds(&desk.ready(), &["limit", "Using ChatGPT plan"]);
    assert_eq!(world.questions().len(), 1, "looking at it has asked again");
    desk.enter("/resume");
    assert_eq!((world.questions().len(), paused()), (2, Ok(1)));
    let paid = |question: &support::server::Received| question.header("authorization").contains(OTHER_KEY);
    assert!(!world.questions().iter().any(paid));
    desk.leave();
}

fn a_window_has_its_conversation_for_itself() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    let [id] = ids(&world).try_into().unwrap();
    for arguments in [["resume", &id], ["delete", &id]] {
        let (output, code) = shell(&world, &arguments);
        assert!(code == 1 && output.contains("Another Lemma window has this conversation open."), "{output}");
    }
    // Reading it takes nothing away.
    assert_eq!(shell(&world, &["history", &id]).1, 0);
    // Once the window has moved on, the conversation is free.
    desk.enter("/model");
    holds(&desk.enter("2"), &["This is a new conversation."]);
    let mut other = resume(&world, &id);
    other.ready();
    other.enter("more");
    assert_eq!(input(world.questions().last().unwrap()).len(), 3);
    other.leave();
    desk.leave();
}

fn a_pause_outlives_the_window() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && input(request).last() == Some(&user("hold")) {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.terminal.press("hold\r");
    gate.reached(1);
    desk.terminal.press("/pause\r");
    desk.terminal.shows("Pausing.");
    gate.open();
    // The answer still comes, and the next attempt does not.
    holds(&desk.ready(), &["You said hold.", "Paused. Type /resume to go on or /stop to end this question."]);
    drop(desk);

    let [id] = ids(&world).try_into().unwrap();
    let mut desk = resume(&world, &id);
    holds(&desk.ready(), &["You said hold.", "Paused. Type /resume"]);
    assert_eq!(world.questions().len(), 1);
    // It goes on with the second attempt, and that says the same.
    holds(&desk.enter("/resume"), &["attempt 2", "another attempt would not have added anything new"]);
    assert_eq!(world.questions().len(), 2);
    let deadlines = "SELECT count(*) FROM run WHERE deadline = created + 900000 AND status = 'finished'";
    assert_eq!(database(&world).query_row(deadlines, [], |row| row.get::<_, i64>(0)), Ok(1));
    holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
    desk.leave();
}

fn a_paused_question_can_still_change() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && input(request).last() == Some(&user("hold")) {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("/now over the rationals"), &["Nothing is running."]);
    desk.enter("/persist");
    desk.terminal.press("hold\r");
    gate.reached(1);
    desk.terminal.press("/pause\r");
    desk.terminal.shows("Pausing.");
    gate.open();
    desk.ready();
    holds(&desk.enter("/now"), &["Type /now and what you want to add."]);
    // Whatever is typed is about this question, and sends nothing yet.
    holds(&desk.enter("over the rationals"), &["Added to this question. Type /resume to go on with it."]);
    holds(&desk.enter("/persist off"), &["Persist off for the question that is paused."]);
    assert_eq!(world.questions().len(), 1);
    let answered = desk.enter("/resume");
    holds(&answered, &["You said over the rationals.", "Persist off · /help"]);
    assert!(!answered.contains("attempt 2"), "{answered}");
    let last = input(world.questions().last().unwrap());
    assert_eq!((world.questions().len(), last.last()), (2, Some(&user("over the rationals"))));
    holds(
        &desk.enter("/usage"),
        &[
            "Last question: 2 requests, 0 checks, 1 attempt",
            if cfg!(feature = "chatgpt") { "\n  Using ChatGPT plan\n" } else { "\n  OpenAI API key\n" },
        ],
    );
    desk.leave();
}

fn what_the_provider_refused_can_still_change() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    holds(&desk.enter("limit"), &["Type /resume to go on with this question."]);
    holds(&desk.enter("/persist off"), &["Persist off for the question that is paused."]);
    holds(&desk.enter("/now over the rationals"), &["Added to this question. Type /resume to go on with it."]);
    assert_eq!(world.questions().len(), 1);
    let answered = desk.enter("/resume");
    holds(&answered, &["You said over the rationals."]);
    assert!(!answered.contains("attempt 2"), "{answered}");
    assert_eq!(world.questions().len(), 2);
    desk.leave();
}

/// If ChatGPT cannot check a plan, no model has seen the question. It waits, and it goes on once with the same plan.
#[cfg(feature = "chatgpt")]
fn a_plan_that_cannot_be_checked_can_wait() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(
        &desk.enter("unchecked"),
        &["ChatGPT could not check your plan.", "Type /resume to go on with this question."],
    );
    assert_eq!(world.questions().len(), 1, "asked again without being told to");
    desk.enter("/resume");
    let questions = world.questions();
    assert_eq!(questions.len(), 2);
    assert!(questions.iter().all(|question| question.header("authorization").starts_with("Bearer access-")));
    assert_eq!(questions[0].body, questions[1].body);
    desk.leave();
}

/// The run can be paused already when somebody still sees it going on.
fn a_change_that_came_too_late_for_a_run_is_kept() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.terminal.press("hold\r");
    gate.reached(1);
    let late = "CREATE TRIGGER late AFTER UPDATE OF status ON run WHEN new.status = 'paused' \
        BEGIN UPDATE run SET persist = 1 WHERE key = new.key; END";
    database(&world).execute_batch(late).unwrap();
    // An addition needs another request, so there is something to pause.
    desk.terminal.press("/now more\r");
    desk.terminal.shows("Added");
    desk.terminal.press("/persist off\r");
    desk.terminal.shows("Persist off.");
    desk.terminal.press("/pause\r");
    desk.terminal.shows("Pausing.");
    gate.open();
    holds(&desk.ready(), &["Persist off for the question that is paused."]);
    let persist = database(&world).query_row("SELECT status || persist FROM run", [], |row| row.get::<_, String>(0));
    assert_eq!(persist.as_deref(), Ok("paused0"));
    desk.leave();
}

/// Nobody who has stopped a question finds it waiting again, whoever was faster.
fn a_stop_that_came_too_late_for_a_pause_is_kept() {
    // In the second case nothing could be saved at all while it was still going on.
    let faster = "CREATE TRIGGER late AFTER UPDATE OF status ON run WHEN old.status = 'active' AND new.status = 'finished' \
        BEGIN UPDATE run SET status = 'paused', reason = 'paused' WHERE key = new.key; END";
    let busy = "CREATE TRIGGER late BEFORE UPDATE OF status, stopping ON run \
        WHEN old.status = 'active' AND (new.status = 'finished' OR new.stopping) \
        AND NOT EXISTS (SELECT 1 FROM dispatch WHERE state = 'unknown') \
        BEGIN SELECT RAISE(ABORT, 'busy'); END";
    stopped_too_late(faster, "finishedstopped");
    stopped_too_late(busy, "finishedstopped");
}

fn stopped_too_late(late: &str, expected: &str) {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    gate.reached(1);
    database(&world).execute_batch(late).unwrap();
    desk.terminal.press("/stop\r");
    let shown = desk.ready();
    gate.open();
    assert!(shown.contains("Stopped.") && !shown.contains("/resume"), "{shown}");
    assert!(!shown.contains("could not be saved"), "it was saved in the end: {shown}");
    let status = database(&world).query_row("SELECT status || reason FROM run", [], |row| row.get::<_, String>(0));
    assert_eq!(status.as_deref(), Ok(expected));
    holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
    desk.leave();
}

/// Saving a pause takes long and fails in the end. Somebody stops the question while that goes on.
fn a_stop_during_a_failing_pause_is_the_end() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    gate.reached(1);
    // Counting the pairs takes the store a few seconds.
    let slow = "CREATE TABLE slow (n INTEGER); \
        WITH RECURSIVE n (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM n WHERE n < 6000) INSERT INTO slow SELECT n FROM n; \
        CREATE TRIGGER slow BEFORE UPDATE OF status ON run WHEN new.status = 'paused' AND \
        (SELECT count(*) FROM slow one, slow two WHERE one.n + two.n > 0) > 0 BEGIN SELECT RAISE(ABORT, 'busy'); END";
    database(&world).execute_batch(slow).unwrap();
    // An addition needs another request, so there is something to pause.
    desk.terminal.press("/now more\r");
    desk.terminal.shows("Added");
    desk.terminal.press("/pause\r");
    desk.terminal.shows("Pausing.");
    gate.open();
    // Once the reply is in there, the pause is next.
    let answered = "SELECT count(*) FROM dispatch WHERE state = 'answered'";
    let is_answered = || database(&world).query_row(answered, [], |row| row.get::<_, i64>(0)).unwrap() == 1;
    while !is_answered() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    desk.terminal.press("/stop\r");
    let shown = desk.ready();
    assert!(shown.contains("Stopped.") && !shown.contains("/resume"), "{shown}");
    let status = database(&world).query_row("SELECT status || reason FROM run", [], |row| row.get::<_, String>(0));
    assert_eq!(status.as_deref(), Ok("finishedstopped"));
    holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
    assert_eq!(world.questions().len(), 1);
    desk.leave();
}

/// The question is saved as paused, and nothing can change that for as long as somebody still sees it going on.
fn a_stop_that_could_not_be_saved_is_still_the_end() {
    for in_the_same_window in [true, false] {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = World::new(move |request, reply| {
            if request.path == "/v1/responses" {
                waiting.hold();
            }
            model(request, reply);
        });
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.terminal.press("hold\r");
        gate.reached(1);
        let busy = "CREATE TRIGGER late AFTER UPDATE OF status ON run WHEN old.status = 'active' \
            AND new.status = 'finished' BEGIN UPDATE run SET status = 'paused' WHERE key = new.key; END; \
            CREATE TRIGGER busy BEFORE UPDATE OF status ON run WHEN old.status = 'paused' \
            BEGIN SELECT RAISE(ABORT, 'busy'); END";
        database(&world).execute_batch(busy).unwrap();
        desk.terminal.press("/stop\r");
        let shown = desk.ready();
        gate.open();
        assert!(shown.contains("Stopped.") && !shown.contains("/resume"), "{shown}");
        holds(&shown, &["The end of this answer could not be saved."]);
        // As long as that is so, nothing goes on here.
        holds(&desk.enter("/resume"), &["Lemma cannot save conversations in its folder."]);
        if !in_the_same_window {
            drop(desk);
            let [id] = ids(&world).try_into().unwrap();
            database(&world).execute_batch("DROP TRIGGER late; DROP TRIGGER busy").unwrap();
            desk = resume(&world, &id);
            desk.ready();
        } else {
            database(&world).execute_batch("DROP TRIGGER late; DROP TRIGGER busy").unwrap();
        }
        holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
        let status = database(&world).query_row("SELECT status || reason FROM run", [], |row| row.get::<_, String>(0));
        assert_eq!(status.as_deref(), Ok("finishedstopped"));
        assert_eq!(world.questions().len(), 1);
        desk.leave();
    }
}

/// Ending a question adds to the history. A window that could not read that afterwards must not go on without it.
fn an_end_that_could_not_be_read_is_read_later() {
    let ask = |ending: &str, is_damaged: bool| {
        let world = World::new(model);
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("limit");
        desk.enter("/now over the rationals");
        if is_damaged {
            let damage = "CREATE TRIGGER damage AFTER UPDATE OF status ON run WHEN new.status = 'finished' \
                BEGIN UPDATE conversation SET open = 'damaged'; END";
            database(&world).execute_batch(damage).unwrap();
            holds(&desk.enter(ending), &["The saved conversations cannot be read."]);
            let ended = database(&world).query_row("SELECT status FROM run", [], |row| row.get::<_, String>(0));
            assert_eq!((ended.as_deref(), world.questions().len()), (Ok("finished"), 1));
            database(&world).execute_batch("DROP TRIGGER damage; UPDATE conversation SET open = '[]'").unwrap();
        } else if ending == "/stop" {
            desk.enter(ending);
        }
        desk.enter("more");
        desk.leave();
        let questions = world.questions();
        assert_eq!(questions.len(), 2);
        input(&questions[1])
    };
    // Asking something else ends a question like that as well.
    for ending in ["/stop", "more"] {
        let expected = ask(ending, false);
        assert!(expected.contains(&user("over the rationals")), "{expected:?}");
        assert_eq!(ask(ending, true), expected, "{ending}");
    }
}

fn what_was_queued_goes_out_once() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && input(request).last() == Some(&user("hold")) {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.terminal.press("hold\r");
    gate.reached(1);
    for next in ["first", "second"] {
        desk.terminal.press(&format!("{next}\r"));
        desk.terminal.shows(&format!("Queued until this answer is finished: {next}"));
    }
    // The process dies with everything that was still to do.
    let queued = || {
        let sql =
            "SELECT group_concat(prompt || persist) FROM (SELECT * FROM run WHERE status = 'queued' ORDER BY key)";
        database(&world).query_row(sql, [], |row| row.get::<_, Option<String>>(0)).unwrap()
    };
    let start = std::time::Instant::now();
    while queued().as_deref() != Some("first0,second0") {
        assert!(start.elapsed() < support::PATIENCE, "{:?}", queued());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(desk);
    gate.open();
    let [id] = ids(&world).try_into().unwrap();
    // These could still go out, so they do not disappear just like that.
    let (output, code) = shell(&world, &["delete", &id]);
    assert!(code == 1 && output.contains("--anyway"), "{output}");
    let mut desk = resume(&world, &id);
    holds(&desk.ready(), &["Not sent: first", "Not sent: second"]);
    assert_eq!(world.questions().len(), 1);
    // Persist means the next one that goes out, with all the limits that it has.
    desk.enter("/persist");
    holds(&desk.enter("/resume"), &["You said first.", "attempt 2", "Not sent: second"]);
    // A window that could not begin has left this behind. What counts is what this one says.
    database(&world).execute("UPDATE run SET persist = 1 WHERE prompt = 'second'", []).unwrap();
    holds(&desk.enter("/resume"), &["You said second."]);
    let persist = "SELECT persist FROM run WHERE prompt = 'second'";
    assert_eq!(database(&world).query_row(persist, [], |row| row.get(0)), Ok(0));
    let sql = "SELECT group_concat(persist || (deadline = seen + 900000 OR deadline - created >= 900000)) FROM \
        (SELECT * FROM run WHERE prompt = 'first')";
    let limited = database(&world).query_row(sql, [], |row| row.get::<_, Option<String>>(0)).unwrap();
    assert_eq!(limited.as_deref(), Some("11"));
    holds(&desk.enter("/resume"), &["There is nothing to go on with."]);
    let asked: Vec<_> = world.questions().iter().filter_map(|request| input(request).pop()).collect();
    assert_eq!((&asked[..2], asked.last()), (&["hold", "first"].map(user)[..], Some(&user("second"))));
    desk.leave();
}

fn an_addition_belongs_to_the_question() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" && input(request).last() == Some(&user("hold")) {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    gate.reached(1);
    desk.terminal.press("/now only over the rationals\r");
    desk.terminal.shows("Added to this question.");
    gate.open();
    // The first answer does not know about it, so it does not settle the question.
    let answered = desk.ready();
    holds(&answered, &["You said hold.", "You said only over the rationals."]);
    let last = input(world.questions().last().unwrap());
    assert_eq!((world.questions().len(), last.last()), (2, Some(&user("only over the rationals"))));
    holds(&desk.enter("/now too late"), &["Nothing is running."]);
    let amended = "SELECT amendments, (SELECT dispatch FROM amendment) FROM run";
    let amended = database(&world).query_row(amended, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(amended, Ok((1, 2)));
    desk.leave();
}

fn a_window_without_its_key_leaves_the_conversation_alone() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            waiting.hold();
        }
        model(request, reply);
    });
    world.choose("api_key", |_| {});
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.terminal.press("hold\r");
    gate.reached(1);
    desk.terminal.press("/pause\r");
    desk.terminal.shows("Pausing.");
    gate.open();
    desk.ready();
    world.save("cli/openai", &json!({"id": "another", "key": NEW_KEY}).to_string());
    let content = || {
        let sql = "SELECT status || persist || (SELECT count(*) FROM amendment) || (SELECT count(*) FROM run) FROM run";
        database(&world).query_row(sql, [], |row| row.get::<_, String>(0)).unwrap()
    };
    assert_eq!(content(), "paused101");
    // Somebody can come back with the key, and what was said then has to be true. Less needs no permission.
    holds(&desk.enter("/persist off"), &["Persist off for the question that is paused."]);
    let before = content();
    assert_eq!(before, "paused001");
    // More does, so this is about the next question, whoever pays for that.
    holds(&desk.enter("/persist"), &["Persist on for your next question"]);
    assert_eq!(content(), before);
    holds(&desk.enter("/persist off"), &["Persist off"]);
    for command in ["/usage", "/now more", "/stop", "/resume", "something else"] {
        let said = desk.enter(command);
        holds(&said, &["The saved account or key has changed in the meantime"]);
        assert!(!said.contains("Last question"), "{said}");
    }
    assert_eq!((content(), world.questions().len()), (before, 1));
    desk.leave();
}

fn what_cannot_be_kept_is_not_confirmed() {
    let gate = Gate::new();
    let waiting = gate.clone();
    let world = World::new(move |request, reply| {
        if request.path == "/v1/responses" {
            waiting.hold();
        }
        model(request, reply);
    });
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.terminal.press("hold\r");
    gate.reached(1);
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON amendment BEGIN SELECT RAISE(ABORT, 'SECRET'); END";
    database(&world).execute_batch(refuse).unwrap();
    desk.terminal.press("/now more\r");
    desk.terminal.shows("Lemma cannot save conversations in its folder.");
    gate.open();
    assert!(!desk.ready().contains("Added to this question"));
    desk.leave();
}

fn a_conversation_is_deleted_and_nothing_else() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("a private question");
    desk.leave();
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    desk.leave();
    let [kept, gone] = ids(&world).try_into().unwrap();
    let secrets = || {
        let vault = world.vault();
        let names = vault.list("cli").unwrap();
        names.iter().map(|name| vault.read(name).unwrap().unwrap().to_vec()).collect::<Vec<_>>()
    };
    let before = secrets();
    let (output, code) = shell(&world, &["delete", &gone]);
    assert_eq!((output, code), (format!("Deleted {gone}. No account or key was touched.\n"), 0));
    assert_eq!((ids(&world), secrets()), (vec![kept], before));
    assert_eq!(shell(&world, &["delete", &gone]).1, 1);
}

fn whoever_updates_hears_where_everything_is_kept_as_it_was() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    desk.leave();
    let [id] = ids(&world).try_into().unwrap();
    // What version 5 of the file had.
    let go_back = || {
        let steps = LIKE_5;
        database(&world).execute_batch(steps).unwrap();
    };
    let said = "How they were before is kept in";
    go_back();
    let mut desk = resume(&world, &id);
    let screen = desk.ready();
    desk.leave();
    assert!(screen.contains("conversations.v5.db"), "{screen}");
    let (list, code) = shell(&world, &["history"]);
    assert!(code == 0 && !list.contains(said), "{list}");
    go_back();
    let (list, _) = shell(&world, &["history"]);
    assert!(list.contains(said) && list.contains("conversations.v5-2.db") && list.contains(&id), "{list}");
    // Whoever deletes something hears where it still is, and only that.
    let (output, code) = shell(&world, &["delete", &id]);
    let copies: Vec<_> = output.lines().filter(|line| line.starts_with("It can still be in this copy")).collect();
    assert!(code == 0 && copies.len() == 2 && copies[0].ends_with("conversations.v5-2.db"), "{output}");
    assert!(database(&world).query_row("SELECT count(*) = 0 FROM conversation", [], |row| row.get(0)).unwrap_or(false));
}

fn without_a_place_to_save_nothing_is_sent() {
    let world = World::new(model);
    // Somebody has put a file where the directory belongs.
    fs::write(world.home().join("cli"), "").ok();
    let blocked = world.home().join("cli/conversations.db");
    if world.home().join("cli").is_dir() {
        fs::create_dir_all(&blocked).unwrap();
    }
    let mut desk = Desk::at(&world);
    desk.ready();
    holds(&desk.enter("hello"), &["Lemma cannot save conversations in its folder.", "Not sent: hello"]);
    assert_eq!(world.questions().len(), 0);
    desk.leave();
    // That does not keep anybody from an answer.
    assert_eq!(finish(&mut world.lemma(&["run", "hello"]), b"").stdout, "Hello from the model.\n");
}

fn the_store_has_no_secrets() {
    let world = World::new(model);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("hello");
    desk.enter("limit");
    // The files are looked at while the window still has them open, with everything that SQLite puts beside them.
    let mut names = Vec::new();
    for entry in fs::read_dir(world.home().join("cli")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if !name.starts_with("conversations.db") {
            continue;
        }
        let content = String::from_utf8_lossy(&fs::read(entry.path()).unwrap()).into_owned();
        for secret in [OTHER_KEY, NEW_KEY, HOST_KEY, "sk-", "access-", "refresh-", "Bearer", "SECRET", "@example.com"] {
            assert!(!content.contains(secret), "{name} contains {secret}");
        }
        names.push(name);
    }
    names.sort();
    assert_eq!(names, ["conversations.db", "conversations.db-shm", "conversations.db-wal"]);
    desk.leave();
}
