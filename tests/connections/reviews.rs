//! What somebody says who has looked at an answer, and what becomes of that: which answer to which question it was about, and that no
//! objection goes away because of how it was written down.

use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use super::compute::{id_of, sees};
use super::helpers::{LONG, SIZE, Say, Who, asks, count, delegate, follow_up, from, is_ready, opens, say, wait, world};
use super::panels::{choose, open as window_of};
use super::saved::database;
use super::*;
use support::window::Window;

pub const TESTS: &[(&str, fn())] = tests![
    only_a_verdict_says_that_nothing_is_wrong,
    no_objection_gets_lost_because_of_its_number,
    a_look_that_has_not_come_to_its_end_settles_nothing,
    a_reviewer_reads_the_question_that_the_answer_is_about,
    a_short_answer_is_not_taken_for_a_remark_about_the_one_before,
    whoever_looks_again_reads_what_was_added,
    a_review_of_the_earlier_question_is_not_one_of_this,
    a_review_is_about_the_answer_to_one_question,
    whoever_was_told_once_writes_the_next_answer_down_as_well,
    nobody_has_to_look_for_an_objection_that_is_still_open,
    what_was_said_about_an_objection_can_be_read,
    an_objection_outlives_lemma,
    a_short_answer_from_before_a_call_is_not_passed_over,
    a_short_answer_stays_the_answer_when_somebody_only_objects,
    a_review_after_the_question_names_what_the_user_has_asked,
    whoever_finds_nothing_more_does_not_object_again,
    a_question_without_an_answer_is_not_what_a_review_is_about,
];

/// What `/evidence` says.
fn evidence(window: &mut Window) -> String {
    is_ready(window);
    window.send("/evidence");
    sees(window, "a checker of Lemma.");
    window.shows("Nobody has checked what it says.");
    // What stands below that can come a moment later, and what is missing here would be missing for that reason.
    let mut text = String::new();
    while text != window.terminal.text() {
        text = window.terminal.text();
        window.terminal.listen(Duration::from_millis(150));
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whoever leads has its answer looked at once and gives it.
fn looked_at(report: &'static str) -> World {
    world("auto", move |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, _) => say("ENDED"),
        (Who::Reviewer, _) => say(report),
        _ => panic!("{:?}", read.who),
    })
}

/// The first words of the last request of somebody, and the last ones.
fn words_of(world: &World, who: Who) -> Vec<String> {
    let body = from(world, who).pop().unwrap();
    let texts = |item: &Value| match &item["content"] {
        Value::String(text) => vec![text.clone()],
        blocks => blocks.as_array().unwrap().iter().filter_map(|one| one["text"].as_str().map(str::to_owned)).collect(),
    };
    let items = body["input"].as_array().unwrap().iter().filter(|item| item["role"] == "user");
    items.flat_map(texts).collect()
}

fn only_a_verdict_says_that_nothing_is_wrong() {
    const NOTHING: &str = "found nothing wrong, which proves nothing";
    for (report, says, objections) in [
        ("Verdict: no objections\n\nChecked: every step.", NOTHING, 0),
        ("Verdict: undecided\n\nNot checked: the last step.", "could not decide whether it is right", 0),
        ("The third step does not follow, because n can be 0.", "has given no clear verdict", 0),
        ("Verdict: no objection\n\nObjection 1: n can be 0.", "has objections", 1),
    ] {
        let world = looked_at(report);
        let mut window = window_of(&world, &[], SIZE);
        is_ready(&mut window);
        asks(&mut window, "Is 101 prime?", "ENDED");
        is_ready(&mut window);
        window.send("/evidence");
        sees(&mut window, says);
        let text = window.terminal.text();
        assert!(says == NOTHING || !text.contains("found nothing wrong"), "{report}: {text}");
        assert_eq!(count(&world, "SELECT count(*) FROM objection"), objections, "{report}");
        window.leave();
    }
}

fn no_objection_gets_lost_because_of_its_number() {
    let world = world("auto", |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, 2) => {
            Say(format!("SECOND-ANSWER {LONG}"), vec![follow_up("reviewer-1", "I have dealt with all of it."), wait()])
        }
        (Who::Lead, _) => say("ENDED"),
        // It gives every one of them the same number.
        (Who::Reviewer, _) if read.words.len() == 1 => say(
            "Verdict: objections\n\nObjection 1: ALPHA is false.\n\nObjection 1: BETA is false.\n\nObjection 3: GAMMA is false.\n\n\
                Objection 5: DELTA is false.",
        ),
        // It begins from one again with something new, contradicts itself about another one and leaves out the last one.
        (Who::Reviewer, _) => say(
            "Verdict: objections\n\nObjection 1: EPSILON is false.\n\nObjection 3: stands, nothing has changed.\n\nThe form asks for\n\
                `Objection 3: repaired`\n\nObjection 5 was about something else.",
        ),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "ENDED");
    let seen = evidence(&mut window);
    for (name, states) in [
        ("ALPHA", &["repair"][..]),
        ("BETA", &["repair"]),
        ("GAMMA", &["open"]),
        ("DELTA", &["repair"]),
        ("EPSILON", &["open"]),
    ] {
        let sql = format!("SELECT group_concat(state) FROM objection WHERE body LIKE '%{name}%'");
        let state: Option<String> = database(&world).query_row(&sql, [], |row| row.get(0)).unwrap();
        assert_eq!(state.as_deref(), Some(&*states.join(",")), "{name}: {seen}");
        assert!(seen.contains(&format!("{name} is false.")), "{name}: {seen}");
    }
    // It has found nothing new, and yet what it has said before stands.
    assert!(!seen.contains("found nothing wrong"), "{seen}");
    window.leave();
}

/// The last reply of somebody whose requests are used up can be about what they were going to do.
fn a_look_that_has_not_come_to_its_end_settles_nothing() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = world("auto", move |read| match (read.who, read.results.len(), read.words.len()) {
        (Who::Lead, 0, _) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, 2, _) => {
            Say(format!("SECOND-ANSWER {LONG}"), vec![follow_up("reviewer-1", "It is there now."), wait()])
        }
        (Who::Lead, ..) => say("ENDED"),
        (Who::Reviewer, _, 1) => say("Verdict: objections\n\nObjection 1: ALPHA is missing."),
        (Who::Reviewer, 0, _) => {
            // Nobody has looked yet.
            let plan = format!(
                "I write this if it holds:\n\nObjection 1: repaired\n\nObjection 2: BETA is false.\n\nChecked: not yet. {LONG}"
            );
            Say(plan, vec![("look_further", json!({}))])
        }
        (Who::Reviewer, ..) => {
            held.hold();
            say("TOO-LATE")
        }
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    gate.reached(1);
    window.send("/agents stop");
    window.until("the end", |window| window.terminal.text().contains("ENDED"));
    gate.open();
    is_ready(&mut window);
    let states = "SELECT group_concat(state) FROM (SELECT state FROM objection ORDER BY number)";
    let states: String = database(&world).query_row(states, [], |row| row.get(0)).unwrap();
    assert_eq!(states, "repair,inconclusive");
    window.leave();
}

/// `/verify` is no question of the user, and it does not become one if somebody uses it twice.
fn a_reviewer_reads_the_question_that_the_answer_is_about() {
    let turns = AtomicUsize::new(0);
    let world = world("off", move |read| match read.who {
        Who::Lead => match turns.fetch_add(1, Ordering::SeqCst) {
            0 => say(format!("PLAIN-ANSWER {LONG}")),
            // As the tool asks for it, the whole answer stands next to the call.
            turn if turn % 2 == 1 => {
                Say(format!("ANSWER-{} {LONG}", turn / 2 + 1), vec![delegate("reviewer", ""), wait()])
            }
            turn => say(format!("REVIEWED-{} {LONG}", turn / 2)),
        },
        Who::Reviewer => say("Verdict: no objection\n\nChecked: all of it."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "PLAIN-ANSWER");
    for round in 1..3 {
        is_ready(&mut window);
        opens(&mut window, "/verify");
        window.asks("Have somebody look for errors in the last answer?");
        choose(&mut window, "Yes ");
        sees(&mut window, &format!("REVIEWED-{round}"));
        let words = words_of(&world, Who::Reviewer).remove(0);
        assert!(words.contains("The question:\n\nIs 101 prime?"), "{round}: {words}");
        assert!(!words.contains("Have a reviewer look for errors"), "{round}: {words}");
        assert!(words.ends_with(&format!("ANSWER-{round} {LONG}")), "{round}: {words}");
    }
    window.leave();
}

/// Nobody can tell a short answer from a remark. So whoever has written it says so, and nobody looks at something else instead.
fn a_short_answer_is_not_taken_for_a_remark_about_the_one_before() {
    let world = world("auto", |read| match (read.who, read.results.len(), read.words.len()) {
        (Who::Lead, 0, 1) => say(format!("EARLIER-ANSWER {LONG}")),
        (Who::Lead, 0, _) => Say("91 is prime as well.".into(), vec![delegate("reviewer", "")]),
        (Who::Lead, 1, _) => {
            assert!(read.results[0].as_str().unwrap().contains("write it down once more"), "{:?}", read.results);
            Say("91 is prime as well.".into(), vec![delegate("reviewer", ""), wait()])
        }
        (Who::Lead, ..) => say(format!("ENDED {}", read.results[2]["report"])),
        (Who::Reviewer, ..) => say("Verdict: objections\n\nObjection 1: 91 is 7 * 13."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "EARLIER-ANSWER");
    is_ready(&mut window);
    asks(&mut window, "And 91?", "ENDED");
    let words = words_of(&world, Who::Reviewer).remove(0);
    assert!(words.ends_with("91 is prime as well.") && !words.contains("EARLIER-ANSWER"), "{words}");
    // The question alone says nothing, and the words of the user from before are what it is about.
    assert!(words.contains("The question:\n\nAnd 91?") && words.contains("Is 101 prime?"), "{words}");
    window.leave();
}

fn whoever_looks_again_reads_what_was_added() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = world("auto", move |read| {
        let is_added = read.words.iter().any(|text| text.contains("ADDED-HYPOTHESIS"));
        match (read.who, read.results.len()) {
            (Who::Lead, 0) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
            (Who::Lead, 2) if !is_added => {
                held.hold();
                say("TOO-LATE")
            }
            (Who::Lead, 2) => {
                let calls = vec![follow_up("reviewer-1", "I have changed the last step."), wait()];
                Say(format!("SECOND-ANSWER {LONG}"), calls)
            }
            (Who::Lead, _) => say("ENDED"),
            (Who::Reviewer, _) => say("Verdict: no objection\n\nChecked: all of it."),
            _ => panic!("{:?}", read.who),
        }
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    gate.reached(1);
    window.send("/now ADDED-HYPOTHESIS: only odd divisors count.");
    window.shows("ADDED-HYPOTHESIS");
    gate.open();
    window.until("the end", |window| window.terminal.text().contains("ENDED"));
    let words = words_of(&world, Who::Reviewer);
    assert!(!words[0].contains("ADDED-HYPOTHESIS"), "{words:?}");
    let last = words.last().unwrap();
    assert!(last.contains("ADDED-HYPOTHESIS: only odd divisors count.") && last.contains("SECOND-ANSWER"), "{last}");
    window.leave();
}

fn a_review_of_the_earlier_question_is_not_one_of_this() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = world("auto", move |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("THE-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, _) => {
            held.hold();
            say(format!("THE-ANSWER {LONG}"))
        }
        (Who::Reviewer, _) => say("Verdict: no objection\n\nChecked: all of it."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    gate.reached(1);
    window.send("/now Only odd divisors count.");
    window.shows("Only odd divisors count.");
    gate.open();
    // The same again, to the question as it is then.
    gate.open();
    window.until("the end", |_| count(&world, "SELECT count(*) FROM run WHERE status <> 'finished'") == 0);
    // The answer has the same words as before, and yet nobody has looked at it as an answer to this.
    let same = "SELECT count(*) FROM helper WHERE revision = 0";
    assert_eq!((count(&world, same), count(&world, "SELECT count(*) FROM amendment")), (1, 1));
    let seen = evidence(&mut window);
    assert!(!seen.contains("has looked at the last answer"), "{seen}");
    assert!(seen.contains("to the question as it was before"), "{seen}");
    window.leave();
}

fn a_review_is_about_the_answer_to_one_question() {
    let world = world("auto", |read| match (read.who, read.results.len(), read.words.len()) {
        (Who::Lead, 0, _) => Say(format!("THE-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, _, 1) => say(format!("THE-ANSWER {LONG}")),
        (Who::Lead, ..) => say("ENDED-ALONE"),
        (Who::Reviewer, ..) => say("Verdict: no objection\n\nChecked: all of it."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    window.until("the end", |window| window.terminal.text().matches("THE-ANSWER").count() == 2);
    assert!(evidence(&mut window).contains("reviewer-1 has looked at the last answer"));
    asks(&mut window, "And 91?", "ENDED-ALONE");
    // Nobody has looked at that one.
    is_ready(&mut window);
    window.send("/evidence");
    sees(&mut window, "With the question \"Is 101 prime?\": reviewer-1 has looked at the last answer");
    window.leave();
}

/// Being brief is right for the reply that somebody was asked for, and for no other one.
fn whoever_was_told_once_writes_the_next_answer_down_as_well() {
    let world = world("auto", |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(String::new(), vec![delegate("reviewer", "")]),
        (Who::Lead, 1) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, 3) => {
            let solver = json!({"role": "solver", "task": "", "files": [], "stands_alone": true});
            Say(String::new(), vec![("delegate", solver)])
        }
        (Who::Lead, 4) => Say("Let me see what it says.".into(), vec![wait()]),
        (Who::Lead, _) => say(format!("ENDED {}", read.results[4]["report"])),
        (Who::Reviewer, _) => say("Verdict: no objection"),
        (Who::Solver, _) => say("SOLVED-ALONE"),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "ENDED \"SOLVED-ALONE\"");
    // What is on record as its own answer is the answer, and no remark about somebody else.
    let sql = "SELECT count(DISTINCT hash) FROM helper WHERE hash IS NOT NULL";
    assert_eq!((count(&world, sql), count(&world, "SELECT count(*) FROM helper")), (1, 2));
    window.leave();
}

fn nobody_has_to_look_for_an_objection_that_is_still_open() {
    let report = "Verdict: objections\n\nObjection 1: ALPHA is false.\n\nObjection 2: BETA is missing.";
    let world = looked_at(report);
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "ENDED");
    sees(&mut window, "Not settled: 2 objections of a reviewer to an answer here. See /evidence.");
    window.leave();
    // Without a conversation there is nothing to look it up in.
    let once = finish(&mut world.lemma(&["run", "--delegation", "Is 101 prime?"]), b"");
    assert!(once.code() == 0 && once.stdout.ends_with("ENDED\n"), "{}", once.stderr);
    assert!(once.stderr.contains("Not settled: ALPHA is false."), "{}", once.stderr);
    assert!(once.stderr.contains("Not settled: BETA is missing."), "{}", once.stderr);
}

/// An objection can be wrong. Whoever reads about it finds what was said against it, and who has said so.
fn what_was_said_about_an_objection_can_be_read() {
    let world = world("auto", |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("THE-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, 2) => {
            let why = "Objection 1 does not hold: REBUTTAL-ONE. Objection 2 does not hold: REBUTTAL-TWO.";
            Say(format!("THE-ANSWER {LONG}"), vec![follow_up("reviewer-1", why), wait()])
        }
        (Who::Lead, _) => say("ENDED"),
        (Who::Reviewer, _) if read.words.len() == 1 => {
            say("Verdict: objections\n\nObjection 1: ALPHA is false.\n\nObjection 2: BETA is missing.")
        }
        (Who::Reviewer, _) => say("Verdict: undecided\n\nObjection 1: withdrawn, I had misread ALPHA."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "ENDED");
    is_ready(&mut window);
    window.send("/agents reviewer-1");
    sees(&mut window, "Objection 1, withdrawn: ALPHA is false. The reviewer: withdrawn, I had misread ALPHA.");
    sees(&mut window, "settles it: BETA is missing. The model: Objection 1 does not hold: REBUTTAL-ONE.");
    window.leave();
}

/// Lemma can end after a report was saved and before its objections were.
fn an_objection_outlives_lemma() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = world("auto", move |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", "")]),
        (Who::Lead, _) => {
            held.hold();
            say("TOO-LATE")
        }
        (Who::Reviewer, _) => say("Verdict: objections\n\nObjection 1: ALPHA is false."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    gate.reached(1);
    window.until("its objection", |_| count(&world, "SELECT count(*) FROM objection") == 1);
    drop(window);
    gate.open();
    database(&world).execute("DELETE FROM objection", []).unwrap();
    let mut window = window_of(&world, &["resume", &id_of(&world)], SIZE);
    let seen = evidence(&mut window);
    assert!(seen.contains("Objection 1, open: ALPHA is false."), "{seen}");
    assert_eq!(count(&world, "SELECT count(*) FROM objection"), 1);
    window.leave();
}

/// An answer is short and stands next to another call, and then somebody is to look at it without a word.
fn a_short_answer_from_before_a_call_is_not_passed_over() {
    let world = world("auto", |read| {
        let results = &read.results[read.earlier..];
        let elsewhere = || vec![("look_it_up", json!({}))];
        let reviewed = || vec![delegate("reviewer", ""), wait()];
        let corrected = || vec![follow_up("reviewer-1", "I have corrected it."), wait()];
        let is_asked = |result: &Value| {
            assert!(result.as_str().is_some_and(|text| text.contains("only a remark")), "{result}");
        };
        match (read.who, read.words.last().unwrap().as_str(), results) {
            (Who::Lead, "Work on 101.", []) => say(format!("EARLIER-ANSWER {LONG}")),
            (Who::Lead, "Work on 91.", []) => Say("91 is prime as well.".into(), elsewhere()),
            (Who::Lead, "Work on 91.", [_]) => Say(String::new(), reviewed()),
            (Who::Lead, "Work on 91.", [_, asked, _]) => {
                is_asked(asked);
                Say("91 is prime as well.".into(), reviewed())
            }
            (Who::Lead, "Work on 91.", _) => say("SECOND-END"),
            // A correction can be short as well.
            (Who::Lead, "Work on 93.", []) => Say(format!("WRONG {LONG}"), reviewed()),
            (Who::Lead, "Work on 93.", [_, _]) => Say("93 is 3 * 31.".into(), elsewhere()),
            (Who::Lead, "Work on 93.", [_, _, _]) => Say(String::new(), corrected()),
            (Who::Lead, "Work on 93.", [_, _, _, asked, _]) => {
                is_asked(asked);
                Say("93 is 3 * 31.".into(), corrected())
            }
            (Who::Lead, "Work on 93.", _) => say("THIRD-END"),
            // And here it is a remark. Whoever says so has the answer from before looked at.
            (Who::Lead, _, []) => Say("I look at my notes first.".into(), elsewhere()),
            (Who::Lead, _, [_]) => Say(String::new(), reviewed()),
            (Who::Lead, _, [_, asked, _]) => {
                is_asked(asked);
                Say(String::new(), reviewed())
            }
            (Who::Lead, ..) => say("FOURTH-END"),
            _ => say("Verdict: objections\n\nObjection 1: It has a divisor."),
        }
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Work on 101.", "EARLIER-ANSWER");
    asks(&mut window, "Work on 91.", "SECOND-END");
    asks(&mut window, "Work on 93.", "THIRD-END");
    asks(&mut window, "Work out whether that is right.", "FOURTH-END");
    let ends = ["91 is prime as well.".into(), format!("WRONG {LONG}"), "93 is 3 * 31.".into(), "THIRD-END".to_owned()];
    let all = from(&world, Who::Reviewer);
    assert_eq!(all.len(), ends.len());
    for (body, end) in all.iter().zip(&ends) {
        let last = body["input"].as_array().unwrap().iter().rfind(|item| item["role"] == "user").unwrap();
        let text = last["content"].as_str().or_else(|| last["content"][0]["text"].as_str()).unwrap();
        assert!(text.ends_with(&format!("\n\n{end}")), "{end} in {text}");
    }
    window.leave();
}

/// Lemma has taken the few words for the answer. Whoever only says why an objection does not hold has that one looked at again.
fn a_short_answer_stays_the_answer_when_somebody_only_objects() {
    let world = world("auto", |read| match (read.who, read.words.len(), read.results.len()) {
        (Who::Lead, 1, _) => say(format!("EARLIER-ANSWER {LONG}")),
        (Who::Lead, _, 0) => Say(String::new(), vec![("look_it_up", json!({}))]),
        (Who::Lead, _, 1) => Say("97 is prime as well.".into(), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, _, 3) => Say("97 is prime as well.".into(), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, _, 5) => Say(String::new(), vec![follow_up("reviewer-1", "97 is not 7 * 13."), wait()]),
        (Who::Lead, ..) => say("ENDED"),
        (Who::Reviewer, 1, _) => say("Verdict: objections\n\nObjection 1: 97 is 7 * 13."),
        (Who::Reviewer, ..) => say("Verdict: no objection\n\nObjection 1: withdrawn"),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "EARLIER-ANSWER");
    is_ready(&mut window);
    asks(&mut window, "And 97?", "ENDED");
    assert_eq!(count(&world, "SELECT count(DISTINCT hash) FROM helper"), 1);
    let last = words_of(&world, Who::Reviewer).pop().unwrap();
    assert!(last.contains("The answer as it is now") && last.ends_with("97 is prime as well."), "{last}");
    window.leave();
}

/// The words with which Lemma asks for a review are no question of the user, here either.
fn a_review_after_the_question_names_what_the_user_has_asked() {
    let turns = AtomicUsize::new(0);
    let world = world("off", move |read| match read.who {
        Who::Lead => match turns.fetch_add(1, Ordering::SeqCst) {
            0 => say(format!("PLAIN-ANSWER {LONG}")),
            1 => Say(format!("ANSWER-1 {LONG}"), vec![delegate("reviewer", ""), wait()]),
            2 => say(format!("REVIEWED-1 {LONG}")),
            _ => say("ENDED-ALONE"),
        },
        Who::Reviewer => say("Verdict: no objection\n\nChecked: all of it."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "PLAIN-ANSWER");
    is_ready(&mut window);
    opens(&mut window, "/verify");
    window.asks("Have somebody look for errors in the last answer?");
    choose(&mut window, "Yes ");
    sees(&mut window, "REVIEWED-1");
    is_ready(&mut window);
    asks(&mut window, "And 91?", "ENDED-ALONE");
    let seen = evidence(&mut window);
    assert!(seen.contains("With /verify after the question \"Is 101 prime?\": reviewer-1 has looked at"), "{seen}");
    window.leave();
}

/// Whoever looks again and finds nothing wrong can forget to say what has become of what they had said before. That is still open, and
/// yet they do not object to the new answer.
fn whoever_finds_nothing_more_does_not_object_again() {
    let world = world("auto", |read| match (read.who, read.results.len()) {
        (Who::Lead, 0) => Say(format!("FIRST-ANSWER {LONG}"), vec![delegate("reviewer", ""), wait()]),
        (Who::Lead, 2) => {
            Say(format!("SECOND-ANSWER {LONG}"), vec![follow_up("reviewer-1", "It is there now."), wait()])
        }
        (Who::Lead, _) => say(format!("SECOND-ANSWER {LONG}")),
        (Who::Reviewer, _) if read.words.len() == 1 => say("Verdict: objections\n\nObjection 1: ALPHA is missing."),
        (Who::Reviewer, _) => say("**Verdict**: no objection\n\nChecked: all of it."),
        _ => panic!("{:?}", read.who),
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "Not settled: 1 objection");
    let seen = evidence(&mut window);
    let last = seen.rsplit_once("reviewer-2 has looked at the last answer (").unwrap().1;
    let last = last.split_once(") and ").unwrap().1;
    assert!(last.starts_with("found nothing else wrong, and has not settled what it objected to before."), "{last}");
    window.leave();
}

/// The last question was stopped, and then somebody opens the conversation again. The last answer is the one to the question before.
fn a_question_without_an_answer_is_not_what_a_review_is_about() {
    // Whoever leads can write the answer down once more, as the tool asks for it.
    for beside in ["I have it looked at.".to_owned(), format!("THE-ANSWER {LONG}")] {
        stopped_before_a_review(beside);
    }
}

fn stopped_before_a_review(beside: String) {
    let gate = Gate::new();
    let held = gate.clone();
    let world = world("off", move |read| {
        let is_review = read.text.contains("Have a reviewer look for errors");
        match (read.who, read.text.contains("STOPPED-QUESTION"), read.results.len()) {
            (Who::Lead, false, _) => say(format!("THE-ANSWER {LONG}")),
            (Who::Lead, _, 0) if !is_review => Say("Let me look at that one.".into(), vec![("look_it_up", json!({}))]),
            (Who::Lead, ..) if !is_review => {
                held.hold();
                say("TOO-LATE")
            }
            (Who::Lead, ..) if !read.text.contains("no objection") => {
                Say(beside.clone(), vec![delegate("reviewer", ""), wait()])
            }
            (Who::Lead, ..) => say("ENDED"),
            (Who::Reviewer, ..) => say("Verdict: no objection\n\nChecked: all of it."),
            _ => panic!("{:?}", read.who),
        }
    });
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "THE-ANSWER");
    is_ready(&mut window);
    window.send("STOPPED-QUESTION: and 91?");
    gate.reached(1);
    window.send("/stop");
    sees(&mut window, "Stopped.");
    gate.open();
    is_ready(&mut window);
    window.leave();
    let mut window = window_of(&world, &["resume", &id_of(&world)], SIZE);
    is_ready(&mut window);
    opens(&mut window, "/verify");
    window.asks("Have somebody look for errors in the last answer?");
    choose(&mut window, "Yes ");
    sees(&mut window, "ENDED");
    let words = words_of(&world, Who::Reviewer).remove(0);
    assert!(words.contains("The question:\n\nIs 101 prime?"), "{words}");
    assert!(words.ends_with(&format!("THE-ANSWER {LONG}")), "{words}");
    window.leave();
}
