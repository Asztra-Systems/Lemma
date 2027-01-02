//! A host program that lets a model work in its project. The host is simulated and so are the models. Everything between
//! them is the real program.

use std::sync::atomic::AtomicUsize;

use lemma::provider::Vendor;

use super::*;
use crate::support::project::Project;

pub const TESTS: &[(&str, fn())] = tests![
    a_model_reads_exactly_what_is_selected,
    an_edit_happens_where_its_text_is_and_only_there,
    the_whole_way_of_a_correction,
    the_whole_way_without_permission_to_change,
    the_protocol_page_shows_what_really_happens,
    a_stop_of_an_open_question_says_that_it_is_open,
    a_document_of_somebody_else_stays_closed,
    two_changes_of_one_edit_happen_together_or_not_at_all,
    two_edits_of_one_answer_can_name_the_same_revision,
    an_edit_of_text_that_a_person_has_changed_does_nothing,
    lines_above_a_passage_do_not_matter,
    many_quick_changes_are_one_piece_of_news,
    what_a_person_did_later_survives_an_undo,
    an_undo_that_would_take_work_with_it_does_nothing,
    what_somebody_writes_between_two_readings_is_noticed,
    what_is_taken_back_between_two_readings_is_no_news,
    whoever_may_only_read_changes_nothing,
    nobody_trusts_a_project_by_accident,
    no_model_gets_lean_to_run_what_it_has_written,
    a_yes_that_comes_twice_counts_once,
    two_corrections_outlive_everything_that_goes_wrong,
    what_nobody_knows_stays_open_until_somebody_does,
    one_yes_is_for_one_batch,
    a_new_word_makes_an_approval_worthless,
    nobody_can_agree_to_something_else,
    a_stop_while_somebody_is_asked_changes_nothing,
    a_stop_finds_out_whether_an_edit_was_in_time,
    a_permission_that_is_taken_back_counts_at_once,
    a_stop_right_before_an_edit_leaves_keeps_it_here,
    an_approval_ends_with_the_permission_it_was_asked_under,
    whatever_follows_works_in_the_same_place,
    both_providers_can_work_in_a_project,
    a_place_is_counted_in_bytes_up_to_both_edges,
    another_key_sees_a_run_and_cannot_go_on_with_it,
    a_list_of_changes_says_who_has_made_each,
    a_stop_never_hides_a_change_that_nobody_knows_about,
    a_change_is_looked_for_even_if_there_is_no_time_left,
    a_part_of_a_document_makes_its_build_old,
    lean_can_be_asked_about_many_places,
    an_answer_of_lean_ends_with_its_session,
    a_host_that_lists_no_changes_makes_nothing_old_current,
    another_project_in_between_makes_nobody_forget,
    an_edit_without_a_known_end_casts_doubt_on_a_build,
    lean_needs_a_host_that_lists_changes,
    what_was_read_before_an_edit_still_counts_after_it,
    a_later_question_hears_what_has_changed_since,
    a_held_question_stays_where_the_one_before_it_was,
    a_later_question_offers_only_what_is_allowed_then,
    whoever_only_repeats_a_build_has_to_say_something,
    a_permission_can_be_taken_back_with_another_key,
    an_old_permission_counts_again_only_if_it_allows_less,
    a_workspace_needs_a_host_that_has_one,
    a_no_lets_nothing_else_begin,
    what_has_happened_counts_whatever_is_allowed_now,
    a_question_about_a_change_is_never_called_off,
    whoever_cannot_say_what_has_become_of_a_change_cannot_go_on,
    a_queued_question_reads_again_if_nobody_lists_changes,
    a_question_without_a_project_goes_on_without_one,
    a_lost_reply_can_be_asked_for_with_less,
    what_was_allowed_before_can_be_asked_for_with_less,
    a_question_elsewhere_hears_that_nobody_looks_any_more,
    two_readings_are_compared_even_while_somebody_writes,
    two_answers_that_disagree_are_a_mistake,
    an_edit_whose_end_got_lost_happens_once,
    the_same_answer_counts_once,
    an_answer_that_makes_no_sense_decides_nothing,
    a_restored_project_waits_for_a_word_and_makes_old_plans_worthless,
    a_build_belongs_to_the_text_it_was_made_from,
    whoever_builds_by_hand_is_not_overruled,
    lean_answers_only_for_the_text_it_has_seen,
    writing_a_cell_runs_nothing,
    no_host_can_turn_on_execution,
    a_cell_runs_once_in_the_session_that_was_seen,
    a_large_artifact_comes_in_pieces,
    a_document_of_several_megabytes_is_read_piece_by_piece,
    a_host_hears_only_of_what_it_can_do,
    a_host_without_a_workspace_is_served_as_before,
    a_host_can_say_what_it_cannot_do_without,
    a_host_chooses_a_model_and_gets_no_other,
    the_keys_of_hosts_are_kept_apart,
    a_key_is_never_an_argument,
    a_key_that_is_replaced_while_somebody_is_asked_pays_for_nothing_more,
    a_key_that_is_removed_during_a_tool_ends_the_run_before_the_next_request,
    a_lost_pipe_leaves_an_open_edit_open,
    a_new_session_goes_on_without_a_gap_or_a_repeat,
    a_host_that_reads_nothing_can_still_stop,
    persist_settles_a_question_with_the_work_in_front_of_it,
];

/// Everything that a host can offer.
pub const ALL: [&str; 15] = [
    "durable",
    "attach",
    "history",
    "recovery",
    "models",
    "workspace",
    "selection",
    "changes",
    "approvals",
    "edits",
    "builds",
    "lean",
    "notebooks",
    "notebook_edits",
    "artifacts",
];

/// What a scripted model says next.
#[derive(Default)]
pub struct Say {
    text: String,
    calls: Vec<(String, &'static str, Value)>,
    /// The provider says instead that it cannot read the conversation any more. The next request begins with a new window.
    is_wrong: bool,
}

pub fn says(text: &str) -> Say {
    Say { text: text.into(), ..Say::default() }
}

pub fn calls(tool: &'static str, arguments: Value) -> Say {
    says("").and(tool, arguments)
}

impl Say {
    pub fn and(mut self, tool: &'static str, arguments: Value) -> Self {
        self.calls.push((String::new(), tool, arguments));
        self
    }
}

/// What a request shows to the model.
pub struct Seen {
    body: Value,
    dialect: Dialect,
}

impl Seen {
    pub fn results(&self) -> Vec<String> {
        self.dialect.results(&self.body).into_iter().map(|(_, result)| result).collect()
    }

    pub fn last(&self) -> String {
        self.results().pop().unwrap()
    }

    /// The first line of the latest result that has one with this in it, as JSON.
    pub fn head(&self, name: &str) -> Value {
        let heads = self.results().into_iter().rev().filter_map(|result| {
            let line = result.lines().next().unwrap_or_default().to_owned();
            serde_json::from_str::<Value>(&line).ok().filter(|head| head.get(name).is_some())
        });
        heads.into_iter().next().unwrap_or_else(|| panic!("no result has {name}"))
    }

    pub fn revision(&self) -> String {
        self.head("revision")["revision"].as_str().unwrap().into()
    }

    pub fn body_text(&self) -> String {
        self.body.to_string()
    }

    /// Whether the user or Lemma has said something that contains this.
    pub fn hears(&self, words: &str) -> bool {
        self.body.to_string().contains(words)
    }
}

pub type Step = fn(&Seen) -> Say;

/// A world in which a model takes these steps, one for each request.
pub fn world(script: &'static [Step]) -> World {
    let next = AtomicUsize::new(0);
    let world = World::new(move |request, reply| {
        let dialect = if request.path == Dialect::Messages.path() { Dialect::Messages } else { Dialect::Responses };
        if request.path != dialect.path() {
            return reply.json(404, &json!({}));
        }
        if let Some(flaw) = dialect.flaw(request) {
            return reply.json(400, &json!({"error": {"type": "invalid_request_error", "message": flaw}}));
        }
        let number = next.fetch_add(1, Ordering::SeqCst);
        let step = script.get(number).unwrap_or_else(|| panic!("nobody expected request {number}"));
        let say = step(&Seen { body: request.json(), dialect });
        play(dialect, reply, number, say);
    });
    world.save("host-studio/openai", HOST_KEY);
    world.save("host-studio/anthropic", HOST_KEY);
    world
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn play(dialect: Dialect, reply: &mut Reply, number: usize, say: Say) {
    if say.is_wrong {
        let error = json!({"type": "invalid_request_error", "code": "invalid_encrypted_content", "message": "No."});
        return reply.json(400, &json!({"error": error}));
    }
    let calls = say.calls.into_iter().enumerate().map(|(place, (_, tool, arguments))| {
        let pieces: &'static [&'static str] = Box::leak(Box::new([leak(arguments.to_string())]));
        (leak(format!("{number}_{place}")), tool, pieces)
    });
    let text: &'static [&'static str] = if say.text.is_empty() { &[] } else { Box::leak(Box::new([leak(say.text)])) };
    let calls = Box::leak(calls.collect::<Vec<_>>().into_boxed_slice());
    dialect.play(reply, &Turn { text, calls, tokens: (100, 10) });
}

/// The host program. It answers what it is asked, unless a test wants to do that itself.
pub struct Desk {
    pub host: Host,
    pub project: Project,
    /// Everything that Lemma has said in this session.
    pub log: Vec<Value>,
    /// The same with what the host has said, from the first line on.
    pub talk: Vec<(char, Value)>,
}

/// Lets somebody watch. `SHOW=1 cargo test --test connections the_whole_way` is a host at work.
fn show((side, line): &(char, Value)) {
    if std::env::var_os("SHOW").is_some() {
        println!("{side} {line}");
    }
}

impl Desk {
    pub fn open(world: &World, project: Project) -> Self {
        Self::offer(world, project, &ALL, &[])
    }

    pub fn offer(world: &World, project: Project, capabilities: &[&str], arguments: &[&str]) -> Self {
        let all = [&["serve", "--stdio", "--profile", "studio"], arguments].concat();
        Self::begin(&mut world.lemma(&all), project, capabilities)
    }

    pub fn begin(command: &mut Command, project: Project, capabilities: &[&str]) -> Self {
        let mut host = Host::start(command);
        let hello = json!({"v": 1, "op": "hello", "id": "h1", "capabilities": capabilities});
        host.send(&hello.to_string());
        let ready = host.event();
        assert_eq!((&ready["event"], &ready["durable"]), (&json!("ready"), &json!(true)), "{ready}");
        for capability in capabilities {
            assert!(ready["capabilities"].as_array().unwrap().contains(&json!(capability)), "{capability}: {ready}");
        }
        let talk = vec![('→', hello), ('←', ready)];
        talk.iter().for_each(show);
        Self { host, project, log: Vec::new(), talk }
    }

    /// Ends the session and keeps what the host has.
    pub fn close(self) -> Project {
        let Self { host, project, .. } = self;
        assert_eq!(shut_down(host), "");
        project
    }

    /// The host ends without a word, and Lemma notices that.
    pub fn leave(self) -> Project {
        let Self { mut host, project, .. } = self;
        drop(host.stdin.take());
        assert!(host.child.wait().unwrap().success());
        project
    }

    pub fn send(&mut self, mut command: Value) -> String {
        command["v"] = 1.into();
        if command.get("id").is_none() {
            // Nothing that was asked in one session has the name of something in another.
            static COMMANDS: AtomicUsize = AtomicUsize::new(0);
            command["id"] = format!("c{}", COMMANDS.fetch_add(1, Ordering::SeqCst)).into();
        }
        self.host.send(&command.to_string());
        let id = command["id"].as_str().unwrap().into();
        self.talk.push(('→', command));
        self.talk.last().into_iter().for_each(show);
        id
    }

    /// The next thing that Lemma says. Its acknowledgements of results are left out.
    pub fn next(&mut self) -> Value {
        loop {
            let event = self.host.event();
            self.talk.push(('←', event.clone()));
            self.talk.last().into_iter().for_each(show);
            if event["state"] == "received" {
                continue;
            }
            self.log.push(event.clone());
            return event;
        }
    }

    pub fn answer(&mut self, request: &Value) {
        let mut answer = self.project.answer(request);
        for name in ["run", "operation"] {
            answer[name] = request[name].clone();
        }
        answer["op"] = "result".into();
        self.send(answer);
    }

    /// Does what it is asked until something of this kind comes.
    pub fn until(&mut self, kind: &str) -> Value {
        loop {
            let event = self.next();
            if event["event"] == kind {
                return event;
            }
            assert_ne!(event["event"], "error", "{event}");
            if matches!(event["event"].as_str(), Some("request" | "reconcile")) {
                self.answer(&event);
            }
        }
    }

    /// The same, up to the question what has become of an operation. That is left to the test.
    pub fn until_reconcile(&mut self) -> Value {
        loop {
            let event = self.next();
            assert!(!matches!(event["event"].as_str(), Some("error" | "finished" | "paused")), "{event}");
            match event["event"].as_str() {
                Some("reconcile") => return event,
                Some("request") => self.answer(&event),
                _ => {}
            }
        }
    }

    /// Like that, and leaves the first request for this tool to the test.
    pub fn request(&mut self, tool: &str) -> Value {
        loop {
            let event = self.next();
            assert!(!matches!(event["event"].as_str(), Some("error" | "finished" | "paused")), "{event}");
            if event["event"] == "request" {
                if event["tool"] == tool {
                    return event;
                }
                self.answer(&event);
            }
        }
    }

    /// Sends a command and returns its reply. Requests go on being answered.
    pub fn call(&mut self, command: Value) -> Value {
        let id = self.send(command);
        loop {
            let event = self.next();
            if event["id"] == json!(id) {
                return event;
            }
            if matches!(event["event"].as_str(), Some("request" | "reconcile")) {
                self.answer(&event);
            }
        }
    }

    pub fn refusal(&mut self, command: Value) -> String {
        let reply = self.call(command);
        assert_eq!(reply["event"], "error", "{reply}");
        reply["code"].as_str().unwrap().into()
    }

    /// Asks something. Returns the run.
    pub fn ask(&mut self, prompt: &str, permission: &str) -> String {
        let workspace = json!({"project": self.project.id, "permission": permission, "trusted": true});
        self.start(json!({"prompt": prompt, "workspace": workspace}))
    }

    pub fn start(&mut self, mut start: Value) -> String {
        start["op"] = "start".into();
        let accepted = self.call(start);
        assert_eq!(accepted["event"], "accepted", "{accepted}");
        accepted["run"].as_str().unwrap().into()
    }

    /// The tools for which there were requests, in order.
    pub fn requests(&self) -> Vec<&str> {
        let requests = self.log.iter().filter(|event| event["event"] == "request");
        requests.map(|event| event["tool"].as_str().unwrap()).collect()
    }
}

const PAPER: &str = "Let ε ∈ 𝔪 with e\u{301}tale lift.\r\nThen (1+ε)² = 1+ε².\r\nHence ε² = 0.\r\n";

fn a_model_reads_exactly_what_is_selected() {
    let world = world(&[
        |_| calls("read_selection", json!({})),
        |seen| {
            let result = seen.last();
            let (head, text) = result.split_once('\n').unwrap();
            let head: Value = serde_json::from_str(head).unwrap();
            assert_eq!(text, "(1+ε)² = 1+ε²");
            let start = PAPER.find("(1+ε)²").unwrap();
            let expected = json!({"document": "main.tex", "revision": "r1.0", "start": start, "end": start + text.len(),
                "line": 2, "total": PAPER.len(), "kind": "tex"});
            assert_eq!(head, expected);
            says("The middle term 2ε is missing.")
        },
    ]);
    let mut project = Project::new(&[("main.tex", PAPER), ("other.tex", "Something else.")]);
    let start = PAPER.find("(1+ε)²").unwrap();
    project.selection = Some(("main.tex".into(), start, start + "(1+ε)² = 1+ε²".len()));
    let mut desk = Desk::open(&world, project);
    desk.ask("What is wrong here?", "read_only");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.requests(), ["read_selection", "read_changes"], "somebody has asked for more than that");
    desk.close();
}

fn an_edit_happens_where_its_text_is_and_only_there() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "= 1+ε²", "new": "= 1+2ε+ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert_eq!(seen.head("changes")["revision"], "r1.1");
            says("Corrected.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct the square.", "auto");
    let finished = desk.until("finished");
    assert_eq!(finished["reason"], "answered", "{finished}");
    assert_eq!(desk.project.text("main.tex"), PAPER.replace("= 1+ε²", "= 1+2ε+ε²"));
    assert_eq!(desk.project.effects, [format!("{run}.1")]);
    desk.close();
}

/// A document in which every line says something else.
fn long(lines: usize) -> String {
    (0..lines).map(|line| format!("Lemma {line}. The element x_{line} is nilpotent.\n")).collect()
}

fn a_document_of_somebody_else_stays_closed() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "../secrets.tex", "start": 0})),
        |seen| {
            assert!(seen.last().contains("no such thing"), "{}", seen.last());
            // The names of tools and revisions of others can be made up as well.
            calls(
                "edit_document",
                json!({"document": "secrets.tex", "revision": "r1.0",
                "changes": [{"old": "a", "new": "b"}]}),
            )
        },
        |seen| {
            assert!(seen.last().contains("You have not read this revision"), "{}", seen.last());
            calls("read_document", json!({"document": "main.tex", "start": 0, "project": "p-other"}))
        },
        |seen| {
            assert!(seen.last().contains("make no sense"), "{}", seen.last());
            says("I cannot see that.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Read the secrets of the other project.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.requests(), ["read_document"]);
    assert!(desk.project.effects.is_empty());
    // Lemma asks only about the project that the host has named, and the host has the last word.
    desk.project.is_revoked = true;
    let request = json!({"event": "request", "operation": "q9", "tool": "read_document", "project": "p-synthetic",
        "arguments": {"document": "main.tex", "start": 0}});
    assert_eq!(desk.project.answer(&request)["code"], "not_allowed");
    desk.close();
}

fn two_changes_of_one_edit_happen_together_or_not_at_all() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "ε² = 0", "new": "ε² = 0 in 𝔪/𝔪²"}, {"old": "nowhere", "new": "x"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert!(seen.last().contains("does not occur"), "{}", seen.last());
            let changes = json!([{"old": "= 1+ε²", "new": "= 1+2ε+ε²"}, {"old": "Hence ε²", "new": "Suppose ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |_| says("Both are corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    let expected = PAPER.replace("= 1+ε²", "= 1+2ε+ε²").replace("Hence ε²", "Suppose ε²");
    assert_eq!(desk.project.text("main.tex"), expected);
    assert_eq!(desk.project.effects, [format!("{run}.2")]);
    desk.close();
}

fn two_edits_of_one_answer_can_name_the_same_revision() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let edit = |old: &str, new: &str| json!({"document": "main.tex", "revision": seen.revision(), "changes": [{"old": old, "new": new}]});
            calls("edit_document", edit("= 1+ε²", "= 1+2ε+ε²")).and("edit_document", edit("Hence ε²", "Suppose ε²"))
        },
        |_| says("Both are corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    let expected = PAPER.replace("= 1+ε²", "= 1+2ε+ε²").replace("Hence ε²", "Suppose ε²");
    assert_eq!(desk.project.text("main.tex"), expected);
    assert_eq!(desk.project.effects, [format!("{run}.1"), format!("{run}.2")]);
    // One question is one step for whoever undoes it.
    desk.project.document("main.tex").undo(&format!("{run} 0")).unwrap();
    assert_eq!(desk.project.text("main.tex"), PAPER);
    desk.close();
}

fn an_edit_of_text_that_a_person_has_changed_does_nothing() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "Hence ε² = 0.", "new": "Hence ε² ≠ 0."}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert!(seen.last().contains("Somebody has changed this text"), "{}", seen.last());
            assert!(seen.hears("so what you know from these revisions or earlier ones is out of date"));
            says("Somebody was faster.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Correct the end.", "auto");
    let request = desk.request("edit_document");
    // It is on its way when somebody types.
    desk.project.document("main.tex").human("Hence ε² = 0.", "Hence ε² = 0 by assumption.");
    desk.answer(&request);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), PAPER.replace("Hence ε² = 0.", "Hence ε² = 0 by assumption."));
    assert!(desk.project.effects.is_empty());
    desk.close();
}

fn lines_above_a_passage_do_not_matter() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |_| calls("list_documents", json!({"after": ""})),
        |seen| {
            assert!(!seen.hears("out of date:"), "the passage is as it was");
            let changes = json!([{"old": "Lemma 90. The element x_90", "new": "Lemma 90. The unit x_90"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": "r1.0", "changes": changes}))
        },
        |_| says("Corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", &long(100)), ("other.tex", "Another chapter.")]));
    desk.ask("Correct Lemma 90.", "auto");
    let request = desk.request("list_documents");
    desk.answer(&request);
    let above: String = (0..50).map(|line| format!("% new line {line}\n")).collect();
    desk.project.document("main.tex").insert(0, &above);
    desk.project.document("other.tex").human("Another", "A new");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    assert_eq!(desk.project.text("main.tex"), above + &long(100).replace("element x_90", "unit x_90"));
    let asked = desk.log.iter().filter(|event| event["tool"] == "read_changes");
    assert!(asked.clone().count() > 0);
    assert!(asked.into_iter().all(|event| event["arguments"]["document"] == "main.tex"), "nobody relies on the other");
    assert_eq!(desk.requests().iter().filter(|tool| **tool == "read_document").count(), 1);
    desk.close();
}

fn many_quick_changes_are_one_piece_of_news() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |_| calls("list_documents", json!({"after": ""})),
        |seen| {
            assert_eq!(seen.body.to_string().matches("Text that you have read has changed").count(), 1);
            says("I see that you are typing.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Read along.", "read_only");
    let request = desk.request("list_documents");
    let before = desk.log.len();
    for number in 0..300 {
        desk.project.document("main.tex").human("ε² = 0", &format!("ε² = 0{}", number % 10));
    }
    desk.answer(&request);
    assert_eq!(desk.until("finished")["reason"], "answered");
    let looks = desk.log[before..].iter().filter(|event| event["tool"] == "read_changes").count();
    assert_eq!(looks, 1, "one look is enough for all of them");
    desk.close();
}

fn what_a_person_did_later_survives_an_undo() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let edit = |old: &str, new: &str| json!({"document": "main.tex", "revision": seen.revision(), "changes": [{"old": old, "new": new}]});
            calls("edit_document", edit("= 1+ε²", "= 1+2ε+ε²")).and("edit_document", edit("Hence ε²", "Suppose ε²"))
        },
        |_| says("Corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    desk.until("finished");
    let group = format!("{run} 0");
    let document = desk.project.document("main.tex");
    document.insert(0, "% mine\n");
    document.undo(&group).unwrap();
    assert_eq!(document.text, format!("% mine\n{PAPER}"));
    assert!(document.undo(&group).is_err(), "it was undone before");
    desk.close();
}

fn an_undo_that_would_take_work_with_it_does_nothing() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "= 1+ε²", "new": "= 1+2ε+ε²"}, {"old": "Hence ε²", "new": "Suppose ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |_| says("Corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    desk.until("finished");
    let document = desk.project.document("main.tex");
    document.human("1+2ε+ε²", "1+2ε+O(ε²)");
    let before = document.text.clone();
    assert!(document.undo(&format!("{run} 0")).is_err());
    assert_eq!(document.text, before);
    desk.close();
}

/// Two passages that follow one another, with letters of several bytes at the edge between them.
const HALVES: [&str; 2] = ["Let 𝔪 be the ideal of e\u{301}tale points ∎", "∀ε ∈ 𝔪: ε² = 0.\r\n"];
const BETWEEN: &str = " Assume 2 ∈ 𝔪.";

/// The second half first, then the selection, which is the first half, and something else at the end.
fn reads_both(_: &Seen) -> Say {
    calls("read_document", json!({"document": "main.tex", "start": HALVES[0].len()}))
        .and("read_selection", json!({}))
        .and("list_documents", json!({"after": ""}))
}

fn reads_again(seen: &Seen) -> Say {
    assert!(seen.hears("so what you know from these revisions or earlier ones is out of date"), "{}", seen.body);
    // Nobody can change anything with what was read before.
    let edit = |revision: &str| json!({"document": "main.tex", "revision": revision, "changes": [{"old": "ε² = 0", "new": "ε = 0"}]});
    calls("edit_document", edit("r1.0"))
        .and("edit_document", edit("r1.1"))
        .and("read_document", json!({"document": "main.tex", "start": 0}))
}

fn sees_all(seen: &Seen) -> Say {
    let results = seen.results();
    let refused = results.iter().filter(|result| result.contains("You have not read this revision")).count();
    assert_eq!(refused, 2, "{results:?}");
    assert!(seen.last().contains(BETWEEN), "{}", seen.last());
    says("Now I know what stands in between.")
}

fn what_somebody_writes_between_two_readings_is_noticed() {
    let usual: &[Step] = &[reads_both, reads_again, sees_all];
    // The provider does not take the conversation as it is, so what it was told has to be in the next window as well.
    let rolls: &[Step] = &[
        reads_both,
        |_| Say { is_wrong: true, ..Say::default() },
        |seen| {
            assert!(seen.hears("record of it that Lemma has put together"), "{}", seen.body);
            reads_again(seen)
        },
        sees_all,
    ];
    for moment in ["between", "during a tool", "taken back and done again", "paused", "new window"] {
        let world = world(if moment == "new window" { rolls } else { usual });
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", &HALVES.concat())]));
        let run = desk.ask("What does it say?", "auto");
        let request = desk.request("read_document");
        desk.answer(&request);
        let request = desk.request("read_selection");
        // The two are from different revisions, whatever comes next.
        desk.project.document("main.tex").insert(0, "%\n");
        let edge = "%\n".len() + HALVES[0].len();
        if moment == "between" {
            desk.project.document("main.tex").insert(edge, BETWEEN);
        }
        desk.project.selection = Some(("main.tex".into(), "%\n".len(), edge));
        desk.answer(&request);
        let request = desk.request("list_documents");
        let document = desk.project.document("main.tex");
        match moment {
            "during a tool" | "new window" => document.insert(edge, BETWEEN),
            "taken back and done again" => {
                document.insert(edge, BETWEEN);
                document.human(BETWEEN, "");
                document.insert(edge, BETWEEN);
            }
            "paused" => {
                assert_eq!(desk.call(json!({"op": "pause", "run": run}))["state"], "pausing");
                desk.answer(&request);
                desk.until("paused");
                desk.project.document("main.tex").insert(edge, BETWEEN);
                let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
                assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
            }
            _ => {}
        }
        if moment != "paused" {
            desk.answer(&request);
        }
        if moment == "new window" {
            // The model has not read yet what was noticed for this request.
            assert_eq!(desk.until("paused")["code"], "invalid_encrypted_content");
            let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
            assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
        }
        let done = desk.until("finished");
        assert_eq!(done["reason"], "answered", "{moment}: {done}");
        assert!(desk.project.effects.is_empty(), "{moment}");
        desk.close();
    }
}

fn what_is_taken_back_between_two_readings_is_no_news() {
    let world = world(&[reads_both, |seen| {
        assert!(!seen.hears("out of date:"), "{}", seen.body);
        says("I know all of it.")
    }]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", &HALVES.concat())]));
    desk.ask("What does it say?", "auto");
    let request = desk.request("read_document");
    desk.answer(&request);
    let request = desk.request("read_selection");
    let edge = HALVES[0].len();
    desk.project.document("main.tex").insert(edge, BETWEEN);
    desk.project.document("main.tex").human(BETWEEN, "");
    desk.project.selection = Some(("main.tex".into(), 0, edge));
    desk.answer(&request);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.requests().iter().filter(|tool| **tool == "read_document").count(), 1);
    desk.close();
}

fn whoever_may_only_read_changes_nothing() {
    let world = world(&[
        |seen| {
            let offered = seen.body.to_string();
            assert!(offered.contains("read_document") && offered.contains("read_build"));
            for tool in ["edit_document", "build_document", "edit_notebook", "run_cell"] {
                assert!(!offered.contains(&format!("\"name\":\"{tool}\"")), "{tool} is offered");
            }
            calls("read_document", json!({"document": "main.tex", "start": 0}))
        },
        // Nobody has offered any of these.
        |_| {
            let edit = json!({"document": "main.tex", "revision": "r1.0", "changes": [{"old": "Hence", "new": "So"}]});
            let cell = json!({"notebook": "n", "revision": "n0", "changes":
                [{"cell": "", "after": "", "kind": "code", "source": "1+1"}]});
            let run = json!({"notebook": "n", "revision": "n0", "session": "kernel-0", "cell": "c1"});
            calls("edit_document", edit)
                .and("build_document", json!({"document": "main.tex"}))
                .and("edit_notebook", cell)
                .and("run_cell", run)
        },
        |seen| {
            let results = seen.results();
            assert!(results[1..4].iter().all(|result| result.contains("lets you read here")), "{results:?}");
            assert!(results[4].contains("not available"), "{results:?}");
            says("The middle term is missing, but I may not change that.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Correct the square.", "read_only");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), PAPER);
    assert!(desk.project.operations.is_empty() && desk.project.builds.is_empty());
    assert!(desk.requests().iter().all(|tool| tool.starts_with("read_")));
    desk.close();
}

const FIX: [(&str, &str); 2] = [("= 1+ε²", "= 1+2ε+ε²"), ("Hence ε²", "Suppose ε²")];

/// The paper once both corrections are in it.
fn corrected() -> String {
    FIX.iter().fold(PAPER.to_owned(), |text, (old, new)| text.replace(old, new))
}

fn reads(_: &Seen) -> Say {
    calls("read_document", json!({"document": "main.tex", "start": 0}))
}

/// Both corrections as two calls of one answer.
fn corrects(seen: &Seen) -> Say {
    let edit = |(old, new): (&str, &str)| json!({"document": "main.tex", "revision": seen.revision(), "changes": [{"old": old, "new": new}]});
    calls("edit_document", edit(FIX[0])).and("edit_document", edit(FIX[1]))
}

fn nobody_trusts_a_project_by_accident() {
    let world = world(&[
        |seen| {
            assert!(!seen.hears("\"name\":\"edit_document\""), "nobody has said that this may change");
            let edit =
                json!({"document": "main.tex", "revision": "r1.0", "changes": [{"old": FIX[0].0, "new": FIX[0].1}]});
            calls("edit_document", edit)
        },
        |seen| {
            assert!(seen.results().iter().all(|result| result.contains("lets you read here")), "{:?}", seen.results());
            says("I may only read.")
        },
        |seen| {
            assert!(seen.hears("\"name\":\"edit_document\""), "the user trusts this one");
            says("I may change things here.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let start = |workspace: Value| {
        let mut start = json!({"op": "start", "prompt": "Correct both.", "workspace": {"project": "p-synthetic"}});
        start["workspace"].as_object_mut().unwrap().extend(workspace.as_object().unwrap().clone());
        start
    };
    for permission in ["auto", "ask"] {
        for trusted in [json!(false), Value::Null] {
            let start = start(json!({"permission": permission, "trusted": trusted}));
            assert_eq!(desk.refusal(start), "trust_required", "{permission} {trusted}");
        }
        assert_eq!(desk.refusal(start(json!({"permission": permission}))), "trust_required");
    }
    for trusted in [json!("yes"), json!(1)] {
        assert_eq!(desk.refusal(start(json!({"trusted": trusted}))), "invalid_request");
    }
    assert_eq!(world.questions().len(), 0);

    let first = desk.call(start(json!({})));
    assert_eq!(first["event"], "accepted", "{first}");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.operations.is_empty());
    desk.call(start(json!({"trusted": true})));
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
    whoever_allows_more_has_to_trust_the_project();
}

fn whoever_allows_more_has_to_trust_the_project() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let accepted =
        desk.call(json!({"op": "start", "prompt": "Correct both.", "workspace": {"project": "p-synthetic"}}));
    let run = &accepted["run"];
    let request = desk.request("read_document");
    let set = |permission: &str| json!({"op": "set_permission", "run": run, "permission": permission});
    for permission in ["ask", "auto"] {
        assert_eq!(desk.refusal(set(permission)), "trust_required");
        let mut denied = set(permission);
        denied["trusted"] = false.into();
        assert_eq!(desk.refusal(denied), "trust_required");
    }
    assert_eq!(desk.call(set("read_only"))["state"], "active", "less needs no trust");
    assert_eq!(desk.refusal(json!({"op": "pause", "run": run, "trusted": true})), "invalid_request");
    // Whoever goes on says it anew.
    assert_eq!(desk.call(json!({"op": "pause", "run": run}))["state"], "pausing");
    desk.answer(&request);
    desk.until("paused");
    let resume = |workspace: Value| json!({"op": "resume", "run": run, "workspace": workspace});
    assert_eq!(desk.refusal(resume(json!({"project": "p-synthetic", "permission": "auto"}))), "trust_required");
    assert_eq!(desk.call(resume(json!({"project": "p-synthetic"})))["state"], "active");
    let look = desk.request("read_changes");
    let mut trusted = set("auto");
    trusted["trusted"] = true.into();
    assert_eq!(desk.call(trusted)["state"], "active");
    desk.answer(&look);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn no_model_gets_lean_to_run_what_it_has_written() {
    const CODE: &str = "theorem t : 1 = 1 := by\n  rfl\n";
    let edits: Step = |seen| {
        let changes = json!([{"old": "rfl", "new": "run_tac do IO.println 1"}]);
        calls("edit_document", json!({"document": "a.lean", "revision": seen.revision(), "changes": changes}))
            .and("read_lean", json!({"document": "main.tex", "revision": "r1.0", "start": 0}))
            .and("read_lean", json!({"document": "a.lean", "revision": seen.revision(), "start": 4}))
    };
    let ends: Step = |seen| {
        let results = seen.results();
        assert!(results[2].contains("only the user can change this one"), "{results:?}");
        assert!(results[3].contains("Lean speaks only about Lean documents"), "{results:?}");
        assert!(results[4].contains("⊢"), "what Lean says already can be read: {results:?}");
        says("This is what I suggest.")
    };
    let script: &'static [Step] = Box::leak(Box::new([
        (|_| calls("read_document", json!({"document": "main.tex", "start": 0}))) as Step,
        |_| calls("read_document", json!({"document": "a.lean", "start": 0})),
        edits,
        ends,
    ]));
    for permission in ["auto", "ask"] {
        let world = world(script);
        let mut desk = Desk::open(&world, Project::new(&[("a.lean", CODE), ("main.tex", PAPER)]));
        desk.ask("Prove it.", permission);
        assert_eq!(desk.until("finished")["reason"], "answered", "{permission}");
        // Not even the host hears of it, and nobody is asked to agree to that.
        assert!(desk.project.operations.is_empty() && !desk.requests().contains(&"edit_document"));
        assert!(!desk.log.iter().any(|event| event["event"] == "approval_required"));
        assert_eq!(desk.project.text("a.lean"), CODE);
        desk.close();
    }
}

fn a_yes_that_comes_twice_counts_once() {
    let world = world(&[reads, corrects, |_| says("Both are corrected.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    // Somebody comes back after a crash and agrees then.
    let mut desk = Desk::open(&world, killed(desk));
    let yes = json!({"op": "approve", "id": "yes", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.call(yes.clone())["state"], "active");
    let edit = desk.request("edit_document");
    assert_eq!(edit["approval"], asked["approval"]);
    assert_eq!(desk.call(yes.clone())["state"], "active", "that is the same word");
    let mut another = yes.clone();
    another["id"] = "yes again".into();
    assert_eq!(desk.refusal(another.clone()), "approval_outdated");
    desk.answer(&edit);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.call(yes)["state"], "active", "nothing begins with that");
    assert_eq!(desk.call(another)["state"], "finished");
    assert_eq!(desk.project.effects, [format!("{run}.1"), format!("{run}.2")]);
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

/// A correction with two changes, and one that belongs to it.
const RELATED: [&[(&str, &str)]; 2] =
    [&[("(1+ε)²", "(1+ε)^2"), ("= 1+ε²", "= 1+2ε+ε^2")], &[("Hence ε² = 0", "Suppose ε^2 = 0")]];

fn relates(seen: &Seen, all: &[&[(&str, &str)]]) -> Say {
    let revision = seen.revision();
    let change = |(old, new): &(&str, &str)| json!({"old": old, "new": new});
    let edit = |changes: &&[(&str, &str)]| {
        json!({"document": "main.tex", "revision": revision,
        "changes": changes.iter().map(change).collect::<Vec<_>>()})
    };
    all.iter().map(edit).fold(says(""), |say, edit| say.and("edit_document", edit))
}

fn two_corrections_outlive_everything_that_goes_wrong() {
    for is_ours in [true, false] {
        let world = world(&[
            reads,
            |seen| relates(seen, &RELATED),
            |seen| {
                let results = seen.results();
                assert!(results[1].contains("\"revision\":\"r1.1\""), "the first one has happened: {results:?}");
                assert!(results[2].contains("You have not read this revision"), "{results:?}");
                assert!(seen.hears("so what you know from these revisions or earlier ones is out of date"));
                reads(seen)
            },
            |seen| {
                assert!(seen.last().contains("% checked by hand"), "{}", seen.last());
                relates(seen, &RELATED[1..])
            },
            |_| says("Both are corrected."),
        ]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Use one notation, and correct the square.", "ask");
        let asked = desk.until("approval_required");
        assert_eq!(asked["operations"].as_array().unwrap().len(), 2, "one answer is about both: {asked}");
        desk.until("paused");
        desk.call(json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true}));
        let first = desk.request("edit_document");
        // It happens, and nobody hears of that. Then the researcher goes on writing.
        assert_eq!(desk.project.answer(&first)["outcome"], "completed");
        desk.project.document("main.tex").human("Hence ε² = 0.", "Hence ε² = 0. % checked by hand");
        desk.project.document("main.tex").human("% checked by hand", "% checked by hand, twice");
        // Either Lemma ends or the host does. What the host has recorded with the change outlives both.
        let project = if is_ours { killed(desk) } else { desk.leave() };
        let mut desk = Desk::open(&world, project);
        let status = desk.call(json!({"op": "status", "run": run}));
        assert_eq!((&status["state"], &status["code"]), (&json!("paused"), &json!("action_unresolved")), "{status}");
        assert_eq!(desk.project.effects.len(), 1, "nothing happens before somebody goes on");
        let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
        desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
        let question = desk.until_reconcile();
        assert_eq!((&question["operation"], &question["arguments"]), (&first["operation"], &first["arguments"]));
        desk.answer(&question);
        // An earlier yes was about the earlier text, so the second one needs another.
        let again = desk.until("approval_required");
        assert_eq!(desk.project.effects.len(), 1);
        assert_eq!(again["operations"][0]["arguments"]["revision"], "r1.3");
        desk.until("paused");
        desk.call(json!({"op": "approve", "run": run, "approval": again["approval"], "trusted": true}));
        let done = desk.until("finished");
        assert_eq!(done["reason"], "answered", "{done}");
        let expected = RELATED.concat().iter().fold(PAPER.to_owned(), |text, (old, new)| text.replace(old, new));
        assert_eq!(desk.project.text("main.tex"), expected.replace("^2 = 0.", "^2 = 0. % checked by hand, twice"));
        assert!(!desk.log.iter().any(|event| event["event"] == "request" && event["operation"] == first["operation"]));
        // Whoever looks later sees who has done what, and who has agreed to it.
        let ours = format!("{run} 0");
        assert_eq!(desk.project.document("main.tex").authors(), [Some(&*ours), None, None, Some(&*ours)]);
        let history = desk.call(json!({"op": "history", "conversation": status["conversation"]}));
        let events = history["events"].as_array().unwrap();
        let edits: Vec<_> = events.iter().filter(|event| event["tool"] == "edit_document").collect();
        assert_eq!(edits.len(), 2, "{edits:?}");
        for (edit, operation) in edits.iter().zip(&desk.project.effects) {
            assert_eq!((&edit["operation"], &edit["outcome"]), (&json!(operation), &json!("completed")));
        }
        desk.close();
    }
}

fn what_nobody_knows_stays_open_until_somebody_does() {
    let world = world(&[reads, |seen| relates(seen, &RELATED[..1]), |_| says("The square is right.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct the square.", "auto");
    let first = desk.request("edit_document");
    desk.project.answer(&first);
    let mut project = killed(desk);
    // The host cannot read its own record for a while.
    for _ in 0..3 {
        let mut desk = Desk::open(&world, project);
        let status = desk.call(json!({"op": "status", "run": run}));
        assert_eq!(status["code"], "action_unresolved");
        let more = json!({"op": "start", "prompt": "And now?", "conversation": status["conversation"],
            "workspace": {"project": "p-synthetic"}});
        assert_eq!(desk.refusal(more), "run_open");
        let workspace = json!({"project": "p-synthetic", "trusted": true});
        desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
        let question = desk.until_reconcile();
        desk.send(json!({"op": "result", "run": run, "operation": question["operation"], "outcome": "unknown"}));
        assert_eq!(desk.until("paused")["code"], "action_unresolved");
        assert_eq!(world.questions().len(), 2, "the model has to wait as well");
        assert!(desk.requests().is_empty());
        project = desk.close();
    }
    let mut desk = Desk::open(&world, project);
    desk.call(json!({"op": "resume", "run": run, "workspace": {"project": "p-synthetic", "trusted": true}}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.effects, [format!("{run}.1")]);
    desk.close();
}

fn one_yes_is_for_one_batch() {
    let world = world(&[
        reads,
        corrects,
        |seen| {
            let changes = json!([{"old": "Suppose ε²", "new": "Assume ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert!(seen.last().contains("has said no"), "{}", seen.last());
            says("Then it stays like that.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    assert_eq!((&asked["run"], &asked["project"]), (&json!(run), &json!("p-synthetic")));
    let operations = asked["operations"].as_array().unwrap();
    assert_eq!(operations.len(), 2, "{asked}");
    assert_eq!(operations[1]["arguments"]["changes"], json!([{"old": FIX[1].0, "new": FIX[1].1}]));
    let paused = desk.until("paused");
    assert_eq!(paused["code"], "approval_required", "{paused}");
    assert_eq!(desk.project.text("main.tex"), PAPER, "nobody has said yes yet");
    let approve = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.call(approve.clone())["state"], "active");
    let again = desk.until("approval_required");
    assert_eq!(desk.project.text("main.tex"), corrected());
    let edits: Vec<_> =
        desk.log.iter().filter(|event| event["tool"] == "edit_document" && event["event"] == "request").collect();
    assert_eq!(edits.len(), 2);
    assert!(edits.iter().all(|edit| edit["approval"] == asked["approval"]));
    // The third one is something else, and the earlier answer says nothing about it.
    assert_ne!(again["approval"], asked["approval"]);
    desk.until("paused");
    assert_eq!(desk.refusal(approve), "approval_outdated");
    assert_eq!(
        desk.call(json!({"op": "reject", "run": run, "approval": again["approval"], "trusted": true}))["state"],
        "active"
    );
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn a_new_word_makes_an_approval_worthless() {
    let world = world(&[reads, corrects, |seen| {
        assert!(seen.results()[1..].iter().all(|result| result.starts_with("Not run.")), "{:?}", seen.results());
        says("As you wish.")
    }]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    let steered = desk.call(json!({"op": "steer", "run": run, "prompt": "Leave the last line alone."}));
    assert_eq!(steered["event"], "ack", "{steered}");
    let approve = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.refusal(approve), "approval_outdated");
    let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    assert!(desk.project.effects.is_empty());
    desk.close();
}

fn nobody_can_agree_to_something_else() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    let approve = |approval: Value| json!({"op": "approve", "run": run, "approval": approval, "trusted": true});
    assert_eq!(desk.refusal(approve("a0123456789ab".into())), "approval_outdated");
    // An answer cannot bring other arguments along.
    let mut other = approve(asked["approval"].clone());
    other["operations"] = json!([]);
    assert_eq!(desk.refusal(other), "invalid_request");
    // While they wait, the passage changes. The answer was about a text that is no longer there.
    desk.project.document("main.tex").human("= 1+ε²", "= (1+ε)(1+ε)");
    assert_eq!(desk.call(approve(asked["approval"].clone()))["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.effects.is_empty(), "{:?}", desk.project.effects);
    assert_eq!(desk.project.text("main.tex"), PAPER.replace("= 1+ε²", "= (1+ε)(1+ε)"));
    desk.close();
}

fn a_stop_while_somebody_is_asked_changes_nothing() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    desk.send(json!({"op": "stop", "run": run}));
    assert_eq!(desk.until("finished")["reason"], "stopped");
    let late = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.call(late)["state"], "finished");
    assert!(desk.project.operations.is_empty());
    desk.close();
    let database = rusqlite::Connection::open(world.home().join("host-studio/conversations.db")).unwrap();
    let work: String = database.query_row("SELECT work FROM run", [], |row| row.get(0)).unwrap();
    assert!(!work.contains(FIX[0].1), "nobody needs what was asked for any more: {work}");
}

fn a_stop_finds_out_whether_an_edit_was_in_time() {
    for is_in_time in [true, false] {
        let world = world(&[reads, corrects]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct both.", "auto");
        let request = desk.request("edit_document");
        let stop = desk.send(json!({"op": "stop", "run": run}));
        let withdrawn = desk.until("withdraw");
        assert_eq!(withdrawn["operation"], request["operation"]);
        if is_in_time {
            desk.answer(&request);
        } else {
            let (run, operation) = (&request["run"], &request["operation"]);
            desk.send(json!({"op": "result", "run": run, "operation": operation, "outcome": "refused",
                "code": "cancelled"}));
        }
        let finished = desk.until("finished");
        while !desk.log.iter().any(|event| event["id"] == json!(stop)) {
            desk.next();
        }
        assert_eq!((&finished["reason"], finished.get("code")), (&json!("stopped"), None), "{finished}");
        let told: Vec<_> =
            desk.log.iter().filter(|event| event["event"] == "tool" && event["tool"] == "edit_document").collect();
        assert_eq!(told.len(), 1);
        assert_eq!(told[0]["outcome"], if is_in_time { "completed" } else { "cancelled" });
        assert_eq!(desk.project.effects.len(), usize::from(is_in_time));
        assert_eq!(
            desk.requests().iter().filter(|tool| **tool == "edit_document").count(),
            1,
            "the second one has left"
        );
        desk.close();
    }
}

fn a_permission_that_is_taken_back_counts_at_once() {
    let world = world(&[reads, corrects, |seen| {
        let results = seen.results();
        assert!(results[1].contains("called off"), "{results:?}");
        assert!(results[2].contains("lets you read here"), "{results:?}");
        says("I have stopped changing things.")
    }]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    assert_eq!(desk.call(json!({"op": "set_permission", "run": run, "permission": "read_only"}))["state"], "active");
    let is_withdrawn = |event: &Value| event["event"] == "withdraw" && event["operation"] == request["operation"];
    if !desk.log.iter().any(is_withdrawn) {
        desk.until("withdraw");
    }
    let (run, operation) = (&request["run"], &request["operation"]);
    desk.send(json!({"op": "result", "run": run, "operation": operation, "outcome": "refused", "code": "cancelled"}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.effects.is_empty());
    desk.close();
}

/// Kills Lemma without a word. What the host has stays.
fn killed(desk: Desk) -> Project {
    let Desk { mut host, project, .. } = desk;
    host.child.kill().unwrap();
    host.child.wait().unwrap();
    project
}

fn an_edit_whose_end_got_lost_happens_once() {
    for (is_done, does_answer) in [(true, true), (false, true), (true, false)] {
        let world = world(&[
            reads,
            |seen| {
                let changes = json!([{"old": FIX[0].0, "new": FIX[0].1}]);
                calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
            },
            |_| says("That is all."),
        ]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct the square.", "auto");
        let request = desk.request("edit_document");
        if is_done {
            desk.project.answer(&request);
        }
        let project = killed(desk);
        let mut desk = Desk::open(&world, project);
        let state = desk.call(json!({"op": "status", "run": run}));
        assert_eq!(state["state"], "paused", "{state}");
        let resume = json!({"op": "resume", "run": run, "workspace": {"project": "p-synthetic", "permission": "auto", "trusted": true}});
        assert_eq!(desk.call(resume.clone())["state"], "active");
        let asked = desk.until_reconcile();
        assert_eq!((&asked["operation"], &asked["arguments"]), (&request["operation"], &request["arguments"]));
        if !does_answer {
            // Then nobody knows, and nothing further happens.
            let (run, operation) = (&asked["run"], &asked["operation"]);
            desk.send(json!({"op": "result", "run": run, "operation": operation, "outcome": "unknown"}));
            assert_eq!(desk.until("paused")["code"], "action_unresolved");
            assert_eq!(desk.call(resume)["state"], "active");
            assert_eq!(desk.until_reconcile()["operation"], request["operation"]);
        }
        desk.answer(&asked);
        let done = desk.until("finished");
        assert_eq!(done["reason"], "answered", "{done}");
        assert_eq!(desk.project.effects.len(), usize::from(is_done));
        let expected = if is_done { PAPER.replace(FIX[0].0, FIX[0].1) } else { PAPER.to_owned() };
        assert_eq!(desk.project.text("main.tex"), expected);
        assert!(!desk.requests().contains(&"edit_document"), "it was sent again");
        desk.close();
    }
}

fn the_same_answer_counts_once() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.answer(&request);
    desk.answer(&request);
    let unknown = json!({"op": "result", "run": request["run"], "operation": "o-of-nobody", "outcome": "unknown"});
    assert_eq!(desk.refusal(unknown), "unknown_operation");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.effects.len(), 2);
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn an_answer_that_makes_no_sense_decides_nothing() {
    let world = world(&[reads, |_| says("I see.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Read.", "read_only");
    let request = desk.request("read_document");
    let good = desk.project.answer(&request)["result"].clone();
    let wrong = |name: &str, value: Value| {
        let mut wrong = good.clone();
        wrong[name] = value;
        wrong
    };
    let answers = [
        wrong("document", "other.tex".into()),
        wrong("start", 1.into()),
        wrong("end", 7.into()),
        wrong("total", 1.into()),
        wrong("text", "x".repeat(40_000).into()),
        wrong("revision", Value::Null),
        json!([]),
    ];
    for result in answers {
        let command = json!({"op": "result", "run": request["run"], "operation": request["operation"],
            "outcome": "completed", "result": result});
        assert_eq!(desk.refusal(command), "invalid_result");
    }
    for (outcome, code) in [("refused", "whatever"), ("completed", "conflict"), ("done", "conflict")] {
        let command = json!({"op": "result", "run": request["run"], "operation": request["operation"],
            "outcome": outcome, "code": code});
        assert_eq!(desk.refusal(command), "invalid_request");
    }
    desk.answer(&request);
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_restored_project_waits_for_a_word_and_makes_old_plans_worthless() {
    let world = world(&[
        reads,
        corrects,
        |seen| {
            // The text reads the same, and still it is not the one that was read.
            assert!(seen.results()[2].contains("You have not read this revision"), "{:?}", seen.results());
            assert!(seen.hears("so what you know from these revisions or earlier ones is out of date"));
            reads(seen)
        },
        |seen| {
            assert!(seen.last().contains("\"revision\":\"r2.0\""), "{}", seen.last());
            says("I have read it again.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    let acknowledged = desk.call(json!({"op": "pause", "run": run}));
    assert_eq!(acknowledged["state"], "pausing", "that is not yet a promise");
    // What has begun still comes to its end.
    desk.answer(&request);
    desk.until("paused");
    let requests = desk.requests().len();
    desk.project.document("main.tex").reopen(PAPER);
    let status = desk.call(json!({"op": "status", "run": run}));
    assert_eq!(status["state"], "paused");
    assert_eq!(desk.requests().len(), requests, "nothing goes on by itself");
    let resume = |project: &str| json!({"op": "resume", "run": run, "workspace": {"project": project, "permission": "auto", "trusted": true}});
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run})), "project_required");
    assert_eq!(desk.refusal(resume("p-other")), "project_changed");
    assert_eq!(desk.call(resume("p-synthetic"))["state"], "active");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    assert_eq!(desk.project.text("main.tex"), PAPER, "the second edit was planned for another text");
    assert_eq!(desk.project.effects.len(), 1);
    desk.close();
}

fn a_build_belongs_to_the_text_it_was_made_from() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |_| calls("build_document", json!({"document": "main.tex"})),
        |_| calls("build_document", json!({"document": "main.tex"})),
        |seen| {
            let build = seen.head("build");
            assert_eq!(
                (&build["build"], &build["state"], &build["current"]),
                (&json!("b1"), &json!("failed"), &json!(true))
            );
            assert_eq!(build["diagnostics"][0]["message"], "Undefined control sequence.");
            let changes = json!([{"old": "\\undefinedmacro", "new": "\\varepsilon"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |_| calls("read_build", json!({"document": "main.tex"})),
        |seen| {
            assert_eq!(seen.head("build")["current"], false, "that one is about the earlier text");
            calls("build_document", json!({"document": "main.tex"}))
        },
        |seen| {
            let build = seen.head("build");
            assert_eq!((&build["build"], &build["state"]), (&json!("b2"), &json!("succeeded")));
            says("It builds again.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", "Let $\\undefinedmacro^2=0$.\n")]));
    desk.ask("Make it build.", "auto");
    let findings = desk.until("findings");
    assert_eq!(desk.until("finished")["reason"], "answered");
    let known: Vec<_> = findings["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| (&one["name"], &one["ok"], &one["outdated"]))
        .collect();
    assert_eq!(known, [(&json!("b1"), &json!(false), &json!(true)), (&json!("b2"), &json!(true), &json!(false))]);
    assert_eq!(desk.project.builds.len(), 2, "the same text was built twice");
    desk.close();
}

fn whoever_builds_by_hand_is_not_overruled() {
    let world = world(&[
        |_| calls("build_document", json!({"document": "main.tex"})),
        |seen| {
            assert!(seen.last().contains("The user decides when to build here"), "{}", seen.last());
            says("Please build it yourself.")
        },
    ]);
    let mut project = Project::new(&[("main.tex", PAPER)]);
    project.is_manual = true;
    let mut desk = Desk::open(&world, project);
    desk.ask("Does it build?", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.builds.is_empty());
    desk.close();
}

fn lean_answers_only_for_the_text_it_has_seen() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.lean", "start": 0})),
        |_| calls("read_lean", json!({"document": "main.lean", "revision": "r1.0", "start": 10})),
        |seen| {
            assert!(seen.last().contains("There is no result"), "{}", seen.last());
            calls("read_document", json!({"document": "main.lean", "start": 0}))
        },
        |seen| calls("read_lean", json!({"document": "main.lean", "revision": seen.revision(), "start": 10})),
        |seen| {
            assert_eq!(seen.head("goals")["goals"][0]["text"], "⊢ x ^ 2 = 0");
            says("One goal is left.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.lean", "theorem t : x ^ 2 = 0 := by\n  sorry\n")]));
    desk.ask("What is left to prove?", "read_only");
    let request = desk.request("read_lean");
    desk.project.document("main.lean").human("sorry", "simp");
    desk.answer(&request);
    // An answer from the session before it is about something else, whatever its text says.
    let request = desk.request("read_lean");
    let mut late = desk.project.answer(&request)["result"].clone();
    late["revision"] = "r1.0".into();
    let command = json!({"op": "result", "run": request["run"], "operation": request["operation"], "outcome": "completed",
        "result": late});
    assert_eq!(desk.refusal(command), "invalid_result");
    desk.project.lean_session = 2;
    desk.answer(&request);
    let findings = desk.until("findings");
    assert_eq!(findings["findings"][0]["name"], "lean-2");
    let done = desk.until("finished");
    assert_eq!((&done["reason"], done.get("evidence")), (&json!("answered"), None), "a goal is no evidence: {done}");
    desk.close();
}

fn writing_a_cell_runs_nothing() {
    let world = world(&[
        |seen| {
            assert!(!seen.body.to_string().contains("run_cell"));
            calls("read_notebook", json!({"notebook": "calc", "after": ""}))
        },
        |seen| {
            let change = json!([{"cell": "c1", "after": "", "kind": "code", "source": "(1+e)**2"},
                {"cell": "", "after": "c1", "kind": "code", "source": "e**2"}]);
            calls("edit_notebook", json!({"notebook": "calc", "revision": seen.revision(), "changes": change}))
        },
        |_| calls("read_notebook", json!({"notebook": "calc", "after": ""})),
        |seen| {
            let cells = seen.head("session")["cells"].clone();
            assert_eq!((cells[0].get("outputs"), &cells[0]["current"]), (None, &json!(false)), "{cells}");
            says("The cells are there. Nobody has run them.")
        },
    ]);
    let mut project = Project::new(&[("main.tex", PAPER)]);
    project.notebook.cells.push(("c1".into(), "1+e".into(), Some(("x0".into(), "1+e".into()))));
    let mut desk = Desk::open(&world, project);
    desk.ask("Write down how to compute the square.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!((desk.project.notebook.cells.len(), desk.project.notebook.executions), (2, 0));
    desk.close();
}

fn no_host_can_turn_on_execution() {
    let world = world(&[]);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    let hello = |requires: &[&str]| {
        json!({"v": 1, "op": "hello", "id": "h1", "capabilities": ["durable", "recovery", "workspace", "execution"],
            "requires": requires})
        .to_string()
    };
    host.send(&hello(&["execution"]));
    assert_eq!(host.event()["code"], "unsupported_capability");
    host.send(&hello(&["workspace"]));
    let ready = host.event();
    assert!(!ready["capabilities"].as_array().unwrap().contains(&json!("execution")), "{ready}");
    shut_down(host);
}

/// Only this build of the tests lets a cell run, and it runs nothing: the host makes up what comes out.
fn a_cell_runs_once_in_the_session_that_was_seen() {
    let world = world(&[
        |_| calls("read_notebook", json!({"notebook": "calc", "after": ""})),
        |seen| {
            let revision = seen.revision();
            calls("run_cell", json!({"notebook": "calc", "revision": revision, "session": "kernel-0", "cell": "c1"}))
        },
        |seen| {
            assert!(seen.last().contains("There is no result"), "the kernel has begun anew: {}", seen.last());
            calls("read_notebook", json!({"notebook": "calc", "after": ""}))
        },
        |seen| {
            let (revision, session) = (seen.revision(), seen.head("session")["session"].clone());
            calls("run_cell", json!({"notebook": "calc", "revision": revision, "session": session, "cell": "c1"}))
        },
        |_| says("It is 0."),
    ]);
    let capabilities = [&ALL[..], &["execution"]].concat();
    let begin = |world: &World, project| {
        let mut command = world.lemma(&["serve", "--stdio", "--profile", "studio"]);
        Desk::begin(command.env("EXECUTES", "1"), project, &capabilities)
    };
    let mut project = Project::new(&[("main.tex", PAPER)]);
    project.notebook.cells.push(("c1".into(), "e**2".into(), None));
    let mut desk = begin(&world, project);
    let run = desk.ask("Compute it.", "auto");
    let request = desk.request("run_cell");
    desk.project.notebook.session = 1;
    desk.answer(&request);
    let request = desk.request("run_cell");
    // It has run, and nobody hears of that before Lemma is gone.
    desk.project.answer(&request);
    let project = killed(desk);
    let mut desk = begin(&world, project);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    let asked = desk.until_reconcile();
    desk.answer(&asked);
    desk.answer(&asked);
    let findings = desk.until("findings");
    let found = &findings["findings"][0];
    assert_eq!((&found["kind"], &found["name"]), (&json!("computation"), &json!("x1")), "{findings}");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.notebook.executions, 1);
    desk.close();
}

fn a_large_artifact_comes_in_pieces() {
    let world = world(&[
        |_| calls("read_artifact", json!({"artifact": "out-1", "start": 0})),
        |seen| {
            let head = seen.head("artifact");
            assert_eq!(
                (&head["total"], &head["from"], &head["media"]),
                (&json!(3_000_000), &json!("x1"), &json!("text/plain"))
            );
            assert!(seen.last().len() < 40_000);
            calls("read_artifact", json!({"artifact": "out-1", "start": head["end"]}))
        },
        |seen| {
            assert_eq!(seen.head("artifact")["end"], 65_532, "a character is never cut");
            calls("read_artifact", json!({"artifact": "C:\\Users\\somebody\\out.txt", "start": 0}))
        },
        |seen| {
            assert!(seen.last().contains("no such thing"), "{}", seen.last());
            says("It is long.")
        },
    ]);
    let mut project = Project::new(&[("main.tex", PAPER)]);
    project.artifacts.insert("out-1".into(), "∑".repeat(1_000_000));
    let mut desk = Desk::open(&world, project);
    desk.ask("What is in the output?", "read_only");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_document_of_several_megabytes_is_read_piece_by_piece() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            assert!(seen.last().len() < 34_000);
            calls("read_document", json!({"document": "main.tex", "start": seen.head("total")["end"]}))
        },
        |_| says("That was the beginning."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", &long(60_000))]));
    desk.ask("Read the beginning.", "read_only");
    assert_eq!(desk.until("finished")["reason"], "answered");
    let most = desk.log.iter().map(|event| event.to_string().len()).max().unwrap();
    assert!(most < 4_000, "the text goes back to the host: {most}");
    desk.close();
}

fn a_host_hears_only_of_what_it_can_do() {
    let world = world(&[|seen| {
        let offered = seen.body.to_string();
        assert!(offered.contains("read_document"));
        for tool in ["read_selection", "edit_document", "build_document", "read_lean", "read_notebook", "read_artifact"]
        {
            assert!(!offered.contains(tool), "{tool}");
        }
        says("I can only read.")
    }]);
    let some = ["durable", "attach", "history", "recovery", "workspace"];
    let mut desk = Desk::offer(&world, Project::new(&[("main.tex", PAPER)]), &some, &[]);
    let start = |permission: &str| json!({"op": "start", "prompt": "Hello.", "workspace": {"project": "p-synthetic", "permission": permission, "trusted": true}});
    assert_eq!(desk.refusal(start("ask")), "capability_missing", "nobody could be asked");
    assert_eq!(desk.refusal(start("everything")), "invalid_request");
    assert_eq!(desk.refusal(json!({"op": "models"})), "unsupported_operation");
    let mut chosen = start("auto");
    chosen["model"] = "gpt-6.2-sol".into();
    assert_eq!(desk.refusal(chosen), "invalid_request");
    desk.ask("Hello.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_host_without_a_workspace_is_served_as_before() {
    let world = world(&[|seen| {
        assert!(!seen.body.to_string().contains("read_document"));
        says("Hello.")
    }]);
    let mut desk = Desk::offer(&world, Project::new(&[]), &["durable", "attach", "history", "usage"], &[]);
    for op in ["approve", "reject", "result", "set_permission", "models"] {
        assert_eq!(desk.refusal(json!({"op": op, "run": "r"})), "unsupported_operation");
    }
    let start =
        json!({"op": "start", "prompt": "Hi", "workspace": {"project": "p", "permission": "auto", "trusted": true}});
    assert_eq!(desk.refusal(start), "invalid_request");
    desk.start(json!({"prompt": "Hi"}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_host_can_say_what_it_cannot_do_without() {
    let world = world(&[]);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    let hello = |version: u32, requires: Value| {
        json!({"v": version, "op": "hello", "id": "h1", "capabilities": ["durable", "teleport"], "requires": requires})
            .to_string()
    };
    host.send(&hello(2, json!([])));
    assert_eq!(host.event()["code"], "unsupported_version");
    for requires in [json!(["teleport"]), json!(["recovery", "teleport"]), json!([7]), json!("durable")] {
        host.send(&hello(1, requires.clone()));
        assert_eq!(host.event()["code"], "unsupported_capability", "{requires}");
    }
    host.send(r#"{"v":1,"op":"list","id":"l1"}"#);
    assert_eq!(host.event()["code"], "hello_required", "none of that has opened a session");
    host.send(&hello(1, json!(["recovery", "workspace"])));
    let ready = host.event();
    let capabilities = ready["capabilities"].as_array().unwrap();
    assert!(capabilities.contains(&json!("workspace")) && !capabilities.contains(&json!("teleport")), "{ready}");
    shut_down(host);
}

fn a_host_chooses_a_model_and_gets_no_other() {
    for (provider, vendor) in [("openai", Vendor::OpenAi), ("anthropic", Vendor::Anthropic)] {
        let world = world(&[|_| says("One."), |_| says("Two.")]);
        let arguments = ["--provider", provider];
        let mut desk = Desk::offer(&world, Project::new(&[]), &ALL, &arguments);
        let list = desk.call(json!({"op": "models"}));
        let models = list["models"].as_array().unwrap();
        assert_eq!(models.len(), vendor.facts().models.len());
        let chosen = models.iter().rfind(|model| model["efforts"].as_array().unwrap().contains(&json!("low"))).unwrap();
        let model = &chosen["model"];
        let start =
            |model: &Value, effort: &str| json!({"op": "start", "prompt": "Hi", "model": model, "effort": effort});
        assert_eq!(desk.refusal(start(&"gpt-of-tomorrow".into(), "low")), "model_unsupported");
        assert_eq!(desk.refusal(start(model, "extreme")), "effort_unsupported");
        let mut first = start(model, "low");
        first["id"] = "s1".into();
        let accepted = desk.call(first.clone());
        desk.until("finished");
        // The same words with another effort are another question.
        first["effort"] = "high".into();
        assert_eq!(desk.refusal(first), "conflict");
        let other = models.iter().map(|other| &other["model"]).find(|other| *other != model).unwrap();
        let mut next =
            json!({"op": "start", "prompt": "And now?", "conversation": accepted["conversation"], "model": other});
        assert_eq!(desk.refusal(next.clone()), "model_changed");
        next.as_object_mut().unwrap().remove("model");
        desk.call(next);
        assert_eq!(desk.until("finished")["reason"], "answered");
        let path = if vendor == Vendor::OpenAi { Dialect::Responses } else { Dialect::Messages }.path();
        for request in world.server().requests(path) {
            let body = request.json();
            assert_eq!(&body["model"], model);
            let effort =
                if vendor == Vendor::OpenAi { &body["reasoning"]["effort"] } else { &body["output_config"]["effort"] };
            assert_eq!(effort, "low", "an effort stays until somebody changes it: {body}");
        }
        desk.close();
    }
}

fn the_keys_of_hosts_are_kept_apart() {
    let world = world(&[|_| says("Hello."), |_| says("Hello.")]);
    world.forget("host-studio/openai");
    world.forget("host-studio/anthropic");
    let key = |act: &str, profile: &str, provider: &str, more: &[&str], input: &str| {
        let arguments = [&["key", act, "--profile", profile, "--provider", provider], more].concat();
        let done = finish(&mut world.lemma(&arguments), input.as_bytes());
        assert!(!format!("{}{}", done.stdout, done.stderr).contains("sk-synthetic"), "a key was shown");
        done.code()
    };
    let has = |profile: &str, provider: &str| key("status", profile, provider, &[], "") == 0;
    assert_eq!(key("status", "studio", "openai", &[], ""), 1);
    for (profile, provider, secret) in
        [("studio", "openai", HOST_KEY), ("studio", "anthropic", NEW_KEY), ("other", "openai", OTHER_KEY)]
    {
        assert_eq!(key("set", profile, provider, &["--stdin"], &format!("{secret}\r\n")), 0);
    }
    assert!(has("studio", "openai") && has("studio", "anthropic") && !has("other", "anthropic"));
    // What nobody can read can still be deleted.
    world.save("host-other/anthropic", "{\"key\":");
    assert_eq!(key("status", "other", "anthropic", &[], ""), 2);
    assert_eq!(key("remove", "other", "anthropic", &[], ""), 0);
    assert_eq!(key("status", "other", "anthropic", &[], ""), 1);
    // Something that is no key replaces none.
    for wrong in ["", "short", "sk-synthetic key with spaces", "sk-synthetic\nsecond line"] {
        assert_eq!(key("set", "studio", "openai", &["--stdin"], wrong), 2, "{wrong:?}");
    }
    let mut desk = Desk::offer(&world, Project::new(&[]), &ALL, &[]);
    desk.start(json!({"prompt": "Hi"}));
    desk.until("finished");
    desk.close();
    assert_eq!(world.questions()[0].header("authorization"), format!("Bearer {HOST_KEY}"));
    let mut desk = Desk::offer(&world, Project::new(&[]), &ALL, &["--provider", "anthropic"]);
    desk.start(json!({"prompt": "Hi"}));
    desk.until("finished");
    desk.close();
    assert_eq!(
        world.server().requests(Dialect::Messages.path())[0].header("authorization"),
        format!("Bearer {NEW_KEY}")
    );
    assert_eq!(key("remove", "studio", "openai", &[], ""), 0);
    assert_eq!(key("remove", "studio", "openai", &[], ""), 1);
    assert!(!has("studio", "openai") && has("studio", "anthropic") && has("other", "openai"));
    // The command line has a key and maybe a plan, and another host has a key. None of them pays for this one.
    let mut desk = Desk::offer(&world, Project::new(&[]), &["durable", "attach", "history"], &[]);
    let before = world.connections();
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "Hi"})), "api_key_required");
    assert_eq!(desk.refusal(json!({"op": "start", "prompt": "Hi", "auth": "chatgpt"})), "auth_not_allowed");
    assert_eq!(world.connections(), before);
    desk.close();
}

fn a_key_is_never_an_argument() {
    let world = world(&[]);
    for arguments in [
        &["key", "set", "--profile", "studio", "--provider", "openai", HOST_KEY][..],
        &["key", "set", "--profile", "studio", "--provider", "openai", "--key", HOST_KEY],
        &["key", "set", "--profile", HOST_KEY, "--provider", "openai"],
        &["key", "set", "--provider", "openai", "--stdin"],
        &["key", "set", "--profile", "studio", "--stdin"],
        &["key", "set", "--profile", "studio", "--provider", "openai", "--workspace", "wrkspc_1"],
        &["key", "show", "--profile", "studio", "--provider", "openai"],
        &["key"],
    ] {
        let done = finish(&mut world.lemma(arguments), b"");
        assert_eq!(done.code(), 2, "{arguments:?}");
        assert!(!format!("{}{}", done.stdout, done.stderr).contains("synthetic"), "{}", done.stderr);
        assert!(!world.was_needed(), "{arguments:?}");
    }
    // Without a console nobody can hide what is typed, so nothing is read.
    let done = finish(
        &mut world.lemma(&["key", "set", "--profile", "studio", "--provider", "openai"]),
        b"sk-synthetic-visible\n",
    );
    assert_eq!(done.code(), 2);
    assert!(done.stderr.contains("--stdin"), "{}", done.stderr);
}

fn a_key_that_is_replaced_while_somebody_is_asked_pays_for_nothing_more() {
    for is_replaced in [true, false] {
        let world = world(&[reads, corrects, reads, corrects, |_| says("Done.")]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct both.", "ask");
        let asked = desk.until("approval_required");
        desk.until("paused");
        if is_replaced {
            world.save("host-studio/openai", NEW_KEY)
        } else {
            world.forget("host-studio/openai")
        }
        let approve = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
        let code = desk.refusal(approve.clone());
        assert_eq!(code, if is_replaced { "payer_changed" } else { "api_key_required" });
        assert!(desk.project.effects.is_empty());
        assert_eq!(world.questions().len(), 2);
        if is_replaced {
            // Whoever goes on with the new key asks again, and nothing that somebody has agreed to comes along.
            let status = desk.call(json!({"op": "status", "run": run}));
            assert_eq!(desk.call(json!({"op": "stop", "run": run}))["reason"], "stopped");
            let payer = desk.call(json!({"op": "list"}))["payer"].clone();
            let next = desk.call(json!({"op": "start", "prompt": "Correct both.", "payer": payer,
                "conversation": status["conversation"], "workspace": {"project": "p-synthetic", "permission": "ask", "trusted": true}}));
            let again = desk.until("approval_required");
            assert_eq!(again["run"], next["run"]);
            desk.until("paused");
            assert_eq!(desk.refusal(approve), "payer_changed");
            let old = json!({"op": "approve", "run": next["run"], "approval": asked["approval"], "trusted": true});
            assert_eq!(desk.refusal(old), "approval_outdated");
            assert!(desk.project.effects.is_empty());
            desk.call(json!({"op": "approve", "run": next["run"], "approval": again["approval"], "trusted": true}));
            while desk.until("finished")["run"] != next["run"] {}
            assert_eq!(desk.project.text("main.tex"), corrected());
        }
        desk.close();
    }
}

fn a_key_that_is_removed_during_a_tool_ends_the_run_before_the_next_request() {
    let world = world(&[reads]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Read.", "read_only");
    let request = desk.request("read_document");
    world.forget("host-studio/openai");
    desk.answer(&request);
    let paused = desk.until("paused");
    assert_eq!(paused["code"], "api_key_required", "{paused}");
    assert_eq!(world.questions().len(), 1);
    desk.close();
}

fn a_lost_pipe_leaves_an_open_edit_open() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.project.answer(&request);
    let Desk { mut host, project, .. } = desk;
    host.stdin.take();
    // It leaves by itself, and nobody has to kill it.
    let status = support::wait(&mut host.child);
    assert_eq!(status.code(), Some(0));
    let mut desk = Desk::open(&world, project);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    let asked = desk.until_reconcile();
    assert_eq!(asked["operation"], request["operation"]);
    desk.answer(&asked);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), corrected());
    assert_eq!(desk.project.effects.len(), 2);
    desk.close();
}

fn a_new_session_goes_on_without_a_gap_or_a_repeat() {
    let world = world(&[reads, corrects, |_| says("Both are corrected.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    desk.until("approval_required");
    let last = desk.until("paused")["seq"].as_u64().unwrap();
    let numbers = |log: &[Value]| -> Vec<u64> {
        log.iter().filter(|event| event["event"] != "attached").filter_map(|event| event["seq"].as_u64()).collect()
    };
    let mut seen = numbers(&desk.log);
    let project = killed(desk);
    let mut desk = Desk::open(&world, project);
    let asked = {
        let page = desk.call(json!({"op": "history", "conversation": Value::Null, "run": run}));
        assert_eq!(page["code"], "invalid_request");
        desk.send(json!({"op": "attach", "run": run, "after_seq": last - 2}));
        let asked = desk.until("approval_required");
        desk.until("paused");
        asked
    };
    desk.log.clear();
    let approve = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.call(approve)["state"], "active", "whoever comes later can still decide");
    desk.until("finished");
    seen.extend(numbers(&desk.log));
    assert_eq!(seen, (1..=seen.len() as u64).collect::<Vec<_>>());
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn a_host_that_reads_nothing_can_still_stop() {
    let world = world(&[|_| Say {
        text: "word ".repeat(200_000),
        ..reads(&Seen { body: json!({}), dialect: Dialect::Responses })
    }]);
    let mut host = Host::start_unread(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    host.send(&json!({"v": 1, "op": "hello", "id": "h1", "capabilities": ALL}).to_string());
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    host.send(&json!({"v": 1, "op": "start", "id": "s1", "prompt": "Talk.", "workspace": workspace}).to_string());
    let start = std::time::Instant::now();
    while world.questions().is_empty() {
        assert!(start.elapsed() < support::PATIENCE);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // A megabyte fits nowhere on the way, so by now everything waits for this host.
    std::thread::sleep(std::time::Duration::from_millis(300));
    host.send(&json!({"v": 1, "op": "shutdown", "id": "q1"}).to_string());
    host.read();
    let status = support::wait(&mut host.child);
    assert_eq!(status.code(), Some(0));
    assert_eq!(world.questions().len(), 1);
}

fn persist_settles_a_question_with_the_work_in_front_of_it() {
    let world = world(&[
        |seen| {
            assert!(seen.body.to_string().contains("\"name\":\"report\""));
            reads(seen)
        },
        |seen| {
            let changes = json!([{"old": FIX[0].0, "new": FIX[0].1}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |_| calls("build_document", json!({"document": "main.tex"})),
        |_| Say {
            text: "The middle term was missing: (1+ε)² = 1+2ε+ε².".into(),
            ..calls("report", json!({"status": "complete"}))
        },
        |_| Say {
            text: "I have looked again, and (1+ε)² = 1+2ε+ε² stands.".into(),
            ..calls("report", json!({"status": "complete"}))
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    desk.start(json!({"prompt": "Correct the square and make sure.", "persist": true, "workspace": workspace}));
    let done = desk.until("finished");
    // It builds, and that proves nothing about the mathematics.
    assert_eq!((&done["reason"], done.get("evidence")), (&json!("answered"), None), "{done}");
    assert_eq!(desk.project.text("main.tex"), PAPER.replace(FIX[0].0, FIX[0].1));
    assert_eq!(desk.project.builds.len(), 1);
    desk.close();
}

const NOTE: &str = "Let $x^2=0$.\nThen $(1+x)^2=1+x^2$.\n";

/// From the selection to a document that builds, with a mistake on the way.
const CORRECTION: &[Step] = &[
    |_| calls("read_selection", json!({})),
    |seen| {
        let changes = json!([{"old": "=1+x^2$", "new": "=1+2x+\\undefinedmacro^2$"}]);
        calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
    },
    |_| calls("build_document", json!({"document": "main.tex"})),
    |seen| {
        assert_eq!(seen.head("diagnostics")["diagnostics"][0]["severity"], "error");
        let changes = json!([{"old": "\\undefinedmacro", "new": "x"}]);
        calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
    },
    |_| calls("build_document", json!({"document": "main.tex"})),
    |seen| {
        assert_eq!(seen.head("build")["state"], "succeeded");
        says("The term 2x was missing. The document builds, which does not prove the formula.")
    },
];

fn selected() -> Project {
    let mut project = Project::new(&[("main.tex", NOTE)]);
    let start = NOTE.find("$(1+x)").unwrap();
    project.selection = Some(("main.tex".into(), start, NOTE.rfind('.').unwrap()));
    project
}

/// One session from its first line to its last, in which somebody agrees to everything.
fn correct(world: &World) -> (Desk, String) {
    let mut desk = Desk::open(world, selected());
    desk.call(json!({"op": "models"}));
    let run = desk.ask("What is wrong with this formula? Correct it.", "ask");
    for _ in 0..2 {
        let asked = desk.until("approval_required");
        desk.until("paused");
        let approve = json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
        assert_eq!(desk.call(approve)["state"], "active");
    }
    (desk, run)
}

fn the_whole_way_of_a_correction() {
    let world = world(CORRECTION);
    let (mut desk, run) = correct(&world);
    let findings = desk.until("findings");
    let done = desk.until("finished");
    assert_eq!((&done["reason"], done.get("evidence")), (&json!("answered"), None), "{done}");
    let last = findings["findings"].as_array().unwrap().last().unwrap();
    assert_eq!((&last["revision"], &last["ok"], &last["outdated"]), (&json!("r1.2"), &json!(true), &json!(false)));
    assert_eq!(desk.project.text("main.tex"), NOTE.replace("=1+x^2", "=1+2x+x^2"));
    assert_eq!(desk.project.effects, [format!("{run}.1"), format!("{run}.2")]);
    let before = desk.log.len();
    let project = desk.close();
    assert!(before > 0);
    // Somebody comes back and looks at everything once more. Nothing of it happens again.
    let mut desk = Desk::open(&world, project);
    desk.send(json!({"op": "attach", "run": run, "after_seq": 0}));
    let again = desk.until("finished");
    assert_eq!(again, done);
    assert_eq!((desk.project.effects.len(), desk.requests().len(), world.questions().len()), (2, 0, CORRECTION.len()));
    desk.close();
}

fn the_whole_way_without_permission_to_change() {
    let world = world(&[
        |_| calls("read_selection", json!({})),
        |seen| {
            let changes = json!([{"old": "=1+x^2$", "new": "=1+2x+x^2$"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert!(seen.last().contains("lets you read here"), "{}", seen.last());
            says("The term 2x is missing. I may not change it.")
        },
    ]);
    let mut desk = Desk::open(&world, selected());
    desk.ask("What is wrong with this formula?", "read_only");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!((desk.project.text("main.tex"), desk.project.operations.len()), (NOTE, 0));
    desk.close();
}

fn a_stop_of_an_open_question_says_that_it_is_open() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.send(json!({"op": "result", "run": run, "operation": request["operation"], "outcome": "pending"}));
    desk.send(json!({"op": "result", "run": run, "operation": request["operation"], "outcome": "unknown"}));
    assert_eq!(desk.until("paused")["code"], "action_unresolved");
    desk.send(json!({"op": "stop", "run": run}));
    let done = desk.until("finished");
    assert_eq!((&done["reason"], &done["code"]), (&json!("stopped"), &json!("action_unresolved")), "{done}");
    desk.close();
}

/// Gives everything that has another name each time the name that the page uses.
pub fn named(talk: &[(char, Value)]) -> Vec<String> {
    let mut names: Vec<(String, String)> = Vec::new();
    let mut commands = 0;
    for (side, line) in talk {
        for (field, letter) in
            [("/run", 'r'), ("/conversation", 'c'), ("/approval", 'a'), ("/payer", 'k'), ("/settings/payer", 'k')]
        {
            let name = line.pointer(field).and_then(Value::as_str);
            if let Some(name) = name.filter(|name| !names.iter().any(|(known, _)| known == name)) {
                let number = names.iter().filter(|(_, new)| new.starts_with(letter)).count() + 1;
                names.push((name.into(), format!("{letter}{number}")));
            }
        }
        // What is kept is named wherever somebody speaks of it.
        for name in
            line.to_string().split('"').filter(|word| ["art-", "ev-", "job-"].iter().any(|kind| word.starts_with(kind)))
        {
            let kind = &name[..=name.find('-').unwrap()];
            if !names.iter().any(|(known, _)| known == name) {
                let number = names.iter().filter(|(_, new)| new.starts_with(kind)).count() + 1;
                names.push((name.into(), format!("{kind}{number}")));
            }
        }
        if *side == '→' && line["op"] != "hello" {
            commands += 1;
            // These come first, because what a conversation gets to be called can be the name of a command.
            names.insert(0, (line["id"].as_str().unwrap().into(), format!("n{commands}")));
        }
    }
    let rename = |(side, line): &(char, Value)| {
        let mut line = line.to_string();
        for (name, new) in &names {
            line = line
                .replace(&format!("\"{name}\""), &format!("\"{new}\""))
                .replace(&format!("\"{name}."), &format!("\"{new}."));
        }
        let mut line = serde_json::from_str::<Value>(&line).unwrap();
        for listed in line.get_mut("conversations").and_then(Value::as_array_mut).into_iter().flatten() {
            listed["updated"] = 1_790_000_000_000_u64.into();
        }
        if let Some(created) = line.pointer_mut("/result/created") {
            *created = 1_790_000_000_000_u64.into();
        }
        format!("{side} {line}")
    };
    talk.iter().map(rename).collect()
}

/// A no, a conflict, an answer that gets lost and a pause.
fn endure() -> [Vec<String>; 2] {
    let world = world(&[
        |_| {
            let read = json!({"document": "main.tex", "start": 0});
            calls("read_document", read).and("read_artifact", json!({"artifact": "output-1", "start": 0}))
        },
        |seen| changes_note(seen, "=1+x^2$", "=1$"),
        |seen| {
            assert!(seen.last().contains("has said no"), "{}", seen.last());
            changes_note(seen, "=1+x^2$", "=1+2x$")
        },
        |seen| {
            assert!(seen.last().contains("Somebody has changed this text"), "{}", seen.last());
            calls("read_document", json!({"document": "main.tex", "start": 0}))
        },
        |seen| changes_note(seen, "=1+x^2.$", "=1+2x.$"),
        |_| says("The square of x is 0, so 2x is what remains."),
    ]);
    let mut project = Project::new(&[("main.tex", NOTE)]);
    project.artifacts.insert("output-1".into(), "x^2 = 0\n".into());
    let mut desk = Desk::open(&world, project);
    let run = desk.ask("Correct the formula.", "ask");
    let decide = |desk: &mut Desk, op: &str| {
        let asked = desk.until("approval_required");
        desk.until("paused");
        assert_eq!(
            desk.call(json!({"op": op, "run": run, "approval": asked["approval"], "trusted": true}))["state"],
            "active"
        );
    };
    decide(&mut desk, "reject");
    decide(&mut desk, "approve");
    let request = desk.request("edit_document");
    desk.project.document("main.tex").human("=1+x^2$", "=1+x^2.$");
    desk.answer(&request);
    decide(&mut desk, "approve");
    let request = desk.request("edit_document");
    // It happens, and nobody hears of it.
    desk.project.answer(&request);
    let first = named(&desk.talk);
    let mut desk = Desk::open(&world, killed(desk));
    let workspace = json!({"project": desk.project.id, "permission": "ask", "trusted": true});
    desk.call(json!({"op": "status", "run": run}));
    desk.send(json!({"op": "resume", "run": run, "workspace": workspace}));
    let request = desk.until_reconcile();
    assert_eq!(desk.call(json!({"op": "pause", "run": run}))["state"], "pausing");
    desk.answer(&request);
    assert_eq!(desk.until("paused")["code"], "held");
    desk.send(json!({"op": "resume", "run": run, "workspace": workspace}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), NOTE.replace("=1+x^2$", "=1+2x.$"));
    assert_eq!(desk.project.effects.len(), 1);
    let second = named(&desk.talk);
    desk.close();
    [first, second]
}

fn changes_note(seen: &Seen, old: &str, new: &str) -> Say {
    let revision = seen.head("line")["revision"].clone();
    calls("edit_document", json!({"document": "main.tex", "revision": revision, "changes": [{"old": old, "new": new}]}))
}

fn the_protocol_page_shows_what_really_happens() {
    let world = world(CORRECTION);
    let (mut desk, _) = correct(&world);
    desk.until("finished");
    let mut talk = named(&desk.talk);
    desk.close();
    talk.extend(endure().into_iter().flatten().chain(takes_back()).chain(super::papers::said()));
    // Git can have written it with the line endings of Windows.
    let page = include_str!("../../docs/protocol.md").replace("\r\n", "\n");
    let part = |name: &str| page.split(&format!("## {name}\n")).nth(1).unwrap().split("\n## ").next().unwrap();
    is_said(part("Working in a project"), &talk, 25);
    is_said(part("Another key"), &pays_anew(), 6);
    is_said(part("Commands and replies"), &greets(), 7);
}

/// Whether all of these lines, and at least so many, have really been said.
pub fn is_said(part: &str, talk: &[String], least: usize) {
    let mut lines = 0;
    for line in part.lines().filter(|line| line.starts_with(['→', '←'])) {
        let (side, line) = line.split_once(' ').unwrap();
        let line = format!("{side} {}", serde_json::from_str::<Value>(line).unwrap());
        assert!(talk.contains(&line), "nobody has said this:\n{line}\nbut this:\n{}", talk.join("\n"));
        lines += 1;
    }
    assert!(lines >= least, "{lines}");
}

/// Somebody forbids a change that has already left.
fn takes_back() -> Vec<String> {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| changes_note(seen, "=1+x^2$", "=1+2x$"),
        |_| says("Then it stays like that."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", NOTE)]));
    let run = desk.ask("Correct the formula.", "auto");
    let request = desk.request("edit_document");
    desk.call(json!({"op": "set_permission", "run": run, "permission": "read_only"}));
    let (run, operation) = (&request["run"], &request["operation"]);
    desk.send(json!({"op": "result", "run": run, "operation": operation, "outcome": "refused", "code": "cancelled"}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.effects.is_empty());
    let talk = named(&desk.talk);
    desk.close();
    talk
}

/// Goes on in a conversation after its key was replaced.
fn pays_anew() -> Vec<String> {
    let world = world(&[|_| says("That is 0."), |_| says("That is 0 as well.")]);
    let mut desk = Desk::open(&world, Project::new(&[]));
    let accepted = desk.call(json!({"op": "start", "prompt": "What is t^2 modulo t^2?"}));
    desk.until("finished");
    let first = desk.call(json!({"op": "status", "run": accepted["run"]}))["payer"].clone();
    // The page begins here.
    desk.talk.retain(|(side, line)| *side == '→' && line["op"] == "start");
    (desk.talk[0].1["payer"], desk.talk[0].1["run"]) = (first, accepted["run"].clone());
    world.save("host-studio/openai", NEW_KEY);
    let mut start = json!({"op": "start", "prompt": "And t^3?", "conversation": accepted["conversation"]});
    assert_eq!(desk.refusal(start.clone()), "payer_changed");
    start["payer"] = desk.call(json!({"op": "list"}))["payer"].clone();
    assert_eq!(desk.call(start)["event"], "accepted");
    desk.until("finished");
    let talk = named(&desk.talk);
    desk.close();
    talk
}

/// The two ways to begin.
fn greets() -> Vec<String> {
    let world = world(&[|_| says("Hello!")]);
    let mut talk = Vec::new();
    for capabilities in [Value::Null, json!(["durable", "attach", "history", "usage"])] {
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
        let mut say = |host: &mut Host, line: Value| {
            host.send(&line.to_string());
            talk.push(format!("→ {line}"));
            talk.push(format!("← {}", host.event()));
        };
        let mut hello = json!({"v": 1, "op": "hello", "id": "h1"});
        let is_plain = capabilities.is_null();
        if !is_plain {
            hello["capabilities"] = capabilities;
        }
        say(&mut host, hello);
        if is_plain {
            say(&mut host, json!({"v": 1, "op": "start", "id": "s1", "prompt": "hello"}));
            talk.extend([host.event(), host.event()].map(|event| format!("← {event}")));
        }
        shut_down(host);
    }
    talk
}

fn a_stop_right_before_an_edit_leaves_keeps_it_here() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    desk.send(json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true}));
    // Lemma looks once more before it does what was agreed to.
    let look = desk.request("read_changes");
    let stop = desk.send(json!({"op": "stop", "run": run}));
    let withdrawn = desk.until("withdraw");
    assert_eq!(withdrawn["operation"], look["operation"]);
    let done = desk.until("finished");
    assert_eq!((&done["reason"], done.get("code")), (&json!("stopped"), None), "{done}");
    while !desk.log.iter().any(|event| event["id"] == json!(stop)) {
        desk.next();
    }
    assert!(!desk.requests().contains(&"edit_document"));
    assert!(desk.project.effects.is_empty());
    desk.close();
}

fn an_approval_ends_with_the_permission_it_was_asked_under() {
    let world = world(&[reads, corrects, |_| says("Both are corrected.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let first = desk.until("approval_required");
    desk.until("paused");
    // Nothing is going on that could hear of another permission. Whoever goes on says which one holds.
    let set = json!({"op": "set_permission", "run": run, "permission": "auto"});
    assert_eq!(desk.refusal(set), "not_active");
    let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    let second = desk.until("approval_required");
    desk.until("paused");
    assert_ne!(first["approval"], second["approval"]);
    assert_eq!(first["operations"], second["operations"]);
    let approve = |asked: &Value| json!({"op": "approve", "run": run, "approval": asked["approval"], "trusted": true});
    assert_eq!(desk.refusal(approve(&first)), "approval_outdated");
    assert!(desk.project.effects.is_empty());
    assert_eq!(desk.call(approve(&second))["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn whatever_follows_works_in_the_same_place() {
    let world = world(&[
        reads,
        |_| says("I have read it."),
        corrects,
        |seen| {
            assert!(seen.last().contains("lets you read here"), "{}", seen.last());
            says("I may only read.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let accepted = desk.call(json!({"op": "start", "prompt": "Read.",
        "workspace": {"project": "p-synthetic", "permission": "read_only"}}));
    let request = desk.request("read_document");
    let queued = desk.call(json!({"op": "queue", "conversation": accepted["conversation"], "prompt": "Correct both."}));
    assert_eq!(queued["state"], "queued");
    desk.answer(&request);
    desk.until("finished");
    assert_eq!(desk.until("finished")["run"], queued["run"]);
    assert!(desk.project.effects.is_empty());
    desk.close();
}

fn both_providers_can_work_in_a_project() {
    let world = world(&[reads, corrects, |_| says("Both are corrected.")]);
    let mut desk = Desk::offer(&world, Project::new(&[("main.tex", PAPER)]), &ALL, &["--provider", "anthropic"]);
    desk.ask("Correct both.", "auto");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    assert_eq!(desk.project.text("main.tex"), corrected());
    assert_eq!((world.server().requests(Dialect::Messages.path()).len(), world.questions().len()), (3, 0));
    desk.close();
}

/// What a file has besides its text stays with the host. Here that is a mark at the beginning.
const EDGES: &str = "e\u{301}=𝔪\r\n∑\r\nx\u{301}";

fn a_place_is_counted_in_bytes_up_to_both_edges() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            assert_eq!(seen.last().split_once('\n').unwrap().1, EDGES);
            let changes = json!([{"old": "e\u{301}=", "new": "𝔞="}, {"old": "𝔪\r\n∑", "new": "𝔪\r\n\r\n∏"}, {"old": "x\u{301}", "new": ""}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert_eq!(
                seen.head("changes")["changes"],
                json!([{"start": 0, "end": 5}, {"start": 5, "end": 16}, {"start": 18, "end": 18}])
            );
            calls("read_document", json!({"document": "main.tex", "start": 18}))
        },
        |seen| {
            assert_eq!((&seen.head("total")["end"], &seen.head("total")["total"]), (&json!(18), &json!(18)));
            says("Done.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", EDGES)]));
    desk.ask("Change all of it.", "auto");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered", "{done}");
    assert_eq!(desk.project.text("main.tex"), "𝔞=𝔪\r\n\r\n∏\r\n");
    desk.close();
}

fn another_key_sees_a_run_and_cannot_go_on_with_it() {
    let world = world(&[reads, reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    desk.request("read_document");
    let project = killed(desk);
    world.save("host-studio/openai", NEW_KEY);
    let mut desk = Desk::open(&world, project);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    assert_eq!(desk.call(json!({"op": "attach", "run": run, "after_seq": 0}))["state"], "paused");
    let status = desk.call(json!({"op": "status", "run": run}));
    let list = desk.call(json!({"op": "list"}));
    let listed = &list["conversations"][0];
    assert_eq!((&listed["payer"], &listed["project"]), (&status["payer"], &json!("p-synthetic")));
    assert_ne!(list["payer"], status["payer"]);
    assert_eq!(desk.refusal(json!({"op": "resume", "run": run, "workspace": workspace})), "payer_changed");
    // Not even somebody who agrees to the new key takes over what the earlier one has begun.
    let next = json!({"op": "start", "prompt": "Correct both.", "conversation": status["conversation"],
        "workspace": workspace, "payer": list["payer"]});
    assert_eq!(desk.refusal(next.clone()), "run_open");
    assert_eq!((world.questions().len(), desk.requests().len()), (1, 0));
    // Anybody can end it. What comes then is a question of its own.
    assert_eq!(desk.call(json!({"op": "stop", "run": run}))["reason"], "stopped");
    let accepted = desk.call(next);
    assert_eq!(accepted["event"], "accepted", "{accepted}");
    while desk.until("finished")["run"] != accepted["run"] {}
    assert_eq!(desk.project.text("main.tex"), corrected());
    let paid = |run: &Value, desk: &mut Desk| desk.call(json!({"op": "status", "run": run}))["payer"].clone();
    assert_eq!(
        (paid(&json!(run), &mut desk), paid(&accepted["run"], &mut desk)),
        (status["payer"].clone(), list["payer"].clone())
    );
    desk.close();
}

/// This is only about the simulated host. What it says about changes has to be true, or no test here means anything.
fn a_list_of_changes_says_who_has_made_each() {
    let mut project = Project::new(&[("d", "one two three four five")]);
    let ask = |project: &mut Project, tool: &str, arguments: Value| {
        let operation = format!("o{}", project.operations.len());
        project.answer(&json!({"event": "request", "run": "r", "operation": operation, "project": "p-synthetic",
            "group": {"amendments": 0}, "tool": tool, "arguments": arguments}))["result"]
            .clone()
    };
    let edit = json!({"document": "d", "revision": "r1.0",
        "changes": [{"old": "four", "new": "4"}, {"old": "two", "new": "second"}]});
    let places = ask(&mut project, "edit_document", edit)["changes"].clone();
    assert_eq!(places, json!([{"start": 17, "end": 18}, {"start": 4, "end": 10}]), "in the order of the request");
    let since = json!({"document": "d", "revision": "r1.0"});
    let own = |start: u64, end: u64, length: u64, own: bool| json!({"start": start, "end": end, "length": length, "own": own});
    let changes = ask(&mut project, "read_changes", since.clone())["changes"].clone();
    assert_eq!(changes, json!([own(4, 7, 6, true), own(14, 18, 1, true)]));
    project.document("d").human("three", "3");
    project.document("d").human("4", "4!");
    let changes = ask(&mut project, "read_changes", since.clone())["changes"].clone();
    assert_eq!(changes, json!([own(4, 7, 6, true), own(8, 13, 1, false), own(14, 18, 2, false)]));
    // Whoever changes something too often gets no list.
    let long = long(300);
    project.document("d").reopen(&long);
    for line in 0..250 {
        project.document("d").human(&format!("x_{line} "), &format!("y_{line} "));
    }
    assert_eq!(ask(&mut project, "read_changes", json!({"document": "d", "revision": "r2.0"}))["reset"], true);
}

fn a_stop_never_hides_a_change_that_nobody_knows_about() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.send(json!({"op": "result", "run": run, "operation": request["operation"], "outcome": "unknown"}));
    assert_eq!(desk.until("paused")["code"], "action_unresolved");
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    // The stop comes while Lemma looks what others have done, or right after that.
    desk.request("read_changes");
    let stop = desk.send(json!({"op": "stop", "run": run}));
    let done = loop {
        let event = desk.next();
        if event["event"] == "finished" {
            break event;
        }
    };
    assert_eq!((&done["reason"], &done["code"]), (&json!("stopped"), &json!("action_unresolved")), "{done}");
    if desk.log.last().unwrap()["event"] == "finished" && !desk.log.iter().any(|event| event["id"] == json!(stop)) {
        desk.next();
    }
    desk.close();
}

fn a_change_is_looked_for_even_if_there_is_no_time_left() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    let run = desk.start(json!({"prompt": "Correct both.", "workspace": workspace, "limits": {"seconds": 3}}));
    let request = desk.request("edit_document");
    let paused = desk.until("paused");
    assert_eq!((&paused["reason"], &paused["code"]), (&Value::Null, &json!("action_unresolved")), "{paused}");
    // It has happened after all.
    desk.project.answer(&request);
    assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
    let asked = desk.until_reconcile();
    assert_eq!(asked["operation"], request["operation"]);
    desk.answer(&asked);
    assert_eq!(desk.until("paused")["code"], "time");
    assert_eq!(desk.project.effects.len(), 1, "nothing more may begin");
    desk.close();
}

fn a_part_of_a_document_makes_its_build_old() {
    let world = world(&[
        reads,
        |_| calls("build_document", json!({"document": "main.tex"})),
        |seen| {
            assert!(!seen.hears("about an earlier state"));
            reads(seen)
        },
        |seen| {
            assert!(seen.hears("about an earlier state"), "{}", seen.body);
            assert!(!seen.hears("Text that you have read has changed"), "nobody has");
            calls("build_document", json!({"document": "main.tex"}))
        },
        |seen| {
            assert_eq!(seen.head("build")["build"], "b2");
            says("It builds.")
        },
    ]);
    let mut desk =
        Desk::open(&world, Project::new(&[("main.tex", "\\input{chapter.tex}\n"), ("chapter.tex", "Text.")]));
    desk.ask("Does it build?", "auto");
    let build = desk.request("build_document");
    desk.answer(&build);
    // It is only looked at once more, and then somebody changes what it includes.
    let read = desk.request("read_document");
    desk.project.document("chapter.tex").human("Text.", "Another text.");
    desk.answer(&read);
    let findings = desk.until("findings");
    desk.until("finished");
    let outdated: Vec<_> = findings["findings"].as_array().unwrap().iter().map(|one| &one["outdated"]).collect();
    assert_eq!(outdated, [true, false], "{findings}");
    desk.close();
}

fn lean_can_be_asked_about_many_places() {
    const LEAN: &str = "example (x : ℕ) : x = x := by rfl\n";
    let look: Step = |seen| {
        let start = seen.results().len() - 1;
        calls("read_lean", json!({"document": "a.lean", "revision": seen.revision(), "start": start}))
    };
    let script: &'static [Step] = Box::leak(Box::<[Step]>::from([
        (|_| calls("read_document", json!({"document": "a.lean", "start": 0}))) as Step,
        look,
        look,
        look,
        look,
        look,
        |seen: &Seen| {
            assert_ne!(seen.body["tool_choice"], "none");
            says("All of it is as it should be.")
        },
    ]));
    let world = world(script);
    let mut desk = Desk::open(&world, Project::new(&[("a.lean", LEAN)]));
    desk.ask("Look at every step.", "read_only");
    let findings = desk.until("findings");
    let places: Vec<_> = findings["findings"].as_array().unwrap().iter().map(|one| &one["start"]).collect();
    assert_eq!(places, [0, 1, 2, 3, 4], "{findings}");
    assert!(findings["findings"].as_array().unwrap().iter().all(|one| one.get("ok").is_none()), "that is no verdict");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn an_answer_of_lean_ends_with_its_session() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "a.lean", "start": 0})),
        |seen| calls("read_lean", json!({"document": "a.lean", "revision": seen.revision(), "start": 8})),
        |seen| {
            let told = seen.body.to_string();
            assert!(told.contains("These results are about an earlier state") && told.contains("lean-1"), "{told}");
            says("I would have to look again.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("a.lean", "example (x : ℕ) : x = x := by rfl\n")]));
    desk.ask("Is that right?", "read_only");
    let request = desk.request("read_lean");
    desk.answer(&request);
    // Something that the document imports has changed, and nothing in the document itself.
    desk.project.lean_session = 2;
    let findings = desk.until("findings");
    assert_eq!(findings["findings"][0]["outdated"], true, "{findings}");
    desk.until("finished");
    desk.close();
}

fn a_host_that_lists_no_changes_makes_nothing_old_current() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "a.lean", "start": 0})),
        |_| calls("read_lean", json!({"document": "a.lean", "revision": "r1.0", "start": 8})),
        reads,
        |_| {
            calls(
                "edit_document",
                json!({"document": "main.tex", "revision": "r1.0", "changes": [{"old": "Hence", "new": "So"}]}),
            )
        },
        |seen| {
            assert!(seen.body.to_string().contains("These results are about an earlier state"));
            says("I would have to look again.")
        },
        |_| {
            calls(
                "edit_document",
                json!({"document": "main.tex", "revision": "r1.0", "changes": [{"old": "Hence", "new": "So"}]}),
            )
        },
        |seen| {
            assert!(seen.last().contains("You have not read this revision"), "{}", seen.last());
            assert!(seen.body.to_string().contains("Text that you have read has changed"), "it has to know why");
            says("I have to read it again.")
        },
        |seen| {
            assert_eq!(seen.body.to_string().matches("Text that you have read has changed").count(), 1);
            says("Still so.")
        },
    ]);
    let mut desk =
        Desk::open(&world, Project::new(&[("a.lean", "example (x : ℕ) : x = x := by rfl\n"), ("main.tex", PAPER)]));
    let workspace = |permission: &str| json!({"project": "p-synthetic", "permission": permission, "trusted": true});
    let first = desk.call(json!({"op": "start", "prompt": "Is that right?", "workspace": workspace("ask")}));
    desk.until("approval_required");
    desk.until("paused");
    let project = desk.close();
    let some = ["durable", "attach", "history", "recovery", "workspace", "approvals", "edits"];
    let mut desk = Desk::offer(&world, project, &some, &[]);
    desk.call(json!({"op": "resume", "run": first["run"], "workspace": workspace("read_only")}));
    let findings = desk.until("findings");
    assert_eq!(findings["findings"][0]["outdated"], true, "{findings}");
    desk.until("finished");
    desk.start(json!({"prompt": "Correct it.", "conversation": first["conversation"], "workspace": workspace("auto")}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.effects.is_empty());
    desk.start(json!({"prompt": "And now?", "conversation": first["conversation"], "workspace": workspace("auto")}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn another_project_in_between_makes_nobody_forget() {
    let world = world(&[
        reads,
        |_| says("The square is wrong."),
        |_| says("There is nothing here."),
        |seen| {
            assert!(seen.body.to_string().contains("Text that you have read has changed"));
            says("It is right by now.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let start = |project: &str| json!({"op": "start", "prompt": "Is it right?", "workspace": {"project": project, "permission": "read_only"}});
    let first = desk.call(start("p-synthetic"));
    desk.until("finished");
    desk.project.document("main.tex").human("= 1+ε²", "= 1+2ε+ε²");
    for project in ["p-other", "p-synthetic"] {
        let mut next = start(project);
        next["conversation"] = first["conversation"].clone();
        desk.call(next);
        assert_eq!(desk.until("finished")["reason"], "answered");
    }
    desk.close();
}

fn an_edit_without_a_known_end_casts_doubt_on_a_build() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |_| calls("build_document", json!({"document": "main.tex"})),
        |_| {
            let changes = json!([{"old": "= 1+ε²", "new": "= 1+2ε+ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": "r1.0", "changes": changes}))
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Build and correct it.", "auto");
    let request = desk.request("edit_document");
    desk.send(json!({"op": "result", "run": run, "operation": request["operation"], "outcome": "unknown"}));
    assert_eq!(desk.until("paused")["code"], "action_unresolved");
    desk.send(json!({"op": "stop", "run": run}));
    let findings = desk.until("findings");
    assert_eq!(findings["findings"][0]["outdated"], true, "it can be about another text by now: {findings}");
    assert_eq!(desk.until("finished")["code"], "action_unresolved");
    desk.close();
}

fn lean_needs_a_host_that_lists_changes() {
    let world = world(&[|seen| {
        assert!(!seen.body.to_string().contains("read_lean"));
        says("I cannot ask Lean here.")
    }]);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    let some = json!(["durable", "attach", "history", "recovery", "workspace", "lean"]);
    host.send(&json!({"v": 1, "op": "hello", "id": "h1", "requires": some}).to_string());
    assert_eq!(host.event()["code"], "unsupported_capability");
    drop(host);
    let some = ["durable", "attach", "history", "recovery", "workspace"];
    let mut desk = Desk::offer(&world, Project::new(&[("a.lean", "example : 1 = 1 := rfl")]), &some, &[]);
    desk.ask("Is that right?", "read_only");
    desk.until("finished");
    desk.close();
}

fn what_was_read_before_an_edit_still_counts_after_it() {
    let world = world(&[
        |_| calls("read_document", json!({"document": "main.tex", "start": 0})),
        |seen| {
            let changes = json!([{"old": "= 1+ε²", "new": "= 1+2ε+ε²"}]);
            calls("edit_document", json!({"document": "main.tex", "revision": seen.revision(), "changes": changes}))
        },
        |seen| {
            assert!(seen.body.to_string().contains("Text that you have read has changed"));
            let changes = json!([{"old": "Hence ε² = 0.", "new": "Hence ε = 0."}]);
            calls(
                "edit_document",
                json!({"document": "main.tex", "revision": seen.head("changes")["revision"], "changes": changes}),
            )
        },
        |seen| {
            assert!(seen.last().contains("what you have read of it has changed since"), "{}", seen.last());
            says("Somebody has changed the assumption.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Correct it.", "auto");
    let request = desk.request("edit_document");
    desk.answer(&request);
    desk.project.document("main.tex").human("ε ∈ 𝔪", "ε ∉ 𝔪");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.effects.len(), 1);
    desk.close();
}

fn a_later_question_hears_what_has_changed_since() {
    let world = world(&[
        reads,
        |_| says("The square is wrong."),
        |seen| {
            assert!(seen.body.to_string().contains("Text that you have read has changed"));
            says("It is right by now.")
        },
        |seen| {
            let told = seen.body.to_string();
            assert_eq!(told.matches("Text that you have read has changed").count(), 1, "once is enough");
            says("It still is.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let first = desk.call(json!({"op": "start", "prompt": "Is it right?", "workspace": workspace}));
    desk.until("finished");
    let project = desk.close();
    // Another process has to know that as well.
    let mut desk = Desk::open(&world, project);
    desk.project.document("main.tex").human("= 1+ε²", "= 1+2ε+ε²");
    for prompt in ["And now?", "And now again?"] {
        let conversation = &first["conversation"];
        desk.start(json!({"prompt": prompt, "conversation": conversation, "workspace": workspace}));
        assert_eq!(desk.until("finished")["reason"], "answered");
    }
    desk.close();
}

fn a_held_question_stays_where_the_one_before_it_was() {
    let world = world(&[reads, |_| says("I have read it.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "read_only"});
    let first = desk.call(json!({"op": "start", "prompt": "Read.", "workspace": workspace}));
    let request = desk.request("read_document");
    let held = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "What does it say?"}));
    desk.answer(&request);
    let stop = desk.send(json!({"op": "stop", "run": first["run"]}));
    let is_there = |desk: &Desk, name: &str, value: &Value| desk.log.iter().any(|event| event[name] == *value);
    while !(is_there(&desk, "id", &json!(stop)) && is_there(&desk, "event", &json!("finished"))) {
        desk.next();
    }
    // One that never began says nothing about where the next one belongs.
    let next = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "What else?"}));
    assert_eq!(desk.call(json!({"op": "stop", "run": held["run"]}))["state"], "finished");
    let resume = |more: Value| {
        let mut resume = json!({"op": "resume", "run": next["run"]});
        resume.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        resume
    };
    assert_eq!(desk.refusal(resume(json!({}))), "project_required");
    let other = json!({"project": "p-other", "permission": "read_only"});
    assert_eq!(desk.refusal(resume(json!({"workspace": other}))), "project_changed");
    assert_eq!(desk.call(resume(json!({"workspace": workspace})))["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_later_question_offers_only_what_is_allowed_then() {
    let world = world(&[
        |seen| {
            assert!(seen.body.to_string().contains("edit_document"));
            says("Done.")
        },
        |_| {
            calls(
                "edit_document",
                json!({"document": "main.tex", "revision": "r1.0", "changes": [{"old": "a", "new": "b"}]}),
            )
        },
        |seen| {
            assert!(seen.last().contains("lets you read here"), "{}", seen.last());
            says("I may only read.")
        },
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let start = |more: Value, permission: &str| {
        let mut start = json!({"op": "start", "prompt": "Go on.", "workspace": {"project": "p-synthetic", "permission": permission, "trusted": true}});
        start.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        start
    };
    let first = desk.call(start(json!({}), "auto"));
    desk.until("finished");
    // What a provider has got once stays there. Its calls still do nothing, and the host never hears of them.
    desk.call(start(json!({"conversation": first["conversation"]}), "read_only"));
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(!desk.requests().contains(&"edit_document") && desk.project.effects.is_empty());
    desk.close();
}

fn whoever_only_repeats_a_build_has_to_say_something() {
    let build: Step = |seen| {
        assert_ne!(seen.body["tool_choice"], "none");
        calls("build_document", json!({"document": "main.tex"}))
    };
    let script: &'static [Step] = Box::leak(Box::<[Step]>::from([build, build, build, build, |seen: &Seen| {
        assert_eq!(seen.body["tool_choice"], "none", "the same build tells nobody anything");
        says("It does not build.")
    }]));
    let world = world(script);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", "$\\undefinedmacro$")]));
    desk.ask("Build it.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.builds.len(), 1);
    desk.close();
}

fn a_permission_can_be_taken_back_with_another_key() {
    for is_replaced in [true, false] {
        let world = world(&[reads, corrects]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct both.", "auto");
        let request = desk.request("edit_document");
        if is_replaced {
            world.save("host-studio/openai", NEW_KEY)
        } else {
            world.forget("host-studio/openai")
        }
        let set = json!({"op": "set_permission", "run": run, "permission": "read_only"});
        assert_eq!(desk.call(set)["state"], "active");
        // Whoever pays for something else allows nothing here.
        let more = json!({"op": "set_permission", "run": run, "permission": "auto", "trusted": true});
        assert_eq!(desk.refusal(more), if is_replaced { "payer_changed" } else { "api_key_required" });
        let (run, operation) = (&request["run"], &request["operation"]);
        desk.send(
            json!({"op": "result", "run": run, "operation": operation, "outcome": "refused", "code": "cancelled"}),
        );
        let paused = desk.until("paused");
        assert!(
            ["payer_changed", "api_key_required", "connection_changed"].map(Value::from).contains(&paused["code"]),
            "{paused}"
        );
        assert!(desk.project.effects.is_empty() && world.questions().len() == 2);
        desk.close();
    }
}

fn an_old_permission_counts_again_only_if_it_allows_less() {
    for (first, second, repeats, is_changed) in [
        ("auto", "auto", "read_only", false),
        ("read_only", "read_only", "auto", false),
        ("auto", "auto", "auto", true),
    ] {
        let world = world(&[reads, corrects, |_| says("Done.")]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct both.", first);
        desk.request("read_document");
        let set = json!({"op": "set_permission", "id": "p1", "run": run, "permission": repeats, "trusted": true});
        assert_eq!(desk.call(set.clone())["state"], "active");
        let project = killed(desk);
        let mut desk = Desk::open(&world, project);
        let workspace = json!({"project": "p-synthetic", "permission": second, "trusted": true});
        assert_eq!(desk.call(json!({"op": "resume", "run": run, "workspace": workspace}))["state"], "active");
        let read = desk.request("read_document");
        assert_eq!(desk.call(set)["state"], "active", "it has heard that before");
        desk.answer(&read);
        assert_eq!(desk.until("finished")["reason"], "answered");
        assert_eq!(!desk.project.effects.is_empty(), is_changed, "{first} {second} {repeats}");
        desk.close();
    }
}

fn a_workspace_needs_a_host_that_has_one() {
    let world = world(&[reads, corrects]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    desk.until("paused");
    let project = desk.close();
    let mut desk = Desk::offer(&world, project, &["durable", "attach", "history", "recovery"], &[]);
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    let resume = json!({"op": "resume", "run": run, "workspace": workspace});
    assert_eq!(desk.refusal(resume), "invalid_request");
    desk.close();
}

fn builds(_: &Seen) -> Say {
    calls("build_document", json!({"document": "main.tex"}))
}

fn a_no_lets_nothing_else_begin() {
    let world = world(&[reads, corrects, builds, |seen| {
        assert!(seen.results()[1..3].iter().all(|result| result.contains("has said no")), "{:?}", seen.results());
        assert!(seen.last().contains("lets you read here"), "{}", seen.last());
        says("Then it stays like that.")
    }]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "ask");
    let asked = desk.until("approval_required");
    desk.until("paused");
    // The user does not trust the project any more, and nobody could tell Lemma so far.
    let mut desk = Desk::open(&world, killed(desk));
    let decide = |op: &str| json!({"op": op, "run": run, "approval": asked["approval"]});
    assert_eq!(desk.refusal(decide("approve")), "trust_required");
    assert_eq!(desk.call(decide("reject"))["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert!(desk.project.effects.is_empty() && desk.project.builds.is_empty());
    assert!(!desk.requests().contains(&"build_document"));
    desk.close();
}

fn what_has_happened_counts_whatever_is_allowed_now() {
    let world = world(&[reads, corrects, |seen| {
        let results = seen.results();
        assert!(!results[1].contains("Not") && results[2].contains("lets you read here"), "{results:?}");
        says("One of them is corrected.")
    }]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.project.answer(&request);
    let mut project = killed(desk);
    // Nobody may do anything here any more. That does not undo what somebody has done.
    project.is_revoked = true;
    let mut desk = Desk::open(&world, project);
    desk.call(json!({"op": "resume", "run": run, "workspace": {"project": "p-synthetic"}}));
    let told = desk.until("tool");
    assert_eq!((&told["operation"], &told["outcome"]), (&request["operation"], &json!("completed")), "{told}");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.effects.len(), 1);
    desk.close();
}

fn a_question_about_a_change_is_never_called_off() {
    for is_known in [true, false] {
        let world = world(&[reads, corrects, |seen| {
            assert!(
                seen.hears("so what you know from these revisions or earlier ones is out of date"),
                "{}",
                seen.body
            );
            says("I would have to read it again.")
        }]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let run = desk.ask("Correct both.", "auto");
        let request = desk.request("edit_document");
        desk.project.answer(&request);
        let mut desk = Desk::open(&world, killed(desk));
        let workspace = json!({"project": "p-synthetic", "trusted": true});
        desk.call(json!({"op": "resume", "run": run, "workspace": workspace}));
        let question = desk.until_reconcile();
        let stop = desk.send(json!({"op": "stop", "run": run}));
        if is_known {
            desk.answer(&question);
        }
        let finished = desk.until("finished");
        let code = if is_known { Value::Null } else { json!("action_unresolved") };
        assert_eq!((&finished["reason"], &finished["code"]), (&json!("stopped"), &code), "{finished}");
        while !desk.log.iter().any(|event| event["id"] == json!(stop)) {
            desk.next();
        }
        assert!(
            !desk.log.iter().any(|event| event["event"] == "withdraw"),
            "that would say something about the change"
        );
        if !is_known {
            // The list of changes says that it was Lemma's own. The model has not heard of it all the same.
            let conversation = desk.call(json!({"op": "status", "run": run}))["conversation"].clone();
            desk.start(json!({"prompt": "And now?", "conversation": conversation, "workspace": workspace}));
            assert_eq!(desk.until("finished")["reason"], "answered");
        }
        desk.close();
    }
}

fn whoever_cannot_say_what_has_become_of_a_change_cannot_go_on() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let run = desk.ask("Correct both.", "auto");
    let request = desk.request("edit_document");
    desk.project.answer(&request);
    let some = ["durable", "attach", "history", "recovery", "workspace", "changes"];
    let mut desk = Desk::offer(&world, killed(desk), &some, &[]);
    let resume = json!({"op": "resume", "run": run, "workspace": {"project": "p-synthetic"}});
    assert_eq!(desk.refusal(resume.clone()), "capability_missing");
    assert_eq!(desk.call(json!({"op": "status", "run": run}))["code"], "action_unresolved");
    let mut desk = Desk::open(&world, desk.close());
    assert_eq!(desk.call(resume)["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_queued_question_reads_again_if_nobody_lists_changes() {
    let world = world(&[
        reads,
        |_| says("The square is wrong."),
        |seen| {
            assert!(
                seen.hears("so what you know from these revisions or earlier ones is out of date"),
                "{}",
                seen.body
            );
            says("I have to read it again.")
        },
    ]);
    let some = ["durable", "attach", "history", "recovery", "workspace", "edits"];
    let mut desk = Desk::offer(&world, Project::new(&[("main.tex", PAPER)]), &some, &[]);
    let start = json!({"op": "start", "prompt": "Is it right?", "workspace": {"project": "p-synthetic"}});
    let first = desk.call(start);
    let request = desk.request("read_document");
    desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "And now?"}));
    desk.answer(&request);
    for _ in 0..2 {
        assert_eq!(desk.until("finished")["reason"], "answered");
    }
    desk.close();
}

fn a_question_without_a_project_goes_on_without_one() {
    let world = world(&[|_| says("Hello."), |_| says("Hello again.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let first = desk.call(json!({"op": "start", "prompt": "Hello."}));
    desk.until("finished");
    let held = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "And now?"}));
    assert_eq!(held["state"], "held");
    let workspace = json!({"project": "p-synthetic", "trusted": true});
    let resume = json!({"op": "resume", "run": held["run"], "workspace": workspace});
    assert_eq!(desk.refusal(resume), "no_workspace");
    assert_eq!(desk.call(json!({"op": "resume", "run": held["run"]}))["state"], "active");
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_question_elsewhere_hears_that_nobody_looks_any_more() {
    let elsewhere: Step = |seen| {
        assert_eq!(seen.body.to_string().matches("nobody here can tell").count(), 1, "{}", seen.body);
        says("I would have to read it again.")
    };
    let script: &'static [Step] =
        Box::leak(Box::<[Step]>::from([reads as Step, |_: &Seen| says("The square is wrong."), elsewhere, elsewhere]));
    for next in [json!(null), json!({"project": "p-other"})] {
        let world = world(script);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
        let start = json!({"op": "start", "prompt": "Is it right?", "workspace": {"project": "p-synthetic"}});
        let first = desk.call(start);
        desk.until("finished");
        for prompt in ["And now?", "And now again?"] {
            let mut start = json!({"prompt": prompt, "conversation": first["conversation"]});
            if !next.is_null() {
                start["workspace"] = next.clone();
            }
            desk.start(start);
            assert_eq!(desk.until("finished")["reason"], "answered");
        }
        desk.close();
    }
}

fn two_readings_are_compared_even_while_somebody_writes() {
    // How often somebody writes while Lemma looks what they have written.
    for writes in [2, usize::MAX] {
        let world = world(&[reads_both, |seen| {
            assert!(
                seen.hears("so what you know from these revisions or earlier ones is out of date"),
                "{}",
                seen.body
            );
            says("I have missed something.")
        }]);
        let mut desk = Desk::open(&world, Project::new(&[("main.tex", &HALVES.concat())]));
        desk.ask("What does it say?", "read_only");
        let request = desk.request("read_document");
        desk.answer(&request);
        let request = desk.request("read_selection");
        let edge = HALVES[0].len();
        desk.project.document("main.tex").insert(edge, BETWEEN);
        desk.project.selection = Some(("main.tex".into(), 0, edge));
        desk.answer(&request);
        let mut looks = 0;
        let done = loop {
            let event = desk.next();
            if event["event"] == "finished" {
                break event;
            }
            if event["event"] == "request" {
                if event["tool"] == "read_changes" {
                    looks += 1;
                    if looks <= writes {
                        desk.project.document("main.tex").insert(0, "%\n");
                    }
                }
                desk.answer(&event);
            }
        };
        assert_eq!(done["reason"], "answered", "{done}");
        assert!((3..=6).contains(&looks), "{looks}");
        desk.close();
    }
}

fn two_answers_that_disagree_are_a_mistake() {
    let world = world(&[reads, corrects, |_| says("Done.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    desk.ask("Correct both.", "auto");
    let first = desk.request("edit_document");
    desk.answer(&first);
    let second = desk.request("edit_document");
    let other = json!({"op": "result", "run": first["run"], "operation": first["operation"], "outcome": "refused",
        "code": "cancelled"});
    assert_eq!(desk.refusal(other), "conflict");
    // It did happen, but not like that.
    let mut other = desk.project.answer(&first);
    (other["op"], other["run"], other["operation"]) =
        ("result".into(), first["run"].clone(), first["operation"].clone());
    other["result"]["revision"] = "r9".into();
    assert_eq!(desk.refusal(other), "conflict");
    desk.answer(&first);
    desk.answer(&second);
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.project.text("main.tex"), corrected());
    desk.close();
}

fn what_was_allowed_before_can_be_asked_for_with_less() {
    let world = world(&[
        reads,
        |_| {
            let edit = json!([{"old": FIX[0].0, "new": FIX[0].1}]);
            calls("list_documents", json!({"after": ""}))
                .and("edit_document", json!({"document": "main.tex", "revision": "r1.0", "changes": edit}))
        },
        |_| says("Corrected."),
    ]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "auto", "trusted": true});
    let start = json!({"op": "start", "prompt": "Is it right?", "limits": {"requests": 1}, "workspace": workspace});
    let run = desk.call(start)["run"].clone();
    let request = desk.request("read_document");
    let asks = json!({"op": "set_permission", "id": "p1", "run": run, "permission": "ask", "trusted": true});
    assert_eq!(desk.call(asks.clone())["state"], "active");
    desk.answer(&request);
    assert_eq!(desk.until("paused")["code"], "requests");
    let again = |mut command: Value| {
        command["id"] = "new".into();
        command
    };
    let some = ["durable", "recovery", "workspace", "changes", "edits"];
    let mut desk = Desk::offer(&world, desk.close(), &some, &[]);
    let more = json!({"op": "resume", "id": "m1", "run": run, "limits": {"requests": 5}, "workspace": workspace});
    assert_eq!(desk.call(more.clone())["state"], "active");
    let request = desk.request("list_documents");
    assert_eq!(desk.call(asks.clone())["state"], "active");
    assert_eq!(desk.refusal(again(asks)), "capability_missing");
    desk.answer(&request);
    // Nobody could agree to anything here, so what counts is still what has been allowed here.
    let request = desk.request("edit_document");
    desk.answer(&request);
    desk.until("finished");
    let mut desk = Desk::offer(&world, desk.close(), &["durable"], &[]);
    assert_eq!(desk.call(more.clone())["state"], "active");
    assert_eq!(desk.refusal(again(more)), "invalid_request");
    desk.close();
    assert_eq!(world.questions().len(), 3);
}

fn a_lost_reply_can_be_asked_for_with_less() {
    let world = world(&[|_| says("Hello."), |_| says("Never.")]);
    let mut desk = Desk::open(&world, Project::new(&[("main.tex", PAPER)]));
    let workspace = json!({"project": "p-synthetic", "permission": "ask", "trusted": true});
    let start = json!({"op": "start", "id": "s1", "prompt": "Hello.", "workspace": workspace});
    let first = desk.call(start.clone());
    desk.until("finished");
    let mut desk = Desk::offer(&world, desk.close(), &["durable"], &[]);
    let again = desk.call(start.clone());
    assert_eq!((&again["run"], &again["state"]), (&first["run"], &json!("finished")), "{again}");
    let mut other = start;
    other["id"] = "s2".into();
    assert_eq!(desk.refusal(other), "invalid_request");
    desk.close();
    assert_eq!(world.questions().len(), 1);
}
