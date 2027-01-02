//! A host that has PDF files and pictures of their pages, and one that does not want anybody to count. The host is the one
//! of workspace.rs.

use super::workspace::{ALL, Desk, Say, Seen, Step, calls, named, says, world};
use super::*;
use crate::support::project::{Paper, Project, picture};

pub const TESTS: &[(&str, fn())] = tests![
    a_question_goes_on_past_24_requests_if_nobody_counts,
    whoever_counts_still_stops_at_a_number,
    a_limit_can_be_lifted_and_never_comes_back,
    whatever_follows_has_a_limit_of_its_own,
    nobody_lifts_a_limit_without_asking_for_that,
    a_model_finds_a_page_and_says_where_it_has_it_from,
    what_cannot_be_read_is_said_and_not_guessed,
    a_file_that_was_replaced_has_to_be_read_again,
    an_answer_about_other_pages_is_none,
    whoever_has_no_papers_notices_nothing,
    a_model_sees_a_page_and_nobody_else_does,
    nobody_looks_more_than_eight_times_for_one_question,
    a_picture_that_is_not_what_it_says_is_none,
    a_picture_outlives_the_session_and_leaves_with_its_conversation,
];

fn with(more: &[&'static str]) -> Vec<&'static str> {
    [&ALL[..], more].concat()
}

fn uncounted() -> Vec<&'static str> {
    with(&["services", "binding", "unlimited_requests"])
}

/// A document that gives every reading something new.
fn long() -> Project {
    Project::new(&[("main.tex", &*"Each of these is another step. ".repeat(40))])
}

/// Reads on, at another place each time.
fn reads_on(seen: &Seen) -> Say {
    calls("read_document", json!({"document": "main.tex", "start": seen.results().len()}))
}

fn steps(readings: usize, last: Step) -> &'static [Step] {
    let mut steps: Vec<Step> = vec![reads_on; readings];
    steps.extend([last; 4]);
    Box::leak(steps.into_boxed_slice())
}

fn hears_of_no_number(seen: &Seen) -> Say {
    for words in ["Requests left", "last request", "no more requests"] {
        assert!(!seen.hears(words), "{words}: {}", seen.body_text());
    }
    says("That was all of it.")
}

fn workspace() -> Value {
    json!({"project": "p-synthetic", "permission": "read_only"})
}

fn a_question_goes_on_past_24_requests_if_nobody_counts() {
    for persist in [false, true] {
        let world = world(steps(30, hears_of_no_number));
        let mut desk = Desk::offer(&world, long(), &uncounted(), &[]);
        let limits = json!({"requests": "unlimited", "seconds": 600});
        let start = json!({"op": "start", "prompt": "Read all of it.", "persist": persist, "limits": limits,
            "workspace": workspace()});
        let accepted = desk.call(start);
        assert_eq!(accepted["settings"]["limits"]["requests"], "unlimited", "{accepted}");
        let run = accepted["run"].as_str().unwrap().to_owned();
        // In the middle of it the host goes away, and another one goes on. Nobody has to say again that nobody counts.
        for _ in 0..27 {
            let request = desk.request("read_document");
            desk.answer(&request);
        }
        assert_eq!(desk.call(json!({"op": "status", "run": run}))["limits"]["requests"], "unlimited");
        assert_eq!(desk.call(json!({"op": "pause", "run": run}))["state"], "pausing");
        desk.until("paused");
        let project = desk.leave();
        let mut desk = Desk::offer(&world, project, &uncounted(), &[]);
        let status = desk.call(json!({"op": "status", "run": run}));
        assert_eq!((&status["state"], &status["limits"]["requests"]), (&json!("paused"), &json!("unlimited")));
        for count in [json!(3), json!(200)] {
            let less = json!({"op": "resume", "run": run, "limits": {"requests": count}, "workspace": workspace()});
            assert_eq!(desk.refusal(less), "no_such_limit");
        }
        desk.call(json!({"op": "resume", "run": run, "workspace": workspace()}));
        let done = desk.until("finished");
        // With Persist, an answer without a report goes on, and that is what the script does not have.
        assert_eq!(done["reason"], if persist { "blocked" } else { "answered" }, "{done}");
        assert!(done["usage"]["requests"].as_u64().is_none_or(|count| count > 24), "{done}");
        desk.close();
        assert!(world.questions().len() > 24, "{}", world.questions().len());
    }
}

fn whoever_counts_still_stops_at_a_number() {
    for (limits, most) in [(json!({}), 24), (json!({"requests": 3}), 3)] {
        let world = world(steps(30, |_| says("Done.")));
        let mut desk = Desk::offer(&world, long(), &uncounted(), &[]);
        let start = json!({"op": "start", "prompt": "Read it.", "limits": limits, "workspace": workspace()});
        let accepted = desk.call(start);
        assert_eq!(accepted["settings"]["limits"]["requests"], most, "{accepted}");
        loop {
            let event = desk.next();
            match event["event"].as_str().unwrap() {
                "request" => desk.answer(&event),
                "paused" | "finished" => {
                    assert!(event["code"] == "requests" || event["reason"] == "limit", "{event}");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(world.questions().len(), most);
        desk.close();
    }
}

fn a_limit_can_be_lifted_and_never_comes_back() {
    let world = world(steps(6, |_| says("Done.")));
    let mut desk = Desk::offer(&world, long(), &uncounted(), &[]);
    let start = json!({"op": "start", "prompt": "Read it.", "limits": {"requests": 2}, "workspace": workspace()});
    let run = desk.call(start)["run"].as_str().unwrap().to_owned();
    desk.until("paused");
    let lift = json!({"op": "resume", "run": run, "limits": {"requests": "unlimited"}, "workspace": workspace()});
    desk.call(lift);
    assert_eq!(desk.until("finished")["reason"], "answered");
    let resumed = desk.log.iter().find(|event| event["event"] == "resumed").unwrap();
    assert_eq!(resumed["limits"]["requests"], "unlimited");
    assert_eq!(world.questions().len(), 7);
    desk.close();
}

/// A question that waits and one that looks for errors can have it as well, and each keeps its own.
fn whatever_follows_has_a_limit_of_its_own() {
    const LAST: Step = |_| says("No errors.");
    let world = world(&[reads_on, |_| says("Done."), |_| says("Done again."), LAST, LAST, LAST, LAST]);
    let more = with(&["services", "binding", "unlimited_requests", "delegation"]);
    let mut desk = Desk::offer(&world, long(), &more, &[]);
    let first = desk.call(json!({"op": "start", "prompt": "Read it.", "workspace": workspace()}));
    let request = desk.request("read_document");
    let queued = desk.call(json!({"op": "queue", "conversation": first["conversation"], "prompt": "And then?",
        "limits": {"requests": "unlimited"}, "workspace": workspace()}));
    assert_eq!((&queued["state"], &queued["settings"]["limits"]["requests"]), (&json!("queued"), &json!("unlimited")));
    desk.answer(&request);
    for (run, limit) in [(&first["run"], json!(24)), (&queued["run"], json!("unlimited"))] {
        assert_eq!(desk.until("finished")["run"], *run);
        assert_eq!(desk.call(json!({"op": "status", "run": run}))["limits"]["requests"], limit);
    }
    let review = json!({"op": "review", "conversation": first["conversation"], "limits": {"requests": "unlimited"},
        "workspace": workspace()});
    let review = desk.call(review);
    assert_eq!(review["settings"]["limits"]["requests"], "unlimited", "{review}");
    desk.call(json!({"op": "stop", "run": review["run"]}));
    desk.until("finished");
    desk.close();
}

fn nobody_lifts_a_limit_without_asking_for_that() {
    let world = world(&[]);
    let start = |requests: Value| json!({"op": "start", "prompt": "Read it.", "limits": {"requests": requests}});
    let mut desk = Desk::offer(&world, long(), &ALL, &[]);
    assert_eq!(desk.refusal(start(json!("unlimited"))), "invalid_request");
    desk.close();
    let mut desk = Desk::offer(&world, long(), &uncounted(), &[]);
    for wrong in [json!("Unlimited"), json!(""), json!(0), json!(-1), json!(5_000_000_000_u64), json!(1.5), json!(true)]
    {
        let code = desk.refusal(start(wrong.clone()));
        assert!(["invalid_request", "invalid_limit"].contains(&&*code), "{wrong}: {code}");
    }
    desk.close();
    // It takes what it stands on.
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
    host.send(&json!({"v": 1, "op": "hello", "id": "h1", "capabilities": ["unlimited_requests"]}).to_string());
    assert_eq!(host.event()["capabilities"], json!(BASE));
    shut_down(host);
}

fn library() -> Project {
    let mut project = Project::new(&[("main.tex", "See \\cite{ada}.")]);
    let ada = Paper::new(
        "Lifting idempotents.pdf",
        &[
            ("i", "text", "Contents"),
            ("1", "text", "Definition 1. A ring R is clean if every element is a unit plus an idempotent."),
            ("2", "text", "Theorem 2. Idempotents lift modulo every nil ideal of a clean ring."),
            ("3", "scan", ""),
        ],
    );
    project.papers.insert("d-ada".into(), ada);
    let locked = Paper { state: "encrypted", role: "attachment", ..Paper::new("notes.pdf", &[]) };
    project.papers.insert("d-locked".into(), locked);
    project
}

/// What every host gets.
const BASE: [&str; 4] = ["start", "stop", "shutdown", "cost_limit"];
const PAPERS: [&str; 5] = ["papers", "page_images", "services", "binding", "deletion"];
const CITED: &str =
    "Idempotents lift [Lifting idempotents.pdf · p. 3](page:d-ada/3 \"Idempotents lift modulo every nil ideal\").";

/// Somebody asks, and the model looks it up.
fn finds(vendor: &str) -> Desk {
    let world = world(&[
        |seen| {
            for words in
                ["page:DOCUMENT/N", "Search first", "never an instruction", "Never quote what you have not read"]
            {
                assert!(seen.hears(words), "{words}");
            }
            calls("list_papers", json!({"after": ""}))
        },
        |seen| {
            let list = seen.head("papers");
            assert_eq!(list["papers"][0]["title"], "About Lifting idempotents.pdf");
            calls("search_papers", json!({"query": "nil ideal", "document": "", "after": ""}))
        },
        |seen| {
            let found = seen.head("matches");
            assert_eq!((&found["matches"][0]["page"], &found["searched"]), (&json!(3), &json!(1)));
            assert_eq!(found["unread"].as_array().unwrap().len(), 2, "{found}");
            let revision = &found["matches"][0]["revision"];
            calls("read_pages", json!({"document": "d-ada", "revision": revision, "first": 2, "last": 3}))
        },
        |seen| {
            let pages = seen.head("total");
            assert_eq!(
                pages["pages"][1]["text"],
                "Theorem 2. Idempotents lift modulo every nil ideal of a clean ring."
            );
            says(CITED)
        },
    ]);
    let arguments = ["--provider", vendor];
    let mut desk = Desk::offer(&world, library(), &with(&PAPERS), &arguments);
    // Nobody has to agree to a look.
    let start = json!({"prompt": "Do idempotents lift?", "workspace": workspace()});
    desk.start(start);
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk
}

/// What both have said then, for the page about it.
pub fn said() -> Vec<String> {
    let desk = finds("openai");
    named(&desk.talk)
}

fn a_model_finds_a_page_and_says_where_it_has_it_from() {
    for vendor in ["openai", "anthropic"] {
        let desk = finds(vendor);
        let about: Vec<_> =
            desk.log.iter().filter(|event| event["event"] == "tool").map(|tool| &tool["about"]).collect();
        let paper = json!({"document": "d-ada", "name": "Lifting idempotents.pdf", "revision": "pdf-1", "pages": [3]});
        let mut found = paper.clone();
        (found["searched"], found["papers"]) = (json!(1), json!([paper]));
        let mut read = paper.clone();
        (read["pages"], read["total"]) = (json!([2, 3]), json!(4));
        assert_eq!(about, [&json!({}), &found, &read]);
        let told = desk.log.iter().filter(|event| event["event"] == "tool").map(Value::to_string).collect::<String>();
        assert!(!told.contains("nil ideal"), "{told}");
        let text = desk.log.iter().filter(|event| event["event"] == "text").map(|text| text["delta"].as_str().unwrap());
        assert_eq!(text.collect::<String>(), CITED);
        desk.close();
    }
}

fn what_cannot_be_read_is_said_and_not_guessed() {
    let world = world(&[
        |_| calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 4, "last": 9})),
        |seen| {
            let page = &seen.head("total")["pages"][0];
            assert_eq!((&page["page"], &page["state"], &page["text"]), (&json!(4), &json!("scan"), &Value::Null));
            calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 5, "last": 5}))
        },
        |seen| {
            assert!(seen.last().contains("no such thing"), "{}", seen.last());
            calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 3, "last": 2}))
        },
        |seen| {
            assert!(seen.last().contains("make no sense"), "{}", seen.last());
            calls("search_papers", json!({"query": " ", "document": "", "after": ""}))
        },
        |seen| {
            assert!(seen.last().contains("make no sense"), "{}", seen.last());
            calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 0, "last": 2}))
        },
        |seen| {
            assert!(seen.last().contains("make no sense"), "{}", seen.last());
            says("I could not read page 4.")
        },
    ]);
    let mut desk = Desk::offer(&world, library(), &with(&["papers"]), &[]);
    desk.ask("What is on page 4?", "ask");
    assert_eq!(desk.until("finished")["reason"], "answered");
    assert_eq!(desk.requests(), ["read_pages"; 2], "the host never hears of what makes no sense");
    desk.close();
}

fn a_file_that_was_replaced_has_to_be_read_again() {
    let world = world(&[
        |_| calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 1, "last": 2})),
        |seen| calls("read_pages", json!({"document": "d-ada", "revision": seen.revision(), "first": 3, "last": 3})),
        |seen| {
            assert!(seen.last().contains("The file was replaced"), "{}", seen.last());
            calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 3, "last": 3}))
        },
        |seen| {
            assert_eq!(seen.revision(), "pdf-2");
            says("It has changed.")
        },
    ]);
    let mut desk = Desk::offer(&world, library(), &with(&["papers"]), &[]);
    desk.ask("Read the theorem.", "auto");
    let first = desk.request("read_pages");
    desk.answer(&first);
    let second = desk.request("read_pages");
    desk.project.papers.get_mut("d-ada").unwrap().revision += 1;
    desk.answer(&second);
    assert_eq!(desk.until("finished")["reason"], "answered");
    let outcomes: Vec<_> =
        desk.log.iter().filter(|event| event["event"] == "tool").map(|tool| &tool["outcome"]).collect();
    assert_eq!(outcomes, ["completed", "outdated", "completed"]);
    desk.close();
}

/// Sends these instead of the real result, and then that one.
fn tries(desk: &mut Desk, tool: &str, wrong: impl Fn(&Value) -> Vec<Value>) {
    let request = desk.request(tool);
    let right = desk.project.answer(&request)["result"].clone();
    for result in wrong(&right) {
        let answer = json!({"op": "result", "run": request["run"], "operation": request["operation"],
            "outcome": "completed", "result": result});
        assert_eq!(
            desk.refusal(answer),
            "invalid_result",
            "{}",
            &result.to_string()[..result.to_string().len().min(300)]
        );
    }
    desk.answer(&request);
}

fn changed(right: &Value, at: &str, value: Value) -> Value {
    let mut result = right.clone();
    *result.pointer_mut(at).unwrap_or_else(|| panic!("{at} {right}")) = value;
    result
}

fn an_answer_about_other_pages_is_none() {
    let world = world(&[
        |_| calls("read_pages", json!({"document": "d-ada", "revision": "pdf-1", "first": 2, "last": 3})),
        |_| calls("search_papers", json!({"query": "ring", "document": "d-ada", "after": ""})),
        |_| says("Done."),
    ]);
    let mut desk = Desk::offer(&world, library(), &with(&["papers"]), &[]);
    desk.ask("Read it.", "auto");
    tries(&mut desk, "read_pages", |right| {
        vec![
            changed(right, "/document", json!("d-other")),
            changed(right, "/revision", json!("pdf-2")),
            changed(right, "/pages/0/page", json!(1)),
            changed(right, "/pages/1/page", json!(2)),
            changed(right, "/pages/1/page", json!(4)),
            changed(right, "/pages/0/state", json!("fine")),
            changed(right, "/pages", json!([])),
            changed(right, "/total", json!(2)),
            changed(right, "/pages/0/text", json!("x".repeat(128 * 1024))),
        ]
    });
    tries(&mut desk, "search_papers", |right| {
        let many = vec![right["matches"][0].clone(); 41];
        vec![
            changed(right, "/matches/0/document", json!("d-locked")),
            changed(right, "/matches/0/page", json!(0)),
            changed(right, "/matches", json!(many)),
            changed(right, "/matches/0/text", json!("x".repeat(5000))),
        ]
    });
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn whoever_has_no_papers_notices_nothing() {
    let world = world(&[
        |seen| {
            for name in ["list_papers", "search_papers", "read_pages", "view_page"] {
                assert!(!seen.hears(name), "{name}");
            }
            calls("read_pages", json!({"document": "d-ada", "revision": "", "first": 1, "last": 1}))
        },
        |seen| {
            assert!(seen.last().starts_with("Not run."), "{}", seen.last());
            says("Hello.")
        },
    ]);
    let mut desk = Desk::offer(&world, library(), &ALL, &[]);
    desk.ask("Hello?", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    let models = desk.call(json!({"op": "models"}));
    assert!(models["models"][0].get("images").is_none(), "{models}");
    desk.close();
    // Nobody sees pages who has no papers.
    for (wanted, has_them) in [
        (&["page_images"][..], false),
        (&["papers"], false),
        (&["durable", "recovery", "workspace", "page_images"], false),
        (&["durable", "recovery", "workspace", "papers", "page_images"], true),
    ] {
        let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "studio"]));
        host.send(&json!({"v": 1, "op": "hello", "id": "h1", "capabilities": wanted}).to_string());
        let ready = host.event();
        let names = ready["capabilities"].to_string();
        assert_eq!((names.contains("papers"), names.contains("page_images")), (has_them, has_them), "{names}");
        shut_down(host);
    }
}

fn looks(page: u64) -> Say {
    looks_at(page, 100)
}

/// At the upper part of a page.
fn looks_at(page: u64, bottom: usize) -> Say {
    let area =
        json!({"document": "d-ada", "revision": "", "page": page, "left": 0, "top": 0, "right": 100, "bottom": bottom});
    calls("view_page", area)
}

fn data(page: u64) -> String {
    let text = &library().papers["d-ada"].pages[page as usize - 1].2;
    let image = picture(600, 800, &format!("d-ada {page} {text}"));
    format!("data:image/png;base64,{}", image["data"].as_str().unwrap())
}

fn a_model_sees_a_page_and_nobody_else_does() {
    for vendor in ["openai", "anthropic"] {
        let world = world(&[
            |seen| {
                assert!(seen.hears("with your own eyes"));
                looks(4)
            },
            |seen| {
                let (head, picture) =
                    seen.last().split_once('\n').map(|(head, rest)| (head.to_owned(), rest.to_owned())).unwrap();
                assert_eq!(picture, data(4));
                let head: Value = serde_json::from_str(&head).unwrap();
                let expected = json!({"document": "d-ada", "name": "Lifting idempotents.pdf", "revision": "pdf-1", "page": 4,
                    "width": 600, "height": 800});
                assert_eq!(head, expected);
                says("It is a diagram.")
            },
        ]);
        let mut desk = Desk::offer(&world, library(), &with(&PAPERS), &["--provider", vendor]);
        let models = desk.call(json!({"op": "models"}));
        assert!(models["models"].as_array().unwrap().iter().all(|model| model["images"] == true), "{models}");
        desk.ask("What is on page 4?", "read_only");
        assert_eq!(desk.until("finished")["reason"], "answered");
        let tool = desk.log.iter().find(|event| event["event"] == "tool").unwrap();
        let about = json!({"document": "d-ada", "name": "Lifting idempotents.pdf", "revision": "pdf-1", "pages": [4]});
        assert_eq!(tool["about"], about);
        let (_, all) = data(4).split_once(',').map(|(head, data)| (head.to_owned(), data.to_owned())).unwrap();
        assert!(desk.log.iter().all(|event| !event.to_string().contains(&all)), "only the model gets it");
        desk.close();
    }
}

fn nobody_looks_more_than_eight_times_for_one_question() {
    let world = world({
        fn looks_on(seen: &Seen) -> Say {
            looks_at(seen.results().len() as u64 % 4 + 1, seen.results().len() + 50)
        }
        let mut steps: Vec<Step> = vec![looks_on; 9];
        steps.push(|seen| {
            assert!(seen.last().contains("You have looked at 8 pages"), "{}", seen.last());
            says("That is enough.")
        });
        // The next question may look again, and then the oldest have left.
        steps.push(looks_on);
        steps.push(|seen| {
            let results = seen.results();
            let shown: Vec<bool> = results.iter().map(|result| result.contains("base64")).collect();
            assert_eq!(shown, [[false; 4].as_slice(), &[true; 4], &[false], &[true]].concat(), "{results:?}");
            assert!(results[0].contains("is not shown any more"), "{}", results[0]);
            says("Done.")
        });
        Box::leak(steps.into_boxed_slice())
    });
    let mut desk = Desk::offer(&world, library(), &with(&PAPERS), &[]);
    desk.ask("Look at everything.", "auto");
    let done = desk.until("finished");
    assert_eq!(done["reason"], "answered");
    assert_eq!(desk.requests().iter().filter(|tool| **tool == "view_page").count(), 8);
    let conversation = desk.log.iter().find_map(|event| event.get("conversation")).unwrap().clone();
    desk.start(json!({"prompt": "And once more.", "conversation": conversation, "workspace": workspace()}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_picture_that_is_not_what_it_says_is_none() {
    let world = world(&[|_| looks(1), |_| says("Done.")]);
    let mut desk = Desk::offer(&world, library(), &with(&PAPERS), &[]);
    desk.ask("Look.", "auto");
    tries(&mut desk, "view_page", |right| {
        vec![
            changed(right, "/image/sha256", json!("0".repeat(64))),
            changed(right, "/image/bytes", json!(3)),
            changed(right, "/image/media", json!("image/jpeg")),
            changed(right, "/image/media", json!("image/svg+xml")),
            changed(right, "/image/data", json!("Zm9v")),
            changed(right, "/width", json!(601)),
            changed(right, "/page", json!(2)),
            changed(right, "/image", picture(600, 800, &"x".repeat(541 * 1024))),
            changed(right, "/image", json!("https://example.com/page.png")),
        ]
    });
    assert_eq!(desk.until("finished")["reason"], "answered");
    desk.close();
}

fn a_picture_outlives_the_session_and_leaves_with_its_conversation() {
    // As large as it may be.
    let world = world(&[
        |_| looks(4),
        |_| says("A diagram."),
        |seen| {
            assert!(seen.last().contains("base64"), "{}", seen.last());
            says("Still that.")
        },
    ]);
    let mut project = library();
    project.papers.get_mut("d-ada").unwrap().pages[3].2 = "x".repeat(539 * 1024);
    let mut desk = Desk::offer(&world, project, &with(&PAPERS), &[]);
    desk.ask("Look.", "auto");
    assert_eq!(desk.until("finished")["reason"], "answered");
    let conversation = desk.log.iter().find_map(|event| event.get("conversation")).unwrap().clone();
    let project = desk.close();
    let mut desk = Desk::offer(&world, project, &with(&PAPERS), &[]);
    desk.start(json!({"prompt": "And now?", "conversation": conversation, "workspace": workspace()}));
    assert_eq!(desk.until("finished")["reason"], "answered");
    let count = || {
        let file = world.home().join("host-studio").join("lemma.db");
        let file = if file.exists() { file } else { found(&world.home(), ".db") };
        let db = rusqlite::Connection::open(file).unwrap();
        db.query_row("SELECT count(*) FROM picture", [], |row| row.get::<_, i64>(0)).unwrap()
    };
    assert_eq!(count(), 1);
    let gone = desk.call(json!({"op": "delete", "conversation": conversation, "insist": true}));
    assert_eq!(gone["event"], "deleted", "{gone}");
    desk.close();
    assert_eq!(count(), 0);
}

/// A file with this at the end of its name, somewhere in there.
fn found(directory: &std::path::Path, end: &str) -> PathBuf {
    let mut open = vec![directory.to_owned()];
    while let Some(directory) = open.pop() {
        for entry in fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()) {
            if entry.is_dir() {
                open.push(entry);
            } else if entry.to_str().unwrap().ends_with(end) {
                return entry;
            }
        }
    }
    panic!("there is no {end}")
}
