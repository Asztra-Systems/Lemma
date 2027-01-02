//! A desktop that has Lemma do everything that the command line can do: programs, kept files, checks, helpers and both ways to
//! pay. The desktop and the models are simulated, see `workspace.rs`. Programs, where there are any, are real.

use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use base64::prelude::{BASE64_STANDARD, Engine as _};

use super::compute::{install, is_quiet, is_running, with_pack};
use super::helpers::{self, Say as Reply_, Who, delegate, read, say, wait};
use super::workspace::{ALL, Desk, Seen, Step, calls, says, world};
use super::*;
use crate::support::index::Index;
use crate::support::project::Project;

pub const TESTS: &[(&str, fn())] = tests![
    a_host_hears_what_this_lemma_can_do_and_gets_nothing_else,
    helpers_need_a_word_of_their_own,
    somebody_decides_about_each_helper_of_a_host,
    helpers_use_what_the_question_may_use,
    a_helper_of_a_host_can_be_stopped_and_does_not_begin_again,
    a_review_is_a_question_that_somebody_has_asked_for,
    a_question_is_bound_to_what_the_user_had_before_them,
    a_queued_question_keeps_to_what_it_was_given,
    a_queued_question_never_gets_what_was_taken_back,
    a_question_that_waits_goes_on_only_in_its_own_project,
    nobody_gets_around_the_look_at_the_documents,
    each_question_has_the_effort_that_the_host_was_told,
    a_host_makes_moves_and_deletes_documents,
    a_new_document_whose_end_got_lost_is_made_once,
    a_host_deletes_a_conversation_with_everybody_in_it,
    a_host_keeps_its_key_and_never_hears_it,
    the_protocol_page_shows_how_helpers_and_settings_work,
    a_host_hears_when_something_was_said_if_it_wants_to,
    #[cfg(windows)]
    the_example_of_a_host_corrects_its_document,
];

#[cfg(feature = "chatgpt")]
pub const PLANS: &[(&str, fn())] = tests![
    no_host_has_a_plan_unless_it_was_started_for_that,
    somebody_signs_in_for_a_host_and_the_plan_pays,
    a_plan_that_is_switched_off_pays_for_nothing_more,
    a_sign_in_can_be_called_off,
    leaving_during_a_renewal_keeps_the_plan_of_a_host,
];

/// These take real programs, see `compute.rs`.
pub const REAL: &[(&str, fn())] = tests![
    nothing_runs_for_a_host_before_somebody_has_said_so,
    somebody_sees_a_program_of_a_host_before_it_runs,
    a_yes_is_only_for_what_was_shown,
    a_helper_loses_what_the_question_loses,
    a_permission_for_programs_that_is_taken_back_ends_them,
    a_desktop_from_the_question_to_the_figure,
    a_host_that_draws_gets_data_that_was_looked_at,
    files_of_a_host_come_and_go_in_pieces,
    nobody_reads_the_files_of_others,
    whoever_leaves_or_stops_leaves_no_program_behind,
    two_sessions_take_turns,
    a_conversation_with_files_goes_only_if_somebody_insists,
    a_helper_that_was_changed_runs_nothing_for_a_host,
    a_host_gets_packages_only_if_it_may,
    a_program_of_a_host_has_no_more_than_it_was_given,
    files_that_were_handed_over_never_get_into_a_search,
    the_protocol_page_shows_how_programs_and_files_work,
];

/// The same with a solver, see `sat.rs`.
pub const SOLVED: &[(&str, fn())] = tests![a_host_has_a_formula_solved_and_the_proof_checked];

/// The same with a compiler, see `cpp.rs`.
pub const COMPILED: &[(&str, fn())] =
    tests![somebody_sees_a_whole_program_in_cpp_before_it_is_compiled, a_whole_day_at_a_desktop];

/// The same with Lean, see `lean.rs`.
pub const PROVED: &[(&str, fn())] = tests![lean_takes_a_word_of_its_own];

pub const MORE: [&str; 8] =
    ["services", "binding", "computation", "evidence", "tools", "delegation", "deletion", "accounts"];
/// What needs no programs.
pub const PLAIN: [&str; 5] = ["services", "binding", "delegation", "deletion", "accounts"];

pub fn desk(world: &World, project: Project, more: &[&str]) -> Desk {
    desk_with(world, project, more, &[])
}

fn desk_with(world: &World, project: Project, more: &[&str], arguments: &[&str]) -> Desk {
    world.save("host-studio/openai", HOST_KEY);
    again(world, project, more, arguments)
}

/// The same desktop after it was closed, with whatever key is there by now.
pub fn again(world: &World, project: Project, more: &[&str], arguments: &[&str]) -> Desk {
    let all: Vec<_> =
        ALL.into_iter().chain(["creates", "moves", "deletes", "web"]).chain(more.iter().copied()).collect();
    let words = [&["serve", "--stdio", "--profile", "studio"], arguments].concat();
    Desk::begin(&mut world.lemma(&words), project, &all)
}

pub fn nothing() -> Project {
    Project::new(&[("main.tex", "Let x be nilpotent.\n")])
}

/// Everything up to the end of this question or to where it waits.
pub fn ends(desk: &mut Desk, run: &str) -> Value {
    loop {
        let event = desk.next();
        match event["event"].as_str().unwrap() {
            "finished" | "paused" if event["run"] == *run => return event,
            "request" | "reconcile" => desk.answer(&event),
            _ => {}
        }
    }
}

fn status(desk: &mut Desk, run: &str) -> Value {
    desk.call(json!({"op": "status", "run": run}))
}

/// Waits for the end of something that takes long.
pub fn done(desk: &mut Desk, command: Value) -> Value {
    let started = desk.call(command);
    assert_eq!(started["state"], "started", "{started}");
    loop {
        let event = desk.next();
        if event["event"] == "done" {
            assert_eq!(event["chore"], started["id"]);
            return event;
        }
    }
}

/// Whether the model has heard of this. Nothing that it has heard of once is taken out of a conversation.
fn offers(body: &Value, tool: &str) -> bool {
    let mut lists = body["input"].as_array().unwrap().iter().filter(|item| item["type"] == "additional_tools");
    lists.any(|list| list["tools"][0]["name"] == tool)
}

fn a_host_hears_what_this_lemma_can_do_and_gets_nothing_else() {
    let world = world(&[|_| says("Yes.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let services = desk.call(json!({"op": "services"}));
    assert_eq!((&services["protocol"], &services["computation"]["state"]), (&json!(1), &json!("not_in_this_build")));
    assert_eq!(services["build"]["chatgpt"], cfg!(feature = "chatgpt"));
    assert_eq!(services["lemma"], env!("CARGO_PKG_VERSION"));
    // What it has not asked for or what is not here does not exist for it.
    let terms = json!({"permission": "auto"});
    for (command, code) in [
        (json!({"op": "start", "prompt": "x", "computation": terms}), "invalid_request"),
        (json!({"op": "evidence"}), "unsupported_operation"),
        (json!({"op": "tools"}), "unsupported_operation"),
        (json!({"op": "start", "prompt": "x", "delegation": "sometimes"}), "invalid_request"),
        (json!({"op": "services", "more": true}), "invalid_request"),
    ] {
        assert_eq!(desk.refusal(command.clone()), code, "{command}");
    }
    let run = desk.start(json!({"prompt": "Is it?"}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    let body = world.questions()[0].json();
    assert!(!["run_python", "delegate", "verify"].iter().any(|tool| offers(&body, tool)), "{}", body["tools"]);
    // Whoever cannot go on without it is told before anything is asked.
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    let wants = json!({"v": 1, "op": "hello", "id": "h1", "capabilities": ["durable", "recovery", "computation"],
        "requires": ["computation"]});
    host.send(&wants.to_string());
    let refused = host.event();
    assert_eq!((&refused["event"], &refused["code"]), (&json!("error"), &json!("unsupported_capability")), "{refused}");
    assert_eq!(world.questions().len(), 1);
}

/// A model that has one part worked out by somebody else before it answers.
fn helped() -> World {
    helpers::world("off", |read| match (read.who, read.results.len() - read.earlier.min(read.results.len())) {
        (Who::Lead, 0) => Reply_(String::new(), vec![delegate("explorer", "Find the PART.")]),
        (Who::Lead, 1) => Reply_(String::new(), vec![wait()]),
        (Who::Lead, _) => say("Both parts fit together."),
        _ => say("The PART is 7."),
    })
}

fn helpers_need_a_word_of_their_own() {
    let world = helpers::world("auto", |_| say("Alone."));
    let mut desk = desk(&world, nothing(), &PLAIN);
    // What the command line may do says nothing about a host.
    for start in [json!({"prompt": "Work"}), json!({"prompt": "Work again", "delegation": "off"})] {
        let run = desk.start(start);
        assert_eq!(ends(&mut desk, &run)["reason"], "answered");
        assert_eq!(status(&mut desk, &run)["settings"]["delegation"], "off");
    }
    assert!(helpers::sent(&world).iter().all(|body| !offers(body, "delegate")));
    desk.close();
}

fn somebody_decides_about_each_helper_of_a_host() {
    let world = helped();
    let mut desk = desk(&world, nothing(), &PLAIN);
    let run = desk.start(json!({"prompt": "Work it out.", "delegation": "ask"}));
    let asked = desk.until("approval_required");
    assert_eq!(
        (&asked["kind"], &asked["role"], &asked["task"]),
        (&json!("delegation"), &json!("explorer"), &json!("Find the PART."))
    );
    assert_eq!(ends(&mut desk, &run)["code"], "approval_required");
    assert_eq!(status(&mut desk, &run)["approval"], asked["approval"]);
    // To look at who has helped asks nobody, and nobody has.
    assert_eq!(desk.call(json!({"op": "helpers", "run": run}))["helpers"], json!([]));
    assert_eq!(helpers::from(&world, Who::Explorer).len(), 0);
    assert_eq!(desk.refusal(json!({"op": "approve", "run": run, "approval": "a000000000000"})), "approval_outdated");
    let approved = desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    assert_eq!(
        (&approved["state"], &approved["settings"]["delegation"]),
        (&json!("active"), &json!("ask")),
        "{approved}"
    );
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    let listed = desk.call(json!({"op": "helpers", "run": run}));
    let one = &listed["helpers"][0];
    assert_eq!(
        (&one["role"], &one["state"], &one["read_by_model"]),
        (&json!("explorer"), &json!("finished"), &json!(true)),
        "{listed}"
    );
    assert_eq!((&one["usage"]["requests"], &listed["checked"]), (&json!(1), &json!(false)));
    let report = desk.call(json!({"op": "report", "run": run, "helper": one["helper"]}));
    assert_eq!((&report["text"], &report["complete"]), (&json!("The PART is 7."), &json!(true)));
    assert_eq!(desk.refusal(json!({"op": "report", "run": run, "helper": "explorer 9"})), "unknown_helper");
    // A no is an answer as well, and the question goes on without anybody.
    let run = desk.start(json!({"prompt": "Work on something else.", "delegation": "ask"}));
    let asked = desk.until("approval_required");
    ends(&mut desk, &run);
    desk.call(json!({"op": "reject", "run": run, "approval": asked["approval"]}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(helpers::from(&world, Who::Explorer).len(), 1);
    desk.close();
}

fn helpers_use_what_the_question_may_use() {
    let world = helped();
    let mut desk = desk(&world, nothing(), &PLAIN);
    let run = desk.start(json!({"prompt": "Work it out.", "delegation": "auto", "limits": {"requests": 5}}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    let usage = desk.call(json!({"op": "usage", "run": run}));
    assert_eq!((&usage["requests"], world.questions().len()), (&json!(4), 4), "{usage}");
    // With one less somebody is left out, whoever that is.
    let run = desk.start(json!({"prompt": "Work on that.", "delegation": "auto", "limits": {"requests": 2}}));
    let end = ends(&mut desk, &run);
    assert_ne!(end["reason"], "answered", "{end}");
    assert_eq!(world.questions().len(), 6);
    desk.close();
}

fn a_helper_of_a_host_can_be_stopped_and_does_not_begin_again() {
    let gate = Gate::new();
    let held = gate.clone();
    let made = AtomicUsize::new(0);
    let world = experiments::play(move |dialect, body, reply| {
        let seen = read(dialect, body);
        if seen.who != Who::Lead {
            held.hold();
            return dialect.play(reply, &Turn { text: &["Too late."], tokens: (10, 2), ..Turn::default() });
        }
        let number = made.fetch_add(1, Ordering::SeqCst);
        let calls: &'static [(&'static str, &'static str, &'static [&'static str])] = match seen.results.len() {
            0 => &[(
                "c1",
                "delegate",
                &[r#"{"role":"explorer","task":"Find the PART.","files":[],"stands_alone":false}"#],
            )],
            1 => &[("c2", "wait_agent", &["{}"])],
            _ => &[],
        };
        let text: &'static [&'static str] = if calls.is_empty() { &["Without it."] } else { &[] };
        assert!(number < 9);
        dialect.play(reply, &Turn { text, calls, tokens: (10, 2) });
    });
    let mut desk = desk(&world, nothing(), &PLAIN);
    let run = desk.start(json!({"prompt": "Work it out.", "delegation": "auto"}));
    gate.reached(1);
    assert_eq!(desk.call(json!({"op": "stop_helper", "run": run}))["state"], "stopping");
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    gate.open();
    let listed = desk.call(json!({"op": "helpers", "run": run}));
    assert_eq!(listed["helpers"][0]["state"], "ended", "{listed}");
    desk.close();
    // Another session finds the same, and nobody begins because of that.
    let before = world.questions().len();
    let mut desk = again(&world, nothing(), &PLAIN, &[]);
    assert_eq!(desk.call(json!({"op": "helpers", "run": run}))["helpers"], listed["helpers"]);
    assert_eq!(desk.refusal(json!({"op": "stop_helper", "run": run})), "not_active");
    desk.close();
    assert_eq!(world.questions().len(), before);
}

fn a_review_is_a_question_that_somebody_has_asked_for() {
    let world = helpers::world("off", |read| match read.who {
        Who::Reviewer => say("Verdict: no objection\nChecked: all of it."),
        _ if read.words.last().is_some_and(|last| last.contains("Work")) => {
            say("The answer is 12, because 3 · 4 = 12. ".repeat(20))
        }
        _ if read.results.is_empty() => Reply_(String::new(), vec![delegate("reviewer", ""), wait()]),
        _ => say("Somebody has looked at it."),
    });
    let mut desk = desk(&world, nothing(), &PLAIN);
    let accepted = desk.call(json!({"op": "start", "prompt": "Work it out."}));
    ends(&mut desk, accepted["run"].as_str().unwrap());
    let before = world.questions().len();
    let review =
        desk.call(json!({"op": "review", "conversation": accepted["conversation"], "limits": {"requests": 8}}));
    assert_eq!((&review["event"], &review["settings"]["review"]), (&json!("accepted"), &json!(true)), "{review}");
    assert_eq!(review["settings"]["limits"]["requests"], 8);
    let run = review["run"].as_str().unwrap();
    ends(&mut desk, run);
    assert!(world.questions().len() > before);
    let listed = desk.call(json!({"op": "helpers", "run": run}));
    let one = &listed["helpers"][0];
    assert_eq!((&one["role"], &one["verdict"]), (&json!("reviewer"), &json!("no_objection")), "{listed}");
    assert_eq!(listed["checked"], false);
    desk.close();
}

fn a_question_is_bound_to_what_the_user_had_before_them() {
    let world = world(&[|_| says("About what you have selected."), |_| says("About the new one.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let revision = desk.project.document("main.tex").revision();
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let bound = |prompt: &str, revision: &str| {
        json!({"op": "start", "prompt": prompt, "workspace": workspace, "selection": "sel-1", "effort": "low",
            "expects": [{"document": "main.tex", "revision": revision}]})
    };
    let accepted = desk.call(bound("What is this?", &revision));
    let settings = &accepted["settings"];
    assert_eq!((&settings["effort"], &settings["auth"]), (&json!("low"), &json!("api_key")), "{accepted}");
    assert_eq!(
        (&settings["workspace"]["permission"], settings["limits"]["requests"].is_u64()),
        (&json!("read_only"), true)
    );
    assert_eq!(ends(&mut desk, accepted["run"].as_str().unwrap())["reason"], "answered");
    // Somebody types before the next one gets here.
    desk.project.document("main.tex").human("nilpotent", "a unit");
    let run = desk.start(bound("And this?", &revision));
    assert_eq!(ends(&mut desk, &run)["code"], "input_changed");
    assert_eq!(world.questions().len(), 1, "the model was asked about something that nobody had meant");
    // It is still the same, so without a word it waits again.
    let resume = json!({"op": "resume", "run": run, "workspace": workspace});
    assert_eq!(desk.call(resume.clone())["state"], "active");
    assert_eq!(ends(&mut desk, &run)["code"], "input_changed");
    let mut resume = resume;
    resume["expects"] = json!([{"document": "main.tex", "revision": desk.project.document("main.tex").revision()}]);
    desk.call(resume);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
}

fn a_queued_question_keeps_to_what_it_was_given() {
    let world =
        helpers::world("off", |read| say(if read.words.last().unwrap().contains("first") { "One." } else { "Two." }));
    let mut desk = desk(&world, nothing(), &PLAIN);
    let first = desk.call(json!({"op": "start", "prompt": "The first."}));
    ends(&mut desk, first["run"].as_str().unwrap());
    let queue = json!({"op": "queue", "conversation": first["conversation"], "prompt": "The second.", "effort": "low",
        "delegation": "ask"});
    let queued = desk.call(queue.clone());
    assert_eq!((&queued["state"], &queued["settings"]["effort"]), (&json!("held"), &json!("low")), "{queued}");
    desk.close();
    // Nobody here has said on what terms it may go on.
    let mut desk = again(&world, nothing(), &PLAIN, &[]);
    let run = queued["run"].as_str().unwrap();
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run})), "grants_required");
    let resumed = desk.call(json!({"op": "resume", "run": run, "delegation": "ask"}));
    assert_eq!(
        (&resumed["settings"]["delegation"], &resumed["settings"]["effort"]),
        (&json!("ask"), &json!("low")),
        "{resumed}"
    );
    assert_eq!(ends(&mut desk, run)["reason"], "answered");
    desk.close();
    let body = helpers::sent(&world).pop().unwrap();
    assert!(offers(&body, "delegate"));
    assert_eq!(body["reasoning"]["effort"], "low");
}

fn a_question_that_waits_goes_on_only_in_its_own_project() {
    let world = world(&[|_| says("Without one."), |_| says("In there.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let first = desk.call(json!({"op": "start", "prompt": "Hello."}));
    ends(&mut desk, first["run"].as_str().unwrap());
    let revision = desk.project.document("main.tex").revision();
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let queued = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "What is this?",
        "workspace": workspace, "expects": [{"document": "main.tex", "revision": revision}]}));
    assert_eq!(queued["settings"]["workspace"]["project"], "p-synthetic", "{queued}");
    let run = queued["run"].as_str().unwrap();
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run})), "grants_required");
    let other = json!({"project": "p-other", "permission": "read_only"});
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run, "workspace": other})), "project_changed");
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run, "web": "live"})), "web_sealed");
    desk.project.document("main.tex").human("nilpotent", "a unit");
    desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
    assert_eq!(ends(&mut desk, run)["code"], "input_changed");
    let revision = desk.project.document("main.tex").revision();
    desk.call(json!({"op": "resume", "run": run, "workspace": workspace,
        "expects": [{"document": "main.tex", "revision": revision}]}));
    assert_eq!(ends(&mut desk, run)["reason"], "answered");
    desk.close();
    assert_eq!(world.questions().len(), 2);
}

fn nobody_gets_around_the_look_at_the_documents() {
    let world = world(&[|_| says("Never.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let revision = desk.project.document("main.tex").revision();
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let run = desk.start(json!({"prompt": "What is this?", "workspace": workspace,
        "expects": [{"document": "main.tex", "revision": revision}]}));
    // Somebody pauses while Lemma asks, and types as well.
    let asked = desk.request("read_changes");
    desk.project.document("main.tex").human("nilpotent", "a unit");
    desk.call(json!({"op": "pause", "run": run}));
    desk.answer(&asked);
    assert_eq!(ends(&mut desk, &run)["event"], "paused");
    desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
    assert_eq!(ends(&mut desk, &run)["code"], "input_changed");
    desk.close();
    assert_eq!(world.questions().len(), 0);
}

fn each_question_has_the_effort_that_the_host_was_told() {
    let world = world(&[|_| says("One."), |_| says("Two."), |_| says("Three.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let first = desk.call(json!({"op": "start", "prompt": "The first.", "effort": "low"}));
    ends(&mut desk, first["run"].as_str().unwrap());
    let mut queue = |effort: Option<&str>| {
        let queued = desk.call(
            json!({"op": "queue", "conversation": first["conversation"], "prompt": "The next.", "effort": effort}),
        );
        (queued["run"].as_str().unwrap().to_owned(), queued["settings"]["effort"].clone())
    };
    let (second, third) = (queue(Some("high")), queue(None));
    assert_eq!((&second.1, &third.1), (&json!("high"), &json!("low")));
    for (run, effort) in [second, third] {
        assert_eq!(desk.call(json!({"op": "resume", "run": run}))["settings"]["effort"], effort);
        ends(&mut desk, &run);
    }
    desk.close();
    let efforts: Vec<_> = helpers::sent(&world).iter().map(|body| body["reasoning"]["effort"].clone()).collect();
    assert_eq!(efforts, ["low", "high", "low"]);
}

fn a_queued_question_never_gets_what_was_taken_back() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = helpers::world("off", move |read| {
        if read.words.last().unwrap().contains("first") {
            held.hold();
            return say("One.");
        }
        if read.results.is_empty() {
            return Reply_(String::new(), vec![delegate("explorer", "Go on anyway.")]);
        }
        assert_eq!(read.results[0], "There is no such tool.");
        say("Two.")
    });
    let mut desk = desk(&world, nothing(), &PLAIN);
    let first = desk.call(json!({"op": "start", "prompt": "The first.", "delegation": "auto"}));
    gate.reached(1);
    let queue =
        json!({"op": "queue", "conversation": first["conversation"], "prompt": "The second.", "delegation": "auto"});
    let queued = desk.call(queue);
    assert_eq!(queued["state"], "queued", "{queued}");
    desk.call(json!({"op": "set_delegation", "run": first["run"], "delegation": "off"}));
    gate.open();
    assert_eq!(ends(&mut desk, queued["run"].as_str().unwrap())["reason"], "answered");
    desk.close();
    assert!(offers(&helpers::sent(&world)[0], "delegate"));
    assert_eq!(helpers::from(&world, Who::Explorer).len(), 0);
}

fn a_host_makes_moves_and_deletes_documents() {
    const SCRIPT: &[Step] = &[
        |_| calls("create_document", json!({"name": "proof.tex", "kind": "tex", "text": "Since x^2 = 0."})),
        |seen| {
            let revision = seen.revision();
            calls("move_document", json!({"document": "proof.tex", "revision": revision, "name": "parts/proof.tex"}))
        },
        |_| calls("create_document", json!({"name": "proof.lean", "kind": "text", "text": "#eval 1"})),
        |seen| {
            assert!(seen.last().contains("only the user"), "{}", seen.last());
            calls("read_document", json!({"document": "main.tex", "start": 0}))
        },
        |seen| calls("delete_document", json!({"document": "main.tex", "revision": seen.revision()})),
        |_| says("The proof has a file of its own now."),
    ];
    let world = world(SCRIPT);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    let run = desk.start(json!({"prompt": "Tidy up.", "workspace": workspace}));
    // Whatever else is allowed, somebody has to agree to this.
    let asked = desk.until("approval_required");
    assert_eq!(asked["operations"][0]["tool"], "delete_document", "{asked}");
    ends(&mut desk, &run);
    assert!(desk.project.documents.contains_key("main.tex"));
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(desk.project.documents.keys().collect::<Vec<_>>(), ["parts/proof.tex"]);
    assert_eq!(desk.project.effects.len(), 3);
    desk.close();
}

fn a_new_document_whose_end_got_lost_is_made_once() {
    const SCRIPT: &[Step] = &[
        |_| calls("create_document", json!({"name": "proof.tex", "kind": "tex", "text": "Since x^2 = 0."})),
        |seen| {
            assert!(seen.hears("proof.tex"));
            says("It is there.")
        },
    ];
    let world = world(SCRIPT);
    let mut desk = desk(&world, nothing(), &PLAIN);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    let run = desk.start(json!({"prompt": "Write it down.", "workspace": workspace}));
    let request = desk.request("create_document");
    // It happens, and then nobody is there any more who could hear that.
    desk.project.answer(&request);
    let project = desk.leave();
    let mut desk = again(&world, project, &PLAIN, &[]);
    desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(desk.project.effects.len(), 1);
    desk.close();
}

fn a_host_deletes_a_conversation_with_everybody_in_it() {
    let world = helped();
    let mut desk = desk(&world, nothing(), &PLAIN);
    let accepted = desk.call(json!({"op": "start", "prompt": "Work it out.", "delegation": "auto"}));
    ends(&mut desk, accepted["run"].as_str().unwrap());
    let helper = desk.call(json!({"op": "helpers", "run": accepted["run"]}))["helpers"][0]["conversation"].clone();
    let deleted = desk.call(json!({"op": "delete", "conversation": accepted["conversation"]}));
    assert_eq!((&deleted["event"], &deleted["unresolved"]), (&json!("deleted"), &json!(0)), "{deleted}");
    for conversation in [&accepted["conversation"], &helper] {
        assert_eq!(desk.refusal(json!({"op": "history", "conversation": conversation})), "unknown_conversation");
    }
    assert_eq!(desk.refusal(json!({"op": "helpers", "run": accepted["run"]})), "unknown_run");
    assert_eq!(desk.call(json!({"op": "list"}))["conversations"], json!([]));
    assert_eq!(desk.refusal(json!({"op": "delete", "conversation": accepted["conversation"]})), "unknown_conversation");
    desk.close();
}

fn a_host_keeps_its_key_and_never_hears_it() {
    let world = world(&[|_| says("Yes."), |_| says("Yes again.")]);
    let mut desk = again(&world, nothing(), &PLAIN, &[]);
    world.forget("host-studio/openai");
    world.accesses();
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x"})), "api_key_required");
    assert_eq!(desk.refusal(json!({"op": "set_key", "key": "no key at all"})), "key_unusable");
    let set = desk.call(json!({"op": "set_key", "key": NEW_KEY}));
    assert_eq!(set["event"], "accounts", "{set}");
    let accepted = desk.call(json!({"op": "start", "prompt": "Is it?"}));
    ends(&mut desk, accepted["run"].as_str().unwrap());
    // Another key is another payer, and nobody takes the place of the first one by accident.
    desk.call(json!({"op": "set_key", "key": OTHER_KEY}));
    let more = json!({"op": "start", "conversation": accepted["conversation"], "prompt": "And now?"});
    assert_eq!(desk.refusal(more), "payer_changed");
    desk.call(json!({"op": "remove_key"}));
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x"})), "api_key_required");
    let said: String = desk.log.iter().map(Value::to_string).collect();
    assert!(!said.contains(NEW_KEY) && !said.contains(OTHER_KEY));
    desk.close();
    assert_eq!(world.questions()[0].header("authorization"), format!("Bearer {NEW_KEY}"));
    assert!(
        world.accesses().iter().all(|access| access.ends_with(" host-studio/openai")),
        "somebody else's key was touched"
    );
}

#[cfg(feature = "chatgpt")]
pub fn browse(world: &World, person: &Person) {
    let path = world.scratch.path().join("browser");
    artifacts::wait("somebody has to sign in", || path.exists());
    let address = fs::read_to_string(&path).unwrap();
    fs::remove_file(&path).unwrap();
    visit(&world.issuer.authorize(&address, person));
}

#[cfg(feature = "chatgpt")]
fn no_host_has_a_plan_unless_it_was_started_for_that() {
    // Somebody is signed in on the command line, and that is nobody else's business.
    let world = world(&[|_| says("Yes.")]);
    let mut desk = desk(&world, nothing(), &PLAIN);
    for command in [json!({"op": "sign_in"}), json!({"op": "start", "prompt": "x", "auth": "chatgpt"})] {
        assert_eq!(desk.refusal(command), "auth_not_allowed");
    }
    let accounts = desk.call(json!({"op": "accounts"}));
    assert_eq!(
        (&accounts["methods"], &accounts["accounts"]["chatgpt"]),
        (&json!(["api_key"]), &json!({"state": "off"}))
    );
    desk.close();
    assert!(world.questions().is_empty());
}

#[cfg(feature = "chatgpt")]
const PLAN: &[&str] = &["--allow-chatgpt", "Synthetic Studio"];

#[cfg(feature = "chatgpt")]
fn somebody_signs_in_for_a_host_and_the_plan_pays() {
    let world = world(&[|_| says("From the plan."), |_| says("And again."), |_| says("From the key.")]);
    let mut desk = desk_with(&world, nothing(), &PLAIN, PLAN);
    world.accesses();
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x", "auth": "chatgpt"})), "signed_out");
    let id = desk.send(json!({"op": "sign_in"}));
    assert_eq!(desk.next()["state"], "started");
    browse(&world, &Person::new("grace"));
    let done = desk.until("done");
    assert_eq!((&done["chore"], done["code"].is_null()), (&json!(id), true), "{done}");
    let accepted = desk.call(json!({"op": "start", "prompt": "Is it?", "auth": "chatgpt"}));
    assert_eq!(
        (&accepted["auth"], &accepted["settings"]["auth"]),
        (&json!("chatgpt"), &json!("chatgpt")),
        "{accepted}"
    );
    assert_eq!(ends(&mut desk, accepted["run"].as_str().unwrap())["reason"], "answered");
    // It goes on as it was, and only a word about it changes who pays.
    let more = |auth: Option<&str>, payer: Option<&Value>| json!({"op": "start", "conversation": accepted["conversation"], "prompt": "And now?", "auth": auth, "payer": payer});
    let next = desk.call(more(None, None));
    assert_eq!(next["auth"], "chatgpt", "{next}");
    ends(&mut desk, next["run"].as_str().unwrap());
    assert_eq!(desk.refusal(more(Some("api_key"), None)), "payer_changed");
    let payer = desk.call(json!({"op": "list"}))["payer"].clone();
    let other = desk.call(more(Some("api_key"), Some(&payer)));
    assert_eq!(other["auth"], "api_key", "{other}");
    ends(&mut desk, other["run"].as_str().unwrap());
    // What was paid with the plan stays like that, whoever asks about it later.
    let usage = desk.call(json!({"op": "usage", "run": accepted["run"]}));
    assert_eq!((&usage["auth"], &usage["requests"]), (&json!("chatgpt"), &json!(1)), "{usage}");
    let now = status(&mut desk, accepted["run"].as_str().unwrap());
    assert_eq!(
        (&now["settings"]["auth"], &now["settings"]["payer"]),
        (&json!("chatgpt"), &accepted["settings"]["payer"]),
        "{now}"
    );
    let done_ = done_out(&mut desk);
    assert_eq!(done_["code"], Value::Null, "{done_}");
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x", "auth": "chatgpt"})), "signed_out");
    // Somebody else can sign in after that, and is somebody else.
    desk.send(json!({"op": "sign_in", "other": true}));
    browse(&world, &Person::new("ada"));
    let done = desk.until("done");
    let (state, payer) =
        (&done["result"]["accounts"]["chatgpt"]["state"], &done["result"]["accounts"]["chatgpt"]["payer"]);
    assert!(state == "ready" && *payer != accepted["settings"]["payer"], "{done}");
    // A Lemma that is started without plans still knows what has become of a question.
    let first = desk.talk.iter().find(|(_, line)| line["id"] == accepted["id"]).unwrap().1.clone();
    desk.close();
    let mut desk = again(&world, nothing(), &PLAIN, &[]);
    desk.host.send(&first.to_string());
    let repeated = desk.next();
    assert_eq!((&repeated["run"], &repeated["auth"]), (&accepted["run"], &json!("chatgpt")), "{repeated}");
    desk.close();
    let paid: Vec<_> =
        world.questions().iter().map(|one| one.header("authorization") == format!("Bearer {HOST_KEY}")).collect();
    assert_eq!(paid, [false, false, true]);
    assert!(!world.accesses().iter().any(|access| access.contains(" cli/")), "the command line has paid for a host");
}

#[cfg(feature = "chatgpt")]
fn done_out(desk: &mut Desk) -> Value {
    done(desk, json!({"op": "sign_out"}))
}

#[cfg(feature = "chatgpt")]
fn a_plan_that_is_switched_off_pays_for_nothing_more() {
    const SCRIPT: &[Step] =
        &[|_| calls("read_document", json!({"document": "main.tex", "start": 0})), |_| says("It went on.")];
    let world = world(SCRIPT);
    let mut desk = desk_with(&world, nothing(), &PLAIN, PLAN);
    desk.send(json!({"op": "sign_in"}));
    browse(&world, &Person::new("grace"));
    desk.until("done");
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let run = desk.start(json!({"prompt": "Read it.", "auth": "chatgpt", "workspace": workspace}));
    let request = desk.request("read_document");
    assert_eq!(desk.call(json!({"op": "disable_chatgpt"}))["methods"], json!(["api_key"]));
    desk.answer(&request);
    let end = ends(&mut desk, &run);
    assert_ne!(end["reason"], "answered", "{end}");
    assert_eq!(world.questions().len(), 1, "a plan has paid after it was switched off");
    for command in [
        json!({"op": "start", "prompt": "x", "auth": "chatgpt"}),
        json!({"op": "resume", "run": run, "workspace": workspace}),
    ] {
        assert_eq!(desk.refusal(command), "auth_not_allowed");
    }
    desk.close();
}

#[cfg(feature = "chatgpt")]
fn a_sign_in_can_be_called_off() {
    let world = world(&[]);
    let mut desk = desk_with(&world, nothing(), &PLAIN, PLAN);
    let id = desk.send(json!({"op": "sign_in"}));
    assert_eq!(desk.next()["state"], "started");
    assert_eq!(desk.refusal(json!({"op": "sign_out"})), "busy");
    desk.call(json!({"op": "cancel", "chore": id}));
    assert_eq!(desk.until("done")["code"], "cancelled");
    // Whoever switches plans off ends it as well.
    desk.send(json!({"op": "sign_in"}));
    assert_eq!(desk.next()["state"], "started");
    desk.call(json!({"op": "disable_chatgpt"}));
    // That can be over before the host hears that plans are off.
    let is_over = |desk: &Desk| desk.log.iter().filter(|event| event["event"] == "done").count() == 2;
    while !is_over(&desk) {
        desk.next();
    }
    assert!(desk.log.iter().any(|event| event["event"] == "done" && event["code"] == "auth_not_allowed"));
    desk.close();
    let mut desk = again(&world, nothing(), &PLAIN, PLAN);
    // Whoever leaves does not have to wait for anybody else.
    desk.send(json!({"op": "sign_in"}));
    assert_eq!(desk.next()["state"], "started");
    desk.leave();
}

/// The old refresh token is used up by then. Without the new one this would be the end of the session.
#[cfg(feature = "chatgpt")]
fn leaving_during_a_renewal_keeps_the_plan_of_a_host() {
    let world = world(&[|_| says("After that.")]);
    let mut desk = desk_with(&world, nothing(), &PLAIN, PLAN);
    desk.send(json!({"op": "sign_in"}));
    browse(&world, &Person { expires_in: 60, ..Person::new("grace") });
    desk.until("done");
    let gate = Gate::new();
    let held = gate.clone();
    world.issuer.intercept(move |request, _| {
        if request.path == TOKEN {
            held.hold();
        }
        false
    });
    let run = desk.start(json!({"prompt": "Is it?", "auth": "chatgpt"}));
    gate.reached(1);
    desk.send(json!({"op": "shutdown"}));
    ends(&mut desk, &run);
    gate.open();
    desk.leave();
    world.issuer.stop_intercepting();
    let mut desk = again(&world, nothing(), &PLAIN, PLAN);
    let run = desk.start(json!({"prompt": "And now?", "auth": "chatgpt"}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    let renewals = world.issuer.forms(TOKEN).iter().filter(|form| form["grant_type"] == "refresh_token").count();
    assert_eq!((renewals, world.questions().len()), (1, 1));
}

/// A world in which programs run.
pub fn able(script: &'static [Step]) -> World {
    with_pack(world(script))
}

fn python(code: &str, inputs: &[&str], outputs: &[&str]) -> workspace::Say {
    let outputs: Vec<_> = outputs.iter().map(|name| json!({"name": name, "megabytes": 1})).collect();
    calls("run_python", json!({"code": code, "packages": [], "inputs": inputs, "outputs": outputs, "seconds": 60}))
}

pub fn result(seen: &Seen, at: usize) -> Value {
    serde_json::from_str(&seen.results()[at]).unwrap_or_else(|_| panic!("{}", seen.results()[at]))
}

fn programs(permission: &str) -> Value {
    json!({"permission": permission, "keep": true})
}

fn a_host_hears_when_something_was_said_if_it_wants_to() {
    let world = workspace::world(&[|_| says("Yes."), |_| says("Still yes.")]);
    let mut desk = desk(&world, nothing(), &[&PLAIN[..], &["timing"]].concat());
    let started = desk.call(json!({"op": "start", "prompt": "Is it?"}));
    let (run, conversation) = (started["run"].as_str().unwrap(), started["conversation"].clone());
    let end = ends(&mut desk, run);
    assert!(end["worked_ms"].as_i64().is_some_and(|worked| (0..600_000).contains(&worked)), "{end}");
    let text = desk.log.iter().find(|event| event["event"] == "text").unwrap().clone();
    let at = text["at"].as_i64().unwrap();
    // It is still there when somebody comes back, and the same.
    let history = json!({"op": "history", "conversation": conversation});
    let all = desk.call(history.clone());
    let events = all["events"].as_array().unwrap();
    let one = |kind: &str| events.iter().find(|event| event["event"] == kind).unwrap();
    let asked = one("accepted")["asked"].as_i64().unwrap();
    assert!(asked > 1_700_000_000_000 && asked <= at, "{asked} {at}");
    assert_eq!((&one("text")["at"], &one("finished")["worked_ms"]), (&json!(at), &end["worked_ms"]));
    desk.close();
    // Nobody else hears of it in what comes from here on.
    let mut desk = again(&world, nothing(), &PLAIN, &[]);
    let run = desk.start(json!({"prompt": "And now?"}));
    assert_eq!(ends(&mut desk, &run)["worked_ms"], json!(null));
    assert!(desk.log.iter().all(|event| event["event"] != "text" || event["at"].is_null()));
    let all = desk.call(history);
    assert!(all["events"].as_array().unwrap().iter().all(|event| event["asked"].is_null()), "{all}");
    desk.close();
}

const DRAWS: &str = r#"
import json, sys
picture, first, second = sys.argv[1:]
open(picture, "w").write('<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>')
def figure(y):
    return {"figure": 1, "static": "a.svg", "source": "observed", "plot": {"x": {"label": "step"}, "y": {"scale": "log"},
        "series": [{"name": "residual", "draw": "both", "x": [0, 1, 2], "y": y}]}}
json.dump(figure([1, None, 0.01]), open(first, "w"))
json.dump(figure([1, None, float("nan")]), open(second, "w"))
"#;

fn a_host_that_draws_gets_data_that_was_looked_at() {
    const SCRIPT: &[Step] = &[
        |seen| {
            assert!(!seen.hears("This application shows figures itself"));
            says("Programs are off.")
        },
        |seen| {
            assert!(seen.hears("This application shows figures itself"));
            python(DRAWS, &[], &["a.svg", "a.figure.json", "b.figure.json"])
        },
        |seen| {
            let made = result(seen, 0);
            let figures = made["figures"].as_array().unwrap_or_else(|| panic!("{made}"));
            let [good, bad] = &figures[..] else { panic!("{made}") };
            assert_eq!((&good["name"], &good["can_be_shown"]), (&json!("a.figure.json"), &json!(true)), "{made}");
            assert_eq!(good["id"], *artifacts::kept(&made, "a.figure.json"));
            assert_eq!(bad["can_be_shown"], false);
            assert!(bad["why"].as_str().unwrap().contains("null for a missing value"), "{made}");
            // It is said once.
            assert_eq!(seen.body_text().matches("This application shows figures itself").count(), 1);
            says("Here it is.")
        },
        |seen| {
            assert!(!seen.hears("This application shows figures itself"));
            python(DRAWS, &[], &["a.svg", "a.figure.json", "b.figure.json"])
        },
        |seen| {
            let made = result(seen, 0);
            assert!(made["figures"].is_null() && made["kept"].as_array().unwrap().len() == 3, "{made}");
            says("Three files.")
        },
    ];
    let world = able(SCRIPT);
    let mut first = desk(&world, nothing(), &[&MORE[..], &["plots"]].concat());
    let started = first.call(json!({"op": "start", "prompt": "Anything?"}));
    ends(&mut first, started["run"].as_str().unwrap());
    let next = first.call(json!({"op": "start", "prompt": "Show it.", "conversation": started["conversation"],
        "computation": programs("auto")}));
    assert_eq!(ends(&mut first, next["run"].as_str().unwrap())["event"], "finished");
    first.close();
    // Whoever does not draw gets what everybody got before.
    let mut second = again(&world, nothing(), &MORE, &[]);
    let run = second.start(json!({"prompt": "Show it.", "computation": programs("auto")}));
    assert_eq!(ends(&mut second, &run)["event"], "finished");
    second.close();
}

fn nothing_runs_for_a_host_before_somebody_has_said_so() {
    const SCRIPT: &[Step] = &[
        |seen| {
            assert!(!seen.hears("run_python"));
            python("print(1)", &[], &[])
        },
        |_| says("Then not."),
        |_| says("Nor now."),
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let services = desk.call(json!({"op": "services"}));
    assert_eq!(services["computation"]["state"], "ready", "{services}");
    let run = desk.start(json!({"prompt": "Count."}));
    let end = ends(&mut desk, &run);
    assert_eq!(end["event"], "finished", "{end}");
    let run = desk.start(json!({"prompt": "Count.", "computation": {"permission": "read_only"}}));
    ends(&mut desk, &run);
    for wrong in [
        json!({"permission": "auto", "seconds": 0}),
        json!({"permission": "auto", "inputs": ["../secrets"]}),
        json!({"permission": "auto", "network": true}),
        json!({"permission": "auto", "keep_large": true}),
    ] {
        assert_eq!(
            desk.refusal(json!({"op": "start", "prompt": "x", "computation": wrong})),
            "invalid_request",
            "{wrong}"
        );
    }
    desk.close();
    assert!(!world.home().join("compute/runs").exists());
}

fn somebody_sees_a_program_of_a_host_before_it_runs() {
    const SCRIPT: &[Step] = &[
        |_| python("print(6 * 7)", &[], &[]),
        |seen| {
            assert_eq!(result(seen, 0)["stdout"], "42\n");
            python("print(7 * 7)", &[], &[])
        },
        |seen| {
            assert!(seen.last().contains("has said no"), "{}", seen.last());
            says("42, and the other one nobody wanted.")
        },
        |_| python("print(8 * 8)", &[], &[]),
        |_| says("Nobody was asked."),
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let run = desk.start(json!({"prompt": "Count.", "computation": programs("ask")}));
    let asked = desk.until("approval_required");
    assert_eq!((&asked["kind"], &asked["language"]), (&json!("computation"), &json!("Python")), "{asked}");
    assert_eq!(asked["operations"][0]["arguments"]["code"], "print(6 * 7)");
    assert_eq!(asked["limits"]["seconds"], 60);
    assert_eq!(ends(&mut desk, &run)["code"], "approval_required");
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    // The next one is another program, so the first yes says nothing about it, and the first name is worth nothing.
    let next = desk.until("approval_required");
    assert_ne!(next["approval"], asked["approval"]);
    ends(&mut desk, &run);
    assert_eq!(desk.refusal(json!({"op": "approve", "run": run, "approval": asked["approval"]})), "approval_outdated");
    desk.call(json!({"op": "reject", "run": run, "approval": next["approval"]}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    // What somebody was asked before Lemma was closed has to be asked again.
    let run = desk.start(json!({"prompt": "Count more.", "computation": programs("ask")}));
    let asked = desk.until("approval_required");
    ends(&mut desk, &run);
    desk.close();
    let mut desk = again(&world, nothing(), &MORE, &[]);
    assert_eq!(desk.refusal(json!({"op": "approve", "run": run, "approval": asked["approval"]})), "approval_outdated");
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run})), "grants_required");
    desk.call(json!({"op": "resume", "run": run, "computation": {"permission": "read_only"}}));
    assert_eq!(ends(&mut desk, &run)["event"], "finished");
    desk.close();
    is_quiet();
}

fn a_yes_is_only_for_what_was_shown() {
    const SCRIPT: &[Step] = &[
        |_| {
            let code = "print(6 * 7)";
            calls("run_python", json!({"code": code, "packages": [], "inputs": [], "outputs": [], "seconds": 900}))
        },
        |seen| {
            assert_eq!(result(seen, 0)["stdout"], "42\n");
            says("42.")
        },
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let run = desk.start(json!({"prompt": "Count.", "web": "live", "computation": programs("ask")}));
    let first = desk.until("approval_required");
    assert_eq!(first["limits"]["seconds"], 300, "more than the host allows");
    let first = first["approval"].clone();
    ends(&mut desk, &run);
    let approve = |approval: &Value| json!({"op": "approve", "run": run, "approval": approval});
    // What it may use is not what somebody has looked at any more.
    let more = json!({"permission": "ask", "keep": true, "seconds": 3600});
    desk.call(json!({"op": "set_computation", "run": run, "computation": more}));
    assert_eq!(desk.refusal(approve(&first)), "approval_outdated");
    assert!(status(&mut desk, &run)["approval"].is_null());
    desk.call(json!({"op": "resume", "run": run, "web": "live", "computation": more}));
    let second = desk.until("approval_required");
    assert_eq!(second["limits"]["seconds"], 900);
    let second = second["approval"].clone();
    ends(&mut desk, &run);
    let mut other = approve(&second);
    other["computation"] = json!({"permission": "ask", "keep": true, "memory_gb": 1});
    assert_eq!(desk.refusal(other), "approval_outdated");
    // To take back the web takes nothing else back.
    desk.call(json!({"op": "revoke_web", "run": run}));
    assert_eq!(status(&mut desk, &run)["settings"]["web"], "off");
    assert_eq!(desk.call(approve(&second))["state"], "active");
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    assert_eq!(world.questions().len(), 2);
    is_quiet();
}

fn a_helper_loses_what_the_question_loses() {
    let item = Arc::new(std::sync::Mutex::new(String::new()));
    let (named, gate) = (item.clone(), Gate::new());
    let held = gate.clone();
    let world = with_pack(helpers::world("off", move |read| {
        let item = named.lock().unwrap().clone();
        let reads = json!({"code": "import sys\nprint(open(sys.argv[1]).read())", "packages": [], "inputs": [item],
            "outputs": [], "seconds": 30});
        match (read.who, read.results.len()) {
            (Who::Lead, 0) => {
                let task = json!({"role": "explorer", "task": "Read it.", "files": [item], "stands_alone": false});
                Reply_(String::new(), vec![("delegate", task)])
            }
            (Who::Lead, 1) => Reply_(String::new(), vec![wait()]),
            (Who::Lead, _) => say("Nobody has read it."),
            (_, 0) => Reply_(String::new(), vec![("run_python", reads)]),
            (_, 1) => {
                assert!(read.results[0]["stdout"].to_string().contains("PRIVATE"), "{}", read.results[0]);
                held.hold();
                Reply_(String::new(), vec![("run_python", reads)])
            }
            _ => {
                assert!(read.results[1].to_string().starts_with("\"Not run."), "{}", read.results[1]);
                say("I have read it once.")
            }
        }
    }));
    let mut desk = desk(&world, nothing(), &MORE);
    *item.lock().unwrap() = bring(&mut desk, b"PRIVATE", "notes.txt")["result"]["item"].as_str().unwrap().into();
    let given = json!({"permission": "auto", "inputs": [*item.lock().unwrap()]});
    let first = desk.call(json!({"op": "start", "prompt": "Work.", "delegation": "auto", "computation": given}));
    let run = first["run"].as_str().unwrap();
    gate.reached(1);
    // Nobody gets to what is there for somebody else by naming it.
    let listed = desk.call(json!({"op": "helpers", "run": run}));
    let hidden = json!({"op": "delete", "conversation": listed["helpers"][0]["conversation"], "insist": true});
    assert_eq!(desk.refusal(hidden), "unknown_conversation");
    desk.call(json!({"op": "set_computation", "run": run, "computation": {"permission": "auto"}}));
    gate.open();
    assert_eq!(ends(&mut desk, run)["reason"], "answered");
    desk.close();
    assert_eq!(helpers::from(&world, Who::Explorer).len(), 3);
    is_quiet();
}

const LONG: &str = "import time\nprint('on', flush=True)\ntime.sleep(50)\n";

fn a_permission_for_programs_that_is_taken_back_ends_them() {
    const SCRIPT: &[Step] = &[
        |_| python(LONG, &[], &[]),
        |_| says("It was ended."),
        |_| python("open('mark', 'w')", &[], &[]),
        |seen| {
            assert!(seen.last().contains("Not run"), "{}", seen.last());
            says("And nothing follows.")
        },
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let first = desk.call(json!({"op": "start", "prompt": "Wait.", "computation": programs("auto")}));
    artifacts::wait("the program", is_running);
    let queued = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "And then?",
        "computation": programs("auto")}));
    assert_eq!(queued["state"], "queued", "{queued}");
    desk.call(json!({"op": "set_computation", "run": first["run"], "computation": {"permission": "read_only"}}));
    artifacts::wait("the end of the program", || !is_running());
    let last = ends(&mut desk, queued["run"].as_str().unwrap());
    assert_eq!(last["reason"], "answered", "{last}");
    desk.close();
    is_quiet();
}

const COLORS: &str = "
import json, sys
graph, witness, figure = sys.argv[1:]
json.dump({'vertices': [1, 2, 3], 'edges': [[1, 2], [2, 3]], 'k': 2}, open(graph, 'w'))
json.dump({'colors': [1, 2, 1]}, open(witness, 'w'))
open(figure, 'w').write('<svg xmlns=\"http://www.w3.org/2000/svg\"/>')
";

fn a_desktop_from_the_question_to_the_figure() {
    const SCRIPT: &[Step] = &[
        |_| python("raise ValueError('not yet')", &[], &[]),
        |seen| {
            assert!(seen.last().contains("ValueError"), "{}", seen.last());
            python(COLORS, &[], &["graph.json", "colors.json", "path.svg"])
        },
        |seen| {
            let made = result(seen, 1);
            let kept = |name| artifacts::kept(&made, name).to_owned();
            calls(
                "verify",
                json!({"checker": "coloring", "problem": kept("graph.json"), "witness": kept("colors.json")}),
            )
        },
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let figure = artifacts::kept(&result(seen, 1), "path.svg").to_owned();
            let changes = json!([{"old": "Let x", "new": "\\includegraphics{path.svg}\nLet x"}]);
            calls(
                "insert_figure",
                json!({"document": "main.tex", "revision": seen.revision(), "artifact": figure,
                "name": "path.svg", "changes": changes}),
            )
        },
        |seen| says(&format!("Two colors are enough, see {}.", result(seen, 2)["evidence"].as_str().unwrap())),
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &[&MORE[..], &["figures"]].concat());
    let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
    let started = desk.call(json!({"op": "start", "prompt": "Draw a path with two colors.", "workspace": workspace,
        "computation": programs("auto")}));
    let run = started["run"].as_str().unwrap();
    // That programs may run does not mean that a document may change.
    let asked = desk.until("approval_required");
    assert_eq!(asked["operations"][0]["tool"], "insert_figure", "{asked}");
    ends(&mut desk, run);
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    let end = ends(&mut desk, run);
    assert!(matches!(end["reason"].as_str(), Some("answered" | "supported")), "{end}");
    let figure = desk.project.figures["path.svg"].clone();
    assert!(desk.project.text("main.tex").starts_with("\\includegraphics"));
    // The desktop gets exactly the bytes that the program has left.
    let read = desk.call(json!({"op": "read_kept", "item": figure}));
    let bytes = BASE64_STANDARD.decode(read["data"].as_str().unwrap()).unwrap();
    assert_eq!((&bytes[..4], &read["end"]), (&b"<svg"[..], &json!(true)));
    let all = desk.call(json!({"op": "evidence", "conversation": started["conversation"]}));
    assert_eq!((&all["totals"]["files"], &all["totals"]["checks"]), (&json!(3), &json!(1)), "{all}");
    let evidence = all["checks"][0]["item"].clone();
    assert_eq!(all["checks"][0]["verdict"], "accepted");
    let about = desk.call(json!({"op": "inspect", "item": evidence}));
    assert_eq!((&about["kind"], about["files"].as_array().unwrap().len()), (&json!("check"), 2), "{about}");
    let about = desk.call(json!({"op": "inspect", "item": figure}));
    let maker = desk.call(json!({"op": "inspect", "item": about["made_by"]["item"]}));
    assert!(maker["text"].as_str().unwrap().contains("json.dump"), "{maker}");
    // The same again, by nobody but the checker.
    let before = world.questions().len();
    let again = done(&mut desk, json!({"op": "verify", "item": evidence}));
    assert_eq!(again["result"]["outcome"], "confirmed", "{again}");
    let exported = done(&mut desk, json!({"op": "export", "item": evidence}));
    let to = PathBuf::from(exported["result"]["location"].as_str().unwrap());
    assert!(to.starts_with(world.home().join("host-studio")) && to.is_dir(), "{exported}");
    assert_eq!(world.questions().len(), before, "a check has asked a model");
    // What a check needs goes only if somebody insists, and where it came from stays known.
    let problem = about_check(&mut desk, &evidence);
    assert_eq!(desk.refusal(json!({"op": "remove_kept", "item": problem})), "still_needed");
    desk.call(json!({"op": "remove_kept", "item": problem, "insist": true}));
    assert_eq!(desk.refusal(json!({"op": "read_kept", "item": problem})), "item_removed");
    let about = desk.call(json!({"op": "inspect", "item": problem}));
    assert_eq!((&about["file"]["state"], about["made_by"]["item"].is_string()), (&json!("removed"), true), "{about}");
    desk.close();
    is_quiet();
}

/// A file that this check was about.
fn about_check(desk: &mut Desk, evidence: &Value) -> Value {
    desk.call(json!({"op": "inspect", "item": evidence}))["files"][0]["file"]["item"].clone()
}

/// Brings a file as a desktop does it.
fn bring(desk: &mut Desk, bytes: &[u8], name: &str) -> Value {
    let hash = sha256(bytes);
    let begun = desk.call(json!({"op": "import", "sha256": hash, "bytes": bytes.len()}));
    let mut at = begun["offset"].as_u64().unwrap() as usize;
    while at < bytes.len() {
        let piece = &bytes[at..bytes.len().min(at + 400_000)];
        let data = BASE64_STANDARD.encode(piece);
        let sent = desk.call(json!({"op": "import_data", "transfer": hash, "offset": at, "data": data}));
        at = sent["offset"].as_u64().unwrap_or_else(|| panic!("{sent}")) as usize;
    }
    done(desk, json!({"op": "keep", "transfer": hash, "name": name}))
}

fn sha256(bytes: &[u8]) -> String {
    lemma::compute::hex(&lemma_exec::place::sum(&mut &bytes[..]).unwrap())
}

fn files_of_a_host_come_and_go_in_pieces() {
    const SCRIPT: &[Step] = &[
        |seen| {
            let text = seen.body_text();
            let item = &text[text.find("art-").unwrap()..][..16];
            python("import sys\nprint(len(open(sys.argv[1], 'rb').read()))", &[item], &[])
        },
        |seen| {
            assert_eq!(result(seen, 0)["stdout"], "900000\n");
            says("So long.")
        },
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let bytes: Vec<u8> = (0..900_000u32).map(|at| (at * 7 % 251) as u8).collect();
    // The desktop goes away in the middle of it.
    let hash = sha256(&bytes);
    desk.call(json!({"op": "import", "sha256": hash, "bytes": bytes.len()}));
    let data = BASE64_STANDARD.encode(&bytes[..300_000]);
    desk.call(json!({"op": "import_data", "transfer": hash, "offset": 0, "data": data}));
    assert_eq!(
        desk.refusal(json!({"op": "import_data", "transfer": hash, "offset": 0, "data": data})),
        "invalid_cursor"
    );
    assert_eq!(done(&mut desk, json!({"op": "keep", "transfer": hash, "name": "data.bin"}))["code"], "incomplete");
    let project = desk.leave();
    let mut desk = again(&world, project, &MORE, &[]);
    assert_eq!(
        desk.refusal(json!({"op": "import_data", "transfer": hash, "offset": 300_000, "data": data})),
        "unknown_transfer"
    );
    let begun = desk.call(json!({"op": "import", "sha256": hash, "bytes": bytes.len()}));
    assert_eq!(begun["offset"], 300_000, "{begun}");
    let kept = bring(&mut desk, &bytes, "data.bin")["result"].clone();
    assert_eq!((&kept["sha256"], &kept["brought"]), (&json!(hash), &json!(true)), "{kept}");
    // Something else than was announced never gets a name.
    let wrong = sha256(b"another");
    desk.call(json!({"op": "import", "sha256": wrong, "bytes": 5}));
    desk.call(json!({"op": "import_data", "transfer": wrong, "offset": 0, "data": BASE64_STANDARD.encode("wrong")}));
    assert_eq!(done(&mut desk, json!({"op": "keep", "transfer": wrong, "name": "x"}))["code"], "hash_differs");
    assert_eq!(desk.refusal(json!({"op": "import", "sha256": sha256(b""), "bytes": 0})), "file_unfit");
    for path in ["../../secrets", "C:/secrets"] {
        assert_eq!(desk.refusal(json!({"op": "import", "sha256": path, "bytes": 5})), "invalid_request");
    }
    let (mut back, mut at) = (Vec::new(), 0);
    loop {
        let read = desk.call(json!({"op": "read_kept", "item": kept["item"], "offset": at}));
        back.extend(BASE64_STANDARD.decode(read["data"].as_str().unwrap()).unwrap());
        at = back.len();
        if read["end"] == true {
            break;
        }
    }
    assert_eq!(back, bytes);
    let computation = json!({"permission": "auto", "inputs": [kept["item"]]});
    let run = desk.start(
        json!({"prompt": format!("How long is {}?", kept["item"].as_str().unwrap()), "computation": computation}),
    );
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    is_quiet();
}

fn nobody_reads_the_files_of_others() {
    const SCRIPT: &[Step] = &[
        |seen| {
            let text = seen.body_text();
            let item = &text[text.find("art-").unwrap()..][..16];
            python("print(1)", &[item], &[])
        },
        |seen| {
            assert!(!seen.last().contains("stdout"), "{}", seen.last());
            says("It is not there.")
        },
    ];
    let world = able(SCRIPT);
    // A file of the command line, and one of this host that nobody has named.
    let file = world.scratch.path().join("private.txt");
    fs::write(&file, "PRIVATE").unwrap();
    let added = finish(&mut world.lemma(&["artifacts", "add", file.to_str().unwrap()]), b"");
    let other =
        added.stdout[added.stdout.find("art-").unwrap_or_else(|| panic!("{}", added.stderr))..][..16].to_owned();
    let mut desk = desk(&world, nothing(), &MORE);
    assert_eq!(desk.refusal(json!({"op": "read_kept", "item": other})), "unknown_item");
    let named = json!({"permission": "auto", "inputs": [other]});
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x", "computation": named})), "unknown_item");
    let own = bring(&mut desk, b"OWN", "own.txt")["result"]["item"].as_str().unwrap().to_owned();
    let run = desk.start(json!({"prompt": format!("Read {own}."), "computation": {"permission": "auto"}}));
    assert_eq!(ends(&mut desk, &run)["event"], "finished");
    desk.close();
}

fn whoever_leaves_or_stops_leaves_no_program_behind() {
    const SCRIPT: &[Step] = &[|_| python(LONG, &[], &[]), |_| python(LONG, &[], &[]), |_| says("It was lost.")];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let run = desk.start(json!({"prompt": "Wait.", "computation": programs("auto")}));
    artifacts::wait("the program", is_running);
    desk.call(json!({"op": "stop", "run": run}));
    assert_eq!(ends(&mut desk, &run)["reason"], "stopped");
    artifacts::wait("the end of the program", || !is_running());
    let run = desk.start(json!({"prompt": "Wait again.", "computation": programs("auto")}));
    artifacts::wait("the program", is_running);
    // The desktop crashes, and Lemma with it.
    desk.host.child.kill().unwrap();
    drop(desk);
    artifacts::wait("the end of the program", || !is_running());
    let mut desk = again(&world, nothing(), &MORE, &[]);
    assert_eq!(status(&mut desk, &run)["state"], "paused");
    assert_eq!(world.questions().len(), 2);
    desk.call(json!({"op": "resume", "run": run, "computation": programs("auto")}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    is_quiet();
}

/// A desktop has one process for each provider, and both on one computer.
fn two_sessions_take_turns() {
    const SCRIPT: &[Step] = &[|_| python(LONG, &[], &[]), |_| says("It was ended.")];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let mut other = again(&world, nothing(), &MORE, &[]);
    let graph = bring(&mut other, br#"{"vertices": [1, 2], "edges": [[1, 2]], "k": 2}"#, "graph.json");
    let colors = bring(&mut other, br#"{"colors": [1, 2]}"#, "colors.json");
    let run = desk.start(json!({"prompt": "Wait.", "computation": programs("auto")}));
    artifacts::wait("the program", is_running);
    let items = json!([graph["result"]["item"], colors["result"]["item"]]);
    other.send(json!({"op": "check", "checker": "coloring", "items": items}));
    // That takes a fraction of this if nobody is in the way.
    std::thread::sleep(Duration::from_millis(1500));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    desk.call(json!({"op": "stop", "run": run}));
    assert_eq!(other.until("done")["result"]["outcome"], "accepted");
    let checks = other.call(json!({"op": "evidence"}))["checks"].clone();
    assert!(checks[0]["created"].as_u64().unwrap() >= now, "both ran at once");
    ends(&mut desk, &run);
    desk.close();
    other.close();
    is_quiet();
}

fn a_conversation_with_files_goes_only_if_somebody_insists() {
    const SCRIPT: &[Step] =
        &[|_| python("import sys\nopen(sys.argv[1], 'w').write('7')", &[], &["seven.txt"]), |_| says("Seven.")];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let accepted = desk.call(json!({"op": "start", "prompt": "Keep seven.", "computation": programs("auto")}));
    ends(&mut desk, accepted["run"].as_str().unwrap());
    let kept = desk.call(json!({"op": "evidence"}))["files"][0]["item"].clone();
    let delete = json!({"op": "delete", "conversation": accepted["conversation"]});
    assert_eq!(desk.refusal(delete.clone()), "has_artifacts");
    let mut insist = delete;
    insist["insist"] = true.into();
    assert_eq!(desk.call(insist)["event"], "deleted");
    assert_eq!(desk.refusal(json!({"op": "read_kept", "item": kept})), "unknown_item");
    desk.close();
}

fn a_helper_that_was_changed_runs_nothing_for_a_host() {
    const SCRIPT: &[Step] = &[|_| python("print(1)", &[], &[]), |_| says("Nothing runs here.")];
    let world = able(SCRIPT);
    let pack = compute::pack().unwrap();
    let (helper, runtime) = (pack.join("exec/lemma-exec.exe"), pack.join("python"));
    // It is there, and it is not the one that this Lemma was made with.
    install(&world, &helper, [7; 32], &runtime, compute::sum(&runtime.join("runtime.txt")));
    world.save("host-studio/openai", HOST_KEY);
    let mut desk = again(&world, nothing(), &MORE, &[]);
    // Whoever wants to know before anybody is asked can find out.
    assert_eq!(done(&mut desk, json!({"op": "check_installation"}))["code"], "helper_modified");
    let run = desk.start(json!({"prompt": "Count.", "computation": programs("auto")}));
    ends(&mut desk, &run);
    let services = desk.call(json!({"op": "services"}));
    assert_eq!(
        (&services["computation"]["state"], &services["computation"]["code"]),
        (&json!("unavailable"), &json!("helper_modified"))
    );
    let start = json!({"op": "start", "prompt": "Count.", "computation": programs("auto")});
    assert_eq!(desk.refusal(start), "computation_unavailable");
    assert!(world.questions()[1].body.contains("unavailable"));
    desk.close();
    is_quiet();
}

/// What the other tests have a model ask for.
fn asks(next: compute::Next) -> workspace::Say {
    let compute::Next::Call(name, arguments) = next else { panic!("no call") };
    calls(name, arguments)
}

fn a_host_gets_packages_only_if_it_may() {
    fn with_a_package(_: &Seen) -> workspace::Say {
        let code = "import tool\nprint(tool.name())";
        calls("run_python", json!({"code": code, "packages": ["tool"], "inputs": [], "outputs": [], "seconds": 60}))
    }
    fn has_run(seen: &Seen) -> workspace::Say {
        let last: Value = serde_json::from_str(&seen.last()).unwrap_or_else(|_| panic!("{}", seen.last()));
        assert_eq!(last["stdout"], "tool on 1.5\n", "{last}");
        says("It is there.")
    }
    const SCRIPT: &[Step] = &[
        with_a_package,
        |seen| {
            assert!(!seen.last().contains("tool on"), "{}", seen.last());
            says("Then without it.")
        },
        with_a_package,
        has_run,
        with_a_package,
        has_run,
    ];
    let index = Index::start();
    let tool = [("tool.py", "import base\ndef name(): return 'tool on ' + base.version\n")];
    index.add("tool", "1.0", &["base>=1"], &tool).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    let world = packages::from(able(SCRIPT), &index, 0);
    let mut desk = desk(&world, nothing(), &MORE);
    let question =
        |acquire: bool| json!({"prompt": "Use the tool.", "computation": {"permission": "auto", "acquire": acquire}});
    // That programs may run says nothing about what may be downloaded for them.
    let run = desk.start(question(false));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.requests().len(), 0, "somebody was asked for a package that nobody has allowed");
    let run = desk.start(question(true));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    let steps: Vec<_> = desk.log.iter().filter(|event| event["event"] == "progress" && event["run"] == *run).collect();
    assert!(steps.iter().any(|event| event["step"] == "downloading"), "{steps:?}");
    // What is here already needs nobody's word.
    let before = index.requests().len();
    let run = desk.start(question(false));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.requests().len(), before);
    // The same without a model, as the settings of a desktop do it.
    let listed = desk.call(json!({"op": "tools"}));
    let names: Vec<_> = listed["packages"].as_array().unwrap().iter().map(|one| one["name"].clone()).collect();
    assert!(names.contains(&json!("tool")) && names.contains(&json!("base")), "{listed}");
    let added = done(&mut desk, json!({"op": "add_tool", "packages": ["nowhere"]}));
    assert!(added["code"].is_string() && added["result"].is_null(), "{added}");
    assert_eq!(desk.call(json!({"op": "remove_tool", "package": "tool"}))["was_there"], true);
    let added = done(&mut desk, json!({"op": "add_tool", "packages": ["tool"]}));
    assert!(added["result"]["packages"].to_string().contains("tool"), "{added}");
    desk.close();
    assert_eq!(world.questions().len(), 6);
    is_quiet();
}

fn a_program_of_a_host_has_no_more_than_it_was_given() {
    fn runs(code: &str, seconds: u64) -> workspace::Say {
        calls("run_python", json!({"code": code, "packages": [], "inputs": [], "outputs": [], "seconds": seconds}))
    }
    const SCRIPT: &[Step] = &[
        |_| runs("print('on', flush=True)\nwhile True: pass", 2),
        |seen| {
            assert_eq!(result(seen, 0)["status"], "time_limit");
            runs("x = bytearray(1500 << 20)", 30)
        },
        |seen| {
            assert_eq!(result(seen, 1)["status"], "memory_limit");
            python("import sys\nopen(sys.argv[1], 'w').write('7')", &[], &["seven.txt"])
        },
        |seen| {
            assert!(!seen.last().contains("art-"), "{}", seen.last());
            runs("print(6 * 7)", 30)
        },
        |seen| {
            assert!(seen.last().contains("42"), "{}", seen.last());
            says("42.")
        },
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    let computation = json!({"permission": "auto", "seconds": 60, "memory_gb": 1});
    let accepted = desk.call(json!({"op": "start", "prompt": "Try.", "computation": computation}));
    let told = &accepted["settings"]["computation"];
    assert_eq!(
        (&told["seconds"], &told["memory_gb"]["python"], &told["keep"]),
        (&json!(60), &json!(1), &json!(false)),
        "{told}"
    );
    assert_eq!(ends(&mut desk, accepted["run"].as_str().unwrap())["reason"], "answered");
    assert_eq!(desk.call(json!({"op": "evidence"}))["totals"]["files"], 0);
    desk.close();
    is_quiet();
}

fn files_that_were_handed_over_never_get_into_a_search() {
    let world = able(&[|_| python(LONG, &[], &[]), |_| says("In public."), |_| says("In private.")]);
    let mut desk = desk(&world, nothing(), &MORE);
    let item = bring(&mut desk, b"PRIVATE", "notes.txt")["result"]["item"].clone();
    let terms = json!({"permission": "auto", "inputs": [item]});
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "x", "web": "live", "computation": terms})), "web_sealed");
    let first =
        desk.call(json!({"op": "start", "prompt": "Look.", "web": "live", "computation": {"permission": "auto"}}));
    while desk.next()["step"] != "running" {}
    // While somebody searches, nobody hands over anything either.
    let change =
        |computation: &Value| json!({"op": "set_computation", "run": first["run"], "computation": computation});
    assert_eq!(desk.refusal(change(&terms)), "web_sealed");
    desk.call(change(&json!({"permission": "read_only"})));
    assert_eq!(ends(&mut desk, first["run"].as_str().unwrap())["reason"], "answered");
    let more = |web: Option<&str>| json!({"op": "start", "conversation": first["conversation"], "prompt": "And this?", "web": web, "computation": terms});
    assert_eq!(desk.refusal(more(Some("live"))), "web_sealed");
    let run = desk.call(more(None))["run"].as_str().unwrap().to_owned();
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    // From here on it knows something that nobody has made public.
    let mut again = more(Some("live"));
    again["computation"] = json!({"permission": "auto"});
    assert_eq!(desk.refusal(again), "web_sealed");
    desk.close();
}

fn a_host_has_a_formula_solved_and_the_proof_checked() {
    const SCRIPT: &[Step] = &[
        |_| asks(sat::solve("", json!([[1, 2], [-1, 2], [1, -2], [-1, -2]]), json!({}))),
        |seen| says(&format!("It cannot hold, see {}.", result(seen, 0)["evidence"].as_str().unwrap())),
    ];
    let world = able(SCRIPT);
    let mut desk = desk(&world, nothing(), &MORE);
    assert_eq!(desk.call(json!({"op": "services"}))["computation"]["solver"], true);
    let first = desk.call(json!({"op": "start", "prompt": "Can it hold?", "computation": programs("auto")}));
    let end = ends(&mut desk, first["run"].as_str().unwrap());
    assert_eq!(end["reason"], "supported", "{end}");
    let all = desk.call(json!({"op": "evidence", "conversation": first["conversation"]}));
    let evidence = all["checks"][0]["item"].clone();
    assert_eq!(all["checks"][0]["verdict"], "accepted", "{all}");
    assert_eq!(done(&mut desk, json!({"op": "verify", "item": evidence}))["result"]["outcome"], "confirmed");
    // A desktop has two files of its own looked at, and a wrong one is no evidence, whoever has brought it.
    let graph = bring(&mut desk, br#"{"vertices": [1, 2, 3], "edges": [[1, 2], [2, 3]], "k": 2}"#, "graph.json");
    for (colors, verdict) in [("[1, 2, 1]", "accepted"), ("[1, 1, 2]", "rejected")] {
        let colors = bring(&mut desk, format!(r#"{{"colors": {colors}}}"#).as_bytes(), "colors.json");
        let items = json!([graph["result"]["item"], colors["result"]["item"]]);
        let checked = done(&mut desk, json!({"op": "check", "checker": "coloring", "items": items}));
        assert_eq!(checked["result"]["outcome"], verdict, "{checked}");
    }
    assert_eq!(
        desk.refusal(json!({"op": "check", "checker": "my own", "items": [evidence, evidence]})),
        "unknown_checker"
    );
    desk.close();
    assert_eq!(world.questions().len(), 2);
    is_quiet();
}

fn somebody_sees_a_whole_program_in_cpp_before_it_is_compiled() {
    const SCRIPT: &[Step] = &[
        |_| {
            let text = "#include <iostream>\nint main() { std::cout << 6 * 7 << \"\\n\"; }\n";
            asks(cpp::linked(&[("main.cpp", text)], "fast", &[], &[], &[], [1, 60]))
        },
        |seen| {
            assert_eq!(result(seen, 0)["stdout"], "42\n");
            says("42.")
        },
    ];
    let world = cpp::equipped(world(SCRIPT));
    let mut desk = desk(&world, nothing(), &MORE);
    let run = desk.start(json!({"prompt": "Count.", "computation": programs("ask")}));
    let asked = desk.until("approval_required");
    assert_eq!(asked["language"], "C++", "{asked}");
    assert!(asked["operations"][0]["arguments"]["files"][0]["text"].as_str().unwrap().contains("6 * 7"));
    ends(&mut desk, &run);
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert!(desk.log.iter().any(|event| event["step"] == "compiling"), "nobody has heard of the compiler");
    desk.close();
    is_quiet();
}

fn lean_takes_a_word_of_its_own() {
    const ONE: lean::Theorem = lean::Theorem {
        name: "one",
        statement: "∀ n : Nat, n + 0 = n",
        definitions: "",
        imports: &[],
        source: "theorem one : ∀ n : Nat, n + 0 = n := fun n => rfl\n",
    };
    const SCRIPT: &[Step] = &[
        |seen| {
            assert!(!seen.hears("check_lean"));
            asks(lean::check(ONE))
        },
        |seen| {
            assert!(!seen.last().contains("rechecked"), "{}", seen.last());
            says("Then not.")
        },
        |_| asks(lean::check(ONE)),
        |seen| {
            let checked = result(seen, 0);
            assert_eq!(checked["status"], "independently_rechecked", "{checked}");
            says(&format!("It holds, see {}.", checked["evidence"].as_str().unwrap()))
        },
    ];
    let world = lean::with_core(world(SCRIPT));
    let mut desk = desk(&world, nothing(), &MORE);
    assert_eq!(desk.call(json!({"op": "services"}))["computation"]["lean"], true);
    // That programs may run, be downloaded and leave something is not enough.
    let all = json!({"permission": "auto", "acquire": true, "keep": true});
    let run = desk.start(json!({"prompt": "Prove it.", "computation": all}));
    ends(&mut desk, &run);
    let all = json!({"permission": "auto", "keep": true, "lean": true});
    let first = desk.call(json!({"op": "start", "prompt": "Prove it.", "computation": all}));
    let end = ends(&mut desk, first["run"].as_str().unwrap());
    assert_eq!(end["reason"], "supported", "{end}");
    let all = desk.call(json!({"op": "evidence", "conversation": first["conversation"]}));
    let about = desk.call(json!({"op": "inspect", "item": all["checks"][0]["item"]}));
    assert!(about["statement"].as_str().unwrap().contains('0'), "{about}");
    let again = done(&mut desk, json!({"op": "verify", "item": all["checks"][0]["item"]}));
    assert_eq!(again["result"]["outcome"], "confirmed", "{again}");
    desk.close();
    assert_eq!(world.questions().len(), 4);
    is_quiet();
}

#[cfg(windows)]
#[allow(dead_code)]
#[path = "../../examples/host.rs"]
mod host;

#[cfg(windows)]
pub fn example() -> i32 {
    host::run(&std::env::args().skip(3).collect::<Vec<_>>());
    0
}

/// Whoever builds a host begins with this one, so it has to work.
#[cfg(windows)]
fn the_example_of_a_host_corrects_its_document() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "=1+x^2$", "new": "=1+2x$"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |_| says("It is right now."),
    ]);
    world.save("host-studio/openai", HOST_KEY);
    // It starts a program without any other words.
    let lemma = world.scratch.path().join("lemma.cmd");
    fs::write(&lemma, format!("@\"{}\" --child lemma %*\r\n", std::env::current_exe().unwrap().display())).unwrap();
    let mut command = child(&world.scratch, "example");
    command.env("API", world.server().url());
    command.arg(&lemma).args(["studio", "Correct the formula."]);
    let done = finish(&mut command, b"y\n");
    assert_eq!((done.code(), done.stderr.as_str()), (0, ""), "{}", done.stdout);
    for part in ["programs: false", "edit_document", "It is right now.", "Then $(1+x)^2=1+2x$."] {
        assert!(done.stdout.contains(part), "{part}: {}", done.stdout);
    }
    assert_eq!(world.questions().len(), 3);
}

/// What the page of the protocol says under this title.
fn page(title: &str) -> String {
    // Git can have written it with the line endings of Windows.
    let page = include_str!("../../docs/protocol.md").replace("\r\n", "\n");
    let after = page.split(&format!("### {title}\n")).nth(1).unwrap_or_else(|| panic!("no {title}"));
    after.split("\n## ").next().unwrap().split("\n### ").next().unwrap().to_owned()
}

fn small(world: &World, project: Project, capabilities: &[&str]) -> Desk {
    world.save("host-studio/openai", HOST_KEY);
    Desk::begin(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]), project, capabilities)
}

fn the_protocol_page_shows_how_helpers_and_settings_work() {
    let helped = helped();
    let mut desk = small(&helped, nothing(), &["durable", "recovery", "approvals", "delegation"]);
    let run = desk.start(json!({"prompt": "Work it out.", "delegation": "ask"}));
    let asked = desk.until("approval_required");
    ends(&mut desk, &run);
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    ends(&mut desk, &run);
    desk.call(json!({"op": "report", "run": run, "helper": "explorer-1"}));
    workspace::is_said(&page("Helpers"), &workspace::named(&desk.talk), 6);
    desk.close();

    let world = world(&[|_| says("Yes.")]);
    let mut desk = small(&world, nothing(), &["durable", "recovery", "workspace", "changes", "models", "binding"]);
    let revision = desk.project.document("main.tex").revision();
    desk.project.document("main.tex").human("nilpotent", "a unit");
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let expects = json!([{"document": "main.tex", "revision": revision}]);
    let run =
        desk.start(json!({"prompt": "Is this right?", "effort": "low", "workspace": workspace, "expects": expects}));
    ends(&mut desk, &run);
    workspace::is_said(&page("What holds for a question"), &workspace::named(&desk.talk), 5);
    desk.close();
}

fn the_protocol_page_shows_how_programs_and_files_work() {
    let world = able(&[|_| python("print(6 * 7)", &[], &[]), |_| says("It is 42.")]);
    let mut desk =
        small(&world, nothing(), &["durable", "recovery", "approvals", "computation", "evidence", "services"]);
    let run = desk.start(json!({"prompt": "What is 6 times 7?", "computation": {"permission": "ask", "seconds": 120}}));
    let asked = desk.until("approval_required");
    ends(&mut desk, &run);
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"]}));
    ends(&mut desk, &run);
    workspace::is_said(&page("Programs"), &workspace::named(&desk.talk), 8);
    let before = desk.talk.len();
    bring(&mut desk, b"1,4,9,16\n", "squares.csv");
    let item = desk.log.last().unwrap()["result"]["item"].clone();
    desk.call(json!({"op": "read_kept", "item": item}));
    workspace::is_said(&page("Files and checks"), &workspace::named(&desk.talk[before..]), 9);
    desk.close();
    is_quiet();
}

const MATHEMATICS: &str =
    "Since $x^2=0$:\n\n$$(1+x)^2 = 1+2x \\qquad \\text{for } x \\in \\mathbb{Z}/4,\\ x \\equiv 2.$$\n";

/// Everything in one day and one conversation: a manuscript, programs in two languages, a check, a helper, a pause, another
/// session and a stop.
fn a_whole_day_at_a_desktop() {
    let world = cpp::equipped(helpers::world("off", |read| {
        if read.who != Who::Lead {
            return say("The PART is 7.");
        }
        let question = read.words.iter().rev().find_map(|words| {
            ["Correct the formula", "Look again", "Wait for it"].into_iter().find(|question| words.contains(question))
        });
        let results = &read.results[read.earlier..];
        let call = |tool, arguments| Reply_(String::new(), vec![(tool, arguments)]);
        let look = || call("read_document", json!({"document": "main.tex", "start": 0}));
        match (question.unwrap(), results) {
            ("Correct the formula", []) => look(),
            ("Correct the formula", [text]) => {
                let head: Value = serde_json::from_str(text.as_str().unwrap().lines().next().unwrap()).unwrap();
                let changes = json!([{"old": "=1+x^2$", "new": "=1+2x$"}]);
                call("edit_document", json!({"document": "main.tex", "revision": head["revision"], "changes": changes}))
            }
            ("Correct the formula", [_, _]) => {
                let outputs: Vec<_> =
                    ["graph.json", "colors.json", "path.svg"].map(|name| json!({"name": name, "megabytes": 1})).into();
                call(
                    "run_python",
                    json!({"code": COLORS, "packages": [], "inputs": [], "outputs": outputs, "seconds": 60}),
                )
            }
            ("Correct the formula", [.., _, made]) if results.len() == 3 => {
                let [problem, witness] = ["graph.json", "colors.json"].map(|name| artifacts::kept(made, name));
                call("verify", json!({"checker": "coloring", "problem": problem, "witness": witness}))
            }
            ("Correct the formula", [_, _, _, _]) => {
                let text = "#include <iostream>\nint main() { std::cout << 6 * 7 << \"\\n\"; }\n";
                let compute::Next::Call(name, arguments) =
                    cpp::linked(&[("main.cpp", text)], "fast", &[], &[], &[], [1, 60])
                else {
                    unreachable!()
                };
                call(name, arguments)
            }
            ("Correct the formula", [.., counted]) if results.len() == 5 => {
                assert_eq!(counted["stdout"], "42\n", "{counted}");
                Reply_(String::new(), vec![delegate("explorer", "Find the PART."), wait()])
            }
            ("Correct the formula", [_, _, _, checked, ..]) => {
                say(format!("{MATHEMATICS}\nTwo colors are enough, see {}.", checked["evidence"].as_str().unwrap()))
            }
            ("Look again", []) => look(),
            ("Look again", _) => say("It is right now."),
            ("Wait for it", []) => {
                call("run_python", json!({"code": LONG, "packages": [], "inputs": [], "outputs": [], "seconds": 60}))
            }
            _ => say("It was ended."),
        }
    }));
    let project = Project::new(&[("main.tex", "Let $x^2=0$.\nThen $(1+x)^2=1+x^2$.\n")]);
    let mut desk = desk(&world, project, &[&MORE[..], &["figures"]].concat());
    let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
    let first = desk.call(json!({"op": "start", "prompt": "Correct the formula and count.", "workspace": workspace,
        "computation": programs("auto"), "delegation": "auto"}));
    let (run, conversation) = (first["run"].as_str().unwrap().to_owned(), first["conversation"].clone());
    let asked = desk.until("approval_required");
    assert_eq!(asked["operations"][0]["tool"], "edit_document", "{asked}");
    ends(&mut desk, &run);
    assert!(desk.project.text("main.tex").contains("=1+x^2$"), "nobody has agreed yet");
    desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true}));
    assert_eq!(ends(&mut desk, &run)["reason"], "supported");
    assert!(desk.project.text("main.tex").contains("=1+2x$"));
    // What it has written arrives as it was written.
    let text: String =
        desk.log.iter().filter(|event| event["event"] == "text").filter_map(|event| event["delta"].as_str()).collect();
    assert!(text.contains(MATHEMATICS), "{text}");
    let usage = desk.call(json!({"op": "usage", "conversation": conversation}));
    assert_eq!(usage["requests"], world.questions().len(), "{usage}");
    assert_eq!(desk.call(json!({"op": "helpers", "run": run}))["helpers"][0]["usage"]["requests"], 1);

    // Somebody pauses, and the desktop is closed.
    let second = desk.call(
        json!({"op": "start", "prompt": "And again. Look again.", "conversation": conversation, "workspace": workspace,
        "computation": programs("auto"), "delegation": "auto"}),
    );
    let run = second["run"].as_str().unwrap().to_owned();
    let request = desk.request("read_document");
    desk.call(json!({"op": "pause", "run": run}));
    desk.answer(&request);
    assert_eq!(ends(&mut desk, &run)["code"], "held");
    let (effects, before) = (desk.project.effects.len(), world.questions().len());
    let project = desk.close();
    let mut desk = again(&world, project, &[&MORE[..], &["figures"]].concat(), &[]);
    let attached = desk.call(json!({"op": "attach", "run": run, "after_seq": 0}));
    assert_eq!((&attached["state"], attached["seq"].as_u64().unwrap() > 1), (&json!("paused"), true), "{attached}");
    for number in 1..=attached["seq"].as_u64().unwrap() {
        assert_eq!(desk.next()["seq"], number);
    }
    assert_eq!(world.questions().len(), before, "to look at it has asked somebody");
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run, "workspace": workspace})), "grants_required");
    desk.call(json!({"op": "resume", "run": run, "workspace": workspace, "computation": programs("auto"), "delegation": "off"}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!((world.questions().len(), desk.project.effects.len()), (before + 1, effects));

    let third = desk.call(json!({"op": "start", "prompt": "And again. Wait for it.", "conversation": conversation,
        "computation": programs("auto")}));
    artifacts::wait("the program", is_running);
    desk.call(json!({"op": "stop", "run": third["run"]}));
    assert_eq!(ends(&mut desk, third["run"].as_str().unwrap())["reason"], "stopped");
    artifacts::wait("the end of the program", || !is_running());
    let usage = desk.call(json!({"op": "usage", "conversation": conversation}));
    assert_eq!((&usage["requests"], &usage["unresolved"]), (&json!(world.questions().len()), &json!(0)), "{usage}");
    desk.close();
    is_quiet();
}
