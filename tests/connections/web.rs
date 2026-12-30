//! What somebody asks a model to look up in public, from the command to the request and back. Everything that a search
//! finds here is invented, and so are the addresses.

#[cfg(windows)]
use super::dialogs::{Desk, holds};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    a_run_searches_only_if_somebody_says_so,
    #[cfg(feature = "chatgpt")]
    one_request_is_enough_for_a_search_and_its_answer,
    what_a_search_brings_is_told_and_counted_but_what_it_was_for_stays_out_of_the_report,
    a_model_without_a_search_says_so_once_and_nothing_is_sent_again,
    an_answer_that_breaks_off_after_a_search_is_not_asked_for_again,
    a_search_that_nobody_can_limit_or_do_is_refused_before_anything_is_sent,
    an_answer_and_a_report_on_what_was_read_need_one_request_and_nothing_else_is_taken_for_one,
    #[cfg(windows)]
    what_was_written_down_about_a_page_is_there_in_the_next_window,
    #[cfg(windows)]
    an_answer_from_notes_shows_no_mark_that_leads_nowhere,
    #[cfg(windows)]
    the_last_request_of_a_search_brings_words_and_not_only_a_report,
    a_host_that_has_not_asked_for_it_never_gets_a_search,
    a_host_says_for_every_question_whether_it_may_search,
    a_host_reads_what_was_found_without_a_key,
    a_host_gets_no_more_sources_at_once_than_it_can_take,
    a_host_takes_a_search_back_for_what_follows_as_well,
    a_search_that_was_taken_back_stays_that_way_if_lemma_dies,
    a_host_can_be_late_with_what_it_takes_back,
    a_search_ends_for_the_question_that_is_being_worked_on,
    a_host_says_again_whether_a_question_that_waits_may_search,
];

pub fn search(id: &str, queries: &[&str], urls: &[&str]) -> Value {
    let sources: Vec<_> = urls.iter().map(|url| json!({"type": "url", "url": url})).collect();
    json!({"type": "web_search_call", "id": id, "status": "completed",
        "action": {"type": "search", "query": queries[0], "queries": queries, "sources": sources}})
}

pub fn open(id: &str, url: &str) -> Value {
    json!({"type": "web_search_call", "id": id, "status": "completed", "action": {"type": "open_page", "url": url}})
}

/// An answer that cites each of these for all of it.
pub fn cites(text: &str, sources: &[(&str, &str)]) -> Value {
    let end = text.chars().count();
    let cite = |(url, title): &(&str, &str)| json!({"type": "url_citation", "start_index": 0, "end_index": end, "url": url, "title": title});
    let mut message = message(text);
    message["content"][0]["annotations"] = sources.iter().map(cite).collect();
    message
}

/// Sends this output as a provider does that searches: each item begins, and then it is there.
pub fn play(reply: &mut Reply, output: &[Value]) {
    reply.stream();
    for (index, item) in output.iter().enumerate() {
        if item["type"] == "web_search_call" {
            let (id, item) =
                (&item["id"], json!({"type": "web_search_call", "id": item["id"], "status": "in_progress"}));
            reply.event(&json!({"type": "response.output_item.added", "output_index": index, "item": item}));
            for state in ["in_progress", "searching", "completed"] {
                let kind = format!("response.web_search_call.{state}");
                reply.event(&json!({"type": kind, "output_index": index, "item_id": id}));
            }
        } else if let Some(text) = item["content"][0]["text"].as_str() {
            reply.event(&json!({"type": "response.output_text.delta", "output_index": index, "delta": text}));
        }
        reply.event(&json!({"type": "response.output_item.done", "output_index": index, "item": item}));
    }
    let usage = json!({"input_tokens": 9_000, "input_tokens_details": {"cached_tokens": 1_000}, "output_tokens": 300,
        "output_tokens_details": {"reasoning_tokens": 200}});
    let response = json!({"status": "completed", "model": "gpt-fixture", "output": output, "usage": usage});
    reply.event(&json!({"type": "response.completed", "response": response}));
    reply.end();
}

pub const PAPER: &str = "https://arxiv.org/abs/2601.01234v2";
pub const INDEX: &str = "https://index.example/list";

/// Whether this offers a search, and then whether it may fetch anything.
pub fn offered(body: &Value) -> Option<bool> {
    let tools = body["tools"].as_array()?;
    assert!(tools.len() == 1 && tools[0]["type"] == "web_search", "{tools:?}");
    Some(tools[0]["external_web_access"].as_bool().unwrap())
}

/// Searches if it can. A plan takes the search and what belongs to it, and nothing else that is new.
fn searcher(request: &Received, reply: &mut Reply) {
    if request.path != "/v1/responses" {
        return model(request, reply);
    }
    let body = request.json();
    let last = body["input"].as_array().unwrap().iter().rfind(|item| item["role"] == "user").unwrap();
    match (last["content"].as_str().unwrap(), offered(&body)) {
        (_, None) if request.header("authorization").ends_with(HOST_KEY) => say(reply, "Nothing was looked up."),
        (_, None) => model(request, reply),
        ("everything", _) => {
            let urls: Vec<_> =
                (0..400).map(|number| format!("https://many.example/{number}/{}", "x".repeat(1_500))).collect();
            let queries: Vec<_> = (0..200).map(|number| format!("{number} {}", "y".repeat(3_000))).collect();
            let [urls, queries] = [&urls, &queries].map(|list| list.iter().map(String::as_str).collect::<Vec<_>>());
            let answer = "z".repeat(500);
            let cite =
                |start| json!({"type": "url_citation", "start_index": start, "end_index": start + 1, "url": PAPER});
            let mut cited = cites(&answer, &[]);
            cited["content"][0]["annotations"] =
                (0..150).map(cite).chain([json!({"type": "url_citation", "url": "file:///x"})]).collect();
            play(reply, &[search("ws_1", &queries, &urls), cited]);
        }
        ("turned down", _) => {
            let error = json!({"code": "subscription_sharing_unsupported_capability", "message": "SECRET",
                "param": "tools[0].type", "type": "invalid_request_error"});
            reply.full(400, &[("x-request-id", REQUEST_ID)], &json!({"error": error}).to_string());
        }
        ("break off", _) => {
            reply.stream();
            let item = search("ws_1", &["marmalade"], &[PAPER]);
            reply.event(&json!({"type": "response.output_item.done", "output_index": 0, "item": item}));
            reply.event(&json!({"type": "response.output_text.delta", "output_index": 1, "delta": "Half an"}));
            reply.hang_up();
        }
        _ => play(
            reply,
            &[
                json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "opaque", "summary": []}),
                search("ws_1", &["marmalade", "quince"], &[PAPER, INDEX]),
                open("ws_2", PAPER),
                cites("It is shown in §3.", &[(PAPER, "On marmalade")]),
            ],
        ),
    }
}

fn a_run_searches_only_if_somebody_says_so() {
    let world = World::new(searcher);
    let auths = if cfg!(feature = "chatgpt") { &["chatgpt", "api-key"][..] } else { &["api-key"] };
    for auth in auths {
        let before = world.questions().len();
        for web in [&[][..], &["--web", "off"], &["--web", "cached"], &["--web=live"]] {
            let done = finish(&mut world.lemma(&[&["run", "--auth", auth], web, &["hello"]].concat()), b"");
            assert_eq!(done.code(), 0, "{}", done.stderr);
        }
        let bodies: Vec<_> = world.questions()[before..].iter().map(|request| request.body.clone()).collect();
        let [usual, off, cached, live] = &bodies[..] else { panic!("one request for each") };
        assert_eq!(usual, off);
        assert!(!usual.contains("web") && !usual.contains("include"), "{usual}");
        // Nobody gets more or less than they have said, and nothing else is different.
        assert_eq!(cached.replace("\"external_web_access\":false", "\"external_web_access\":true"), *live);
        let [mut usual, cached] = [usual, cached].map(|body| serde_json::from_str::<Value>(body).unwrap());
        assert_eq!(offered(&cached), Some(false));
        usual["tools"] = cached["tools"].clone();
        usual["include"] = json!(["reasoning.encrypted_content", "web_search_call.action.sources"]);
        let note = cached["input"].as_array().unwrap().iter().position(|item| {
            item["content"]
                .as_str()
                .is_some_and(|text| text.starts_with("Lemma note: from here on you can look around"))
        });
        usual["input"].as_array_mut().unwrap().insert(note.unwrap(), cached["input"][note.unwrap()].clone());
        assert_eq!(usual, cached);
    }
}

/// This is how somebody asks for one answer and no more, whatever it takes.
#[cfg(feature = "chatgpt")]
fn one_request_is_enough_for_a_search_and_its_answer() {
    let world = World::new(searcher);
    let settings = fs::read(world.home().join("cli/settings.json")).unwrap();
    let options =
        ["--auth", "chatgpt", "--model", "gpt-6.3-astra", "--effort", "high", "--max-requests", "1", "--time"];
    for (web, is_live) in [("cached", false), ("live", true)] {
        let before = world.questions().len();
        let arguments = [&["run"], &options[..], &["10m", "--web", web, "--usage", "where is this shown?"]].concat();
        let done = finish(&mut world.lemma(&arguments), b"");
        assert_eq!((done.code(), &*done.stdout), (0, "It is shown in §3.\n"), "{}", done.stderr);
        let [request] = &world.questions()[before..] else { panic!("one request") };
        assert_eq!(offered(&request.json()), Some(is_live));
        assert!(request.header("authorization").starts_with("Bearer access-"));
    }
    assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), settings);
}

fn what_a_search_brings_is_told_and_counted_but_what_it_was_for_stays_out_of_the_report() {
    let world = World::new(searcher);
    let path = world.scratch.path().join("report.json");
    let done = finish(
        world.lemma(&["run", "--web", "live", "--usage", "--report"]).arg(&path).arg("where is this shown?"),
        b"",
    );
    assert_eq!((done.code(), &*done.stdout), (0, "It is shown in §3.\n"), "{}", done.stderr);
    let told: Vec<_> = done.stderr.lines().skip(1).collect();
    assert_eq!(
        &told[..3],
        [
            "lemma: Searched the web for \"marmalade\" and \"quince\": 2 sources",
            "lemma: Opened https://arxiv.org/abs/2601.01234v2",
            "lemma: source: https://arxiv.org/abs/2601.01234v2 \"On marmalade\"",
        ],
        "{}",
        done.stderr
    );
    assert!(done.stderr.contains("Web: 1 search (2 queries), 1 page opened."), "{}", done.stderr);
    let report = fs::read_to_string(path).unwrap();
    for word in ["marmalade", "quince", "arxiv", "index.example", "where is this", "shown"] {
        assert!(!report.contains(word), "{word}");
    }
    let report: Value = serde_json::from_str(&report).unwrap();
    let looked = json!({"searches": 1, "queries": 2, "pages": 1, "finds": 0, "failed": 0, "others": 0});
    assert_eq!(report["web"], json!({"asked": "live", "looked": looked}));
    assert_eq!(report["each"][0]["web"], json!({"allowed": "live", "looked": looked}));
}

fn a_model_without_a_search_says_so_once_and_nothing_is_sent_again() {
    let world = World::new(searcher);
    let done = finish(&mut world.lemma(&["run", "--web", "live", "turned down"]), b"");
    assert_eq!((done.code(), &*done.stdout), (1, ""));
    assert!(done.stderr.contains("has no web search for this model or account"), "{}", done.stderr);
    assert!(!done.stderr.contains("SECRET"));
    assert_eq!(world.questions().len(), 1);
}

fn an_answer_that_breaks_off_after_a_search_is_not_asked_for_again() {
    let world = World::new(searcher);
    let path = world.scratch.path().join("report.json");
    // With a key, Persist has a limit in dollars here, and that rules out a search.
    let persist: &[&str] = if cfg!(feature = "chatgpt") { &["--persist"] } else { &[] };
    let mut lemma = world.lemma(&["run", "--web", "live", "--report"]);
    let done = finish(lemma.arg(&path).args(persist).arg("break off"), b"");
    assert_ne!(done.code(), 0);
    assert_eq!(world.questions().len(), 1);
    let report: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(report["each"][0]["web"]["looked"]["searches"], 1);
    assert_eq!(report["requests"], 1);
}

fn a_search_that_nobody_can_limit_or_do_is_refused_before_anything_is_sent() {
    let world = World::new(searcher);
    for (options, words) in [
        (
            &["--auth", "api-key", "--web", "live", "--max-cost", "1"][..],
            "Nobody can say what a web search costs at most",
        ),
        (&["--web", "sometimes"], "--web takes live, cached or off."),
    ] {
        let done = finish(&mut world.lemma(&[&["run"], options, &["hello"]].concat()), b"");
        assert_eq!((done.code(), &*done.stdout), (2, ""), "{options:?}");
        assert!(done.stderr.contains(words), "{}", done.stderr);
    }
    // Persist has a limit in dollars unless somebody has dropped it, and a plan never has one.
    let done = finish(&mut world.lemma(&["run", "--auth", "api-key", "--web", "live", "--persist", "hello"]), b"");
    assert_eq!(done.code(), 2, "{}", done.stderr);
    assert!(done.stderr.contains("--max-cost off for lemma run"), "{}", done.stderr);
    assert_eq!(world.questions().len(), 0);
    // That is how. Every other limit stays, and it is for this run only.
    let mut arguments = vec!["run", "--auth", "api-key", "--web", "live", "--persist", "--max-cost", "off"];
    arguments.extend(["--max-requests", "1", "where is this shown?"]);
    let done = finish(&mut world.lemma(&arguments), b"");
    assert!(done.stdout.contains("It is shown in §3."), "{}", done.stderr);
    let [request] = &world.questions()[..] else { panic!("one request") };
    let tools = request.json()["tools"].as_array().unwrap().clone();
    assert!(tools.iter().any(|tool| tool["type"] == "web_search"), "{tools:?}");
    let arguments = ["run", "--auth", "api-key", "--web", "live", "--persist", "hello"];
    assert_eq!(finish(&mut world.lemma(&arguments), b"").code(), 2);
}

fn own_call(id: &str, name: &str, arguments: Value) -> Value {
    json!({"type": "function_call", "id": format!("fc_{id}"), "call_id": id, "name": name, "status": "completed",
        "arguments": arguments.to_string()})
}

const PROPOSITION: &str = "It is Proposition 4.3: $\\sum_{h \\le x} 1 \\ge m$.";

/// Looks something up and then says it in every way that a model can choose. The first two are how it once got lost.
fn reporter(request: &Received, reply: &mut Reply) {
    if request.path != "/v1/responses" {
        return model(request, reply);
    }
    let body = request.json();
    let input = body["input"].as_array().unwrap();
    let results: Vec<_> = input.iter().filter(|item| item["type"] == "function_call_output").collect();
    let asked = input.iter().rfind(|item| item["role"] == "user").unwrap()["content"].as_str().unwrap();
    let report = |status: &str| own_call("r1", "report", json!({"status": status, "addressed": []}));
    let looked = [search("ws_1", &["marmalade"], &[PAPER, INDEX]), open("ws_2", PAPER)];
    let answer = cites(PROPOSITION, &[(PAPER, "On marmalade")]);
    let mut remark = answer.clone();
    remark["phase"] = "commentary".into();
    let rest = match (asked, results.len()) {
        ("report alone", 0) => vec![report("complete")],
        ("a remark", 0) => vec![remark, report("complete")],
        ("notes", 0) => {
            vec![own_call("n1", "note", json!({"text": "arXiv:2601.01234v2, Proposition 4.3, for x > 7. Read there."}))]
        }
        ("report alone" | "a remark", _) => return play(reply, &[open("ws_3", PAPER), answer]),
        ("report first", _) => vec![report("complete"), answer],
        ("partial", _) => vec![answer, report("partial")],
        // It has only its notes, so the provider cannot turn this into a link.
        ("from notes", 0) => {
            vec![own_call("n1", "note", json!({"text": format!("Proposition 4.3, {PAPER}")})), report("complete")]
        }
        ("from notes", _) | ("only a draft", _) => {
            let mark = "\u{e200}cite\u{e202}turn8view0\u{e202}turn6view0\u{e201}";
            return play(reply, &[cites(&format!("{PROPOSITION}{mark}\nSee {PAPER}."), &[])]);
        }
        ("a tight limit", 0) => vec![own_call("n1", "note", json!({"text": format!("Proposition 4.3, {PAPER}")}))],
        ("a tight limit", 1) if !request.body.contains("this is the last request") => {
            return play(reply, &[own_call("n2", "note", json!({"text": "The same."})), report("complete")]);
        }
        ("a tight limit", _) => return play(reply, &[cites(&format!("{PROPOSITION} See {PAPER}."), &[])]),
        ("notes", _) => vec![answer, own_call("r2", "report", json!({"status": "complete", "addressed": []}))],
        _ => vec![answer, report("complete")],
    };
    play(reply, &[&looked[..], &rest].concat());
}

fn an_answer_and_a_report_on_what_was_read_need_one_request_and_nothing_else_is_taken_for_one() {
    let auths = if cfg!(feature = "chatgpt") { &["chatgpt", "api-key"][..] } else { &["api-key"] };
    for auth in auths {
        for (prompt, requests, code) in
            [("report alone", 2, 0), ("a remark", 2, 0), ("at once", 1, 0), ("report first", 1, 0), ("partial", 1, 1)]
        {
            let world = World::new(reporter);
            let mut arguments = vec!["run", "--auth", auth, "--web", "live", "--persist", prompt];
            if *auth == "api-key" {
                arguments.extend(["--max-cost", "off"]);
            }
            let done = finish(&mut world.lemma(&arguments), b"");
            let sent = world.questions();
            assert_eq!((sent.len(), done.code()), (requests, code), "{prompt}: {}", done.stderr);
            assert_eq!(done.stdout.matches("Proposition 4.3").count(), 1, "{prompt}: {}", done.stdout);
            assert!(done.stdout.contains(PROPOSITION), "{}", done.stdout);
            assert!(done.stderr.contains(PAPER), "{prompt}: {}", done.stderr);
            // It is told how to end before it has read anything, and after what it is told otherwise.
            let body = &sent[0].body;
            let order = body.find("call note and report in one reply").unwrap();
            assert!(!body.contains("answer and report in one reply"));
            assert!(body.find("Persist is on for the next message").unwrap() < order);
            if requests == 2 {
                let second = sent[1].json();
                let input = second["input"].as_array().unwrap();
                let result = input.iter().find(|item| item["type"] == "function_call_output").unwrap();
                let output = result["output"].as_str().unwrap();
                assert!(output.contains(&format!("Opened: {PAPER}")), "{output}");
                let looked = input.iter().filter(|item| item["type"] == "web_search_call").count();
                assert_eq!((looked, sent[1].body.matches("call note and report in one reply").count()), (2, 1));
            }
        }
    }
}

#[cfg(windows)]
fn an_answer_from_notes_shows_no_mark_that_leads_nowhere() {
    let world = World::searching(reporter);
    let mut arguments = vec!["run", "--auth", "api-key", "--max-cost", "off", "--web", "live", "--persist"];
    arguments.push("from notes");
    let done = finish(&mut world.lemma(&arguments), b"");
    assert_eq!((world.questions().len(), done.code()), (2, 0), "{}", done.stderr);
    assert_eq!(done.stdout, format!("{PROPOSITION}\nSee {PAPER}.\n"));
    assert!(done.stderr.contains("1 citation has no address that can be shown."), "{}", done.stderr);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.enter("/limits 5 $off");
    let answer = desk.enter("from notes");
    holds(&answer, &["It is Proposition 4.3", "1 citation has no address that can be shown."]);
    assert!(!answer.contains("turn8view0"), "{answer}");
    desk.leave();
    // Nor does work that is read again later, when there was no request left to report it.
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.enter("/limits 1 $off");
    holds(&desk.enter("only a draft"), &["Request limit reached."]);
    let draft = desk.enter("/attempt");
    holds(&draft, &["It is Proposition 4.3"]);
    assert!(!draft.contains("turn8view0"), "{draft}");
    desk.leave();
}

/// A limit that is used up by reading and reporting would leave nothing that a person could use.
#[cfg(windows)]
fn the_last_request_of_a_search_brings_words_and_not_only_a_report() {
    let world = World::searching(reporter);
    let run = |requests: &str| {
        let mut arguments = vec!["run", "--auth", "api-key", "--max-cost", "off", "--web", "live", "--persist"];
        arguments.extend(["--max-requests", requests, "a tight limit"]);
        finish(&mut world.lemma(&arguments), b"")
    };
    let done = run("2");
    // Nobody has said that the question is settled, so this is no answer. But it is there.
    assert_eq!((world.questions().len(), done.code()), (2, 1), "{}", done.stderr);
    assert!(done.stdout.contains(PROPOSITION), "{} {}", done.stdout, done.stderr);
    assert!(done.stderr.contains("it is not an answer yet"), "{}", done.stderr);
    let told = |at: usize| world.questions()[at].body.matches("this is the last request").count();
    assert_eq!((told(0), told(1)), (0, 1));
    // With one more, the model reports as usual and then answers.
    let done = run("3");
    assert_eq!((world.questions().len(), done.code()), (5, 0), "{}", done.stderr);
    assert!(done.stdout.contains(PROPOSITION), "{}", done.stdout);
    assert_eq!((told(2), told(3), told(4)), (0, 0, 1));
    // Whoever gets more hears again how to go on with more.
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.enter("/limits 2 $off");
    holds(&desk.enter("a tight limit"), &["Request limit reached."]);
    desk.enter("/resume 5");
    let body = &world.questions()[7].body;
    let last = |words: &str| body.rfind(words).unwrap();
    assert!(last("this is the last request") < last("call note in every reply"), "{body}");
    desk.leave();
}

#[cfg(windows)]
fn what_was_written_down_about_a_page_is_there_in_the_next_window() {
    let world = World::searching(reporter);
    let mut desk = Desk::at(&world);
    desk.ready();
    desk.enter("/persist");
    desk.enter("/limits 1 $off");
    holds(&desk.enter("notes"), &["Request limit reached."]);
    let sources = desk.enter("/sources");
    holds(&sources, &[PAPER, "found, not opened"]);
    let status = desk.enter("/status");
    let id = status.split("Conversation ").nth(1).unwrap().split('.').next().unwrap().to_owned();
    desk.leave();
    let mut desk = Desk::with(&world, &["resume", &id], &[]);
    desk.ready();
    holds(&desk.enter("/sources"), &[PAPER, "found, not opened"]);
    assert_eq!(world.questions().len(), 1);
    holds(&desk.enter("/resume 1"), &["It is Proposition 4.3"]);
    desk.leave();
    let sent = world.questions();
    assert_eq!(sent.len(), 2);
    for part in ["Proposition 4.3, for x > 7. Read there.", PAPER, "\"content\":\"notes\""] {
        assert!(sent[1].body.contains(part), "{part}: {}", sent[1].body);
    }
    // It is one question, so both requests count for it.
    let mut lemma = world.lemma(&["history", &id]);
    assert!(finish(&mut lemma, b"").stdout.contains("Proposition 4.3"));
}

const HELLO: &str =
    r#"{"v":1,"op":"hello","id":"h1","capabilities":["durable","recovery","models","workspace","web"]}"#;

/// A host that can say whether a question may search.
fn host(world: &World) -> hosts::Desk {
    let (desk, ready) = hosts::Desk::greet(world, "exposition", HELLO);
    assert!(ready["capabilities"].as_array().unwrap().contains(&json!("web")), "{ready}");
    desk
}

/// Asks this, and waits for its end. Returns the conversation and what has happened.
fn ask(desk: &mut hosts::Desk, id: &str, wish: Value) -> (String, Vec<Value>) {
    let mut start = json!({"op": "start", "id": id, "prompt": "where is this shown?"});
    start.as_object_mut().unwrap().extend(wish.as_object().unwrap().clone());
    let accepted = desk.call(start);
    assert_eq!(accepted["event"], "accepted", "{accepted}");
    let events = desk.0.until("finished");
    (accepted["conversation"].as_str().unwrap().into(), events)
}

fn researched(events: &[Value]) -> Vec<Value> {
    events.iter().filter(|event| event["event"] == "research").cloned().collect()
}

fn a_host_that_has_not_asked_for_it_never_gets_a_search() {
    let world = World::searching(searcher);
    world.save("host-exposition/openai", HOST_KEY);
    let mut old = hosts::Desk::open(&world, "exposition");
    for web in ["live", "cached"] {
        let start = json!({"op": "start", "id": "s1", "prompt": "hello", "web": web});
        assert_eq!(old.refusal(start), "invalid_request");
    }
    let (conversation, events) = ask(&mut old, "s1", json!({}));
    assert_eq!(researched(&events), [] as [Value; 0]);
    for op in ["sources", "revoke_web"] {
        let command = json!({"op": op, "id": "x1", "conversation": conversation, "run": events[0]["run"]});
        assert_eq!(old.refusal(command), "unsupported_operation");
    }
    assert!(old.call(json!({"op": "usage", "id": "u1", "conversation": conversation})).get("web").is_none());
    shut_down(old.0);
    let [request] = &world.questions()[..] else { panic!("one request") };
    assert!(!request.body.contains("web"), "{}", request.body);
    // What a session with it has looked up does not get into a reply of one without it.
    let mut desk = host(&world);
    let (conversation, _) = ask(&mut desk, "s2", json!({"web": "live"}));
    let usage = json!({"op": "usage", "id": "u2", "conversation": conversation});
    assert_eq!(desk.call(usage.clone())["web"]["searches"], 1);
    shut_down(desk.0);
    let mut old = hosts::Desk::open(&world, "exposition");
    let usage = old.call(usage);
    assert!(usage["requests"] == 1 && usage.get("web").is_none(), "{usage}");
    shut_down(old.0);
}

fn a_host_says_for_every_question_whether_it_may_search() {
    let world = World::searching(searcher);
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = host(&world);
    let models = desk.call(json!({"op": "models", "id": "m1"}));
    assert_eq!(models["models"][0]["web"], json!(["live", "cached"]));
    // What was said without a word about it stays out of every search, for good.
    let (private, _) = ask(&mut desk, "s1", json!({}));
    let mut start = json!({"op": "start", "id": "s2", "prompt": "Go on.", "conversation": private, "web": "live"});
    assert_eq!(desk.refusal(start.clone()), "web_sealed");
    // So does everything that comes from a project.
    start["conversation"] = Value::Null;
    start["workspace"] = json!({"project": "p1"});
    assert_eq!(desk.refusal(start.clone()), "web_sealed");
    start["workspace"] = Value::Null;
    start["limits"] = json!({"dollars": "0.50"});
    assert_eq!(desk.refusal(start), "web_uncapped");

    let before = world.questions().len();
    let wish = json!({"web": "live"});
    let (public, events) = ask(&mut desk, "s3", wish.clone());
    let research = researched(&events);
    let shown: Vec<_> = research.iter().map(|event| (&event["act"], &event["queries"], &event["url"])).collect();
    let nothing = Value::Null;
    assert_eq!(
        shown,
        [(&json!("search"), &json!(["marmalade", "quince"]), &nothing), (&json!("open"), &nothing, &json!(PAPER))],
        "{research:?}"
    );
    // The same command asks nobody again, and it means nothing else later.
    let mut again = json!({"op": "start", "id": "s3", "prompt": "where is this shown?", "web": "live"});
    assert_eq!(desk.call(again.clone())["state"], "finished");
    for other in [json!("cached"), json!("off"), Value::Null] {
        again["web"] = other;
        assert_eq!(desk.refusal(again.clone()), "conflict");
    }
    ask(&mut desk, "s4", json!({"web": "cached", "conversation": public}));
    ask(&mut desk, "s5", json!({"web": "off", "conversation": public}));
    let offers: Vec<_> = world.questions()[before..].iter().map(|request| offered(&request.json())).collect();
    assert_eq!(offers, [Some(true), Some(false), None]);
    // From then on there is something in it that was not meant for a search.
    let start = json!({"op": "start", "id": "s6", "prompt": "Go on.", "conversation": public, "web": "live"});
    assert_eq!(desk.refusal(start), "web_sealed");
    shut_down(desk.0);
    assert!(world.accesses().iter().all(|access| !access.contains(" cli/")));
}

fn a_host_reads_what_was_found_without_a_key() {
    let world = World::searching(searcher);
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = host(&world);
    let (conversation, events) = ask(&mut desk, "s1", json!({"web": "live"}));
    let run = &events[0]["run"];
    let usage = desk.call(json!({"op": "usage", "id": "u1", "run": run}));
    let looked = json!({"searches": 1, "queries": 2, "pages": 1, "finds": 0, "failed": 0, "others": 0});
    assert_eq!(usage["web"], looked);
    shut_down(desk.0);
    // Another process, and nobody who could pay.
    world.forget("host-exposition/openai");
    let connections = world.connections();
    let mut desk = host(&world);
    let sources = desk.call(json!({"op": "sources", "id": "o1", "conversation": conversation}));
    assert_eq!((&sources["looked"], &sources["queries"]), (&looked, &json!(["marmalade", "quince"])));
    let time = &sources["sources"][0]["time"];
    assert!(time.as_i64().unwrap() > 1_700_000_000_000);
    // A place counts within one part of an answer, and it belongs to one address.
    let citation = json!({"run": run, "request": 1, "part": 0, "url": PAPER, "start": 0, "end": 18, "pages": null});
    let paper = json!({
        "title": "On marmalade", "arxiv": "2601.01234", "doi": null, "run": run, "request": 1, "time": time,
        "forms": [{"url": PAPER, "title": "On marmalade", "version": 2, "age": null, "opened": true, "cited": true}],
        "citations": [citation], "citations_left_out": 0, "examined": null, "verified": null
    });
    let list = json!({
        "title": null, "arxiv": null, "doi": null, "run": run, "request": 1, "time": time,
        "forms": [{"url": INDEX, "title": null, "version": null, "age": null, "opened": false, "cited": false}], "citations": [],
        "citations_left_out": 0, "examined": null, "verified": null
    });
    assert_eq!(sources["sources"], json!([paper, list]));
    for key in ["left_out", "queries_left_out", "unlisted"] {
        assert!(sources.get(key).is_none(), "{key}");
    }
    assert_eq!(desk.refusal(json!({"op": "sources", "id": "o2", "conversation": "c-none"})), "unknown_conversation");
    let history = desk.call(json!({"op": "history", "id": "h2", "conversation": conversation}));
    assert_eq!(researched(history["events"].as_array().unwrap()).len(), 2);
    shut_down(desk.0);
    assert_eq!((world.questions().len(), world.connections()), (1, connections));
}

fn a_host_gets_no_more_sources_at_once_than_it_can_take() {
    let world = World::searching(searcher);
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = host(&world);
    let (conversation, _) = ask(&mut desk, "s1", json!({"web": "live", "prompt": "everything"}));
    let sources = desk.call(json!({"op": "sources", "id": "o1", "conversation": conversation}));
    let length = sources.to_string().len();
    assert!((400_000..540_000).contains(&length), "{length}");
    let (listed, queries) = (sources["sources"].as_array().unwrap(), sources["queries"].as_array().unwrap());
    assert_eq!(listed.len() as u64 + sources["left_out"].as_u64().unwrap(), 401);
    assert_eq!(queries.len() as u64 + sources["queries_left_out"].as_u64().unwrap(), 200);
    // What an answer relies on comes first, and the latest searches are the ones that are there.
    assert_eq!((&listed[0]["forms"][0]["url"], &listed[0]["citations_left_out"]), (&json!(PAPER), &json!(50)));
    assert_eq!(listed[0]["citations"].as_array().unwrap().len(), 100);
    assert!(queries.last().unwrap().as_str().unwrap().starts_with("199 "));
    assert_eq!(sources["unlisted"], 1);
    shut_down(desk.0);
}

/// Holds the first question. All of them are allowed to search.
fn held(world: &World, gate: &Gate) -> (hosts::Desk, Value, Value) {
    world.save("host-exposition/openai", HOST_KEY);
    let mut desk = host(world);
    let first = desk.call(json!({"op": "start", "id": "s1", "prompt": "where is this shown?", "web": "live"}));
    gate.reached(1);
    let queue = json!({"op": "queue", "id": "q1", "conversation": first["conversation"], "prompt": "And there?", "web": "live"});
    let second = desk.call(queue);
    assert_eq!(second["state"], "queued", "{second}");
    (desk, first, second)
}

fn waiting() -> (World, Arc<Gate>) {
    let gate = Gate::new();
    let held = gate.clone();
    let world = World::searching(move |request, reply| {
        if request.path == "/v1/responses" {
            held.hold();
        }
        searcher(request, reply);
    });
    (world, gate)
}

fn a_search_that_was_taken_back_stays_that_way_if_lemma_dies() {
    let (world, gate) = waiting();
    let (mut desk, first, second) = held(&world, &gate);
    assert_eq!(desk.call(json!({"op": "revoke_web", "id": "w1", "run": first["run"]}))["state"], "revoked");
    // The answer never gets here.
    desk.0.child.kill().unwrap();
    drop(desk);
    gate.open();
    let mut desk = host(&world);
    let resume = json!({"op": "resume", "id": "r1", "run": second["run"], "web": "live"});
    assert_eq!(desk.refusal(resume), "web_sealed");
    desk.call(json!({"op": "stop", "id": "x1", "run": second["run"]}));
    let start =
        json!({"op": "start", "id": "s2", "prompt": "Go on.", "conversation": first["conversation"], "web": "live"});
    assert_eq!(desk.refusal(start), "web_sealed");
    shut_down(desk.0);
    assert_eq!(world.questions().len(), 1);
}

/// The question that it names is over, and the next one has begun by itself.
fn a_host_can_be_late_with_what_it_takes_back() {
    let (world, gate) = waiting();
    let (mut desk, first, second) = held(&world, &gate);
    gate.open();
    desk.end(&first["run"]);
    gate.reached(2);
    assert_eq!(desk.call(json!({"op": "revoke_web", "id": "w1", "run": first["run"]}))["state"], "revoked");
    let status = desk.call(json!({"op": "status", "id": "t1", "run": second["run"]}));
    assert_eq!(status["state"], "active", "{status}");
    gate.open();
    desk.end(&second["run"]);
    let start =
        json!({"op": "start", "id": "s2", "prompt": "Go on.", "conversation": first["conversation"], "web": "live"});
    assert_eq!(desk.refusal(start), "web_sealed");
    shut_down(desk.0);
}

fn a_host_takes_a_search_back_for_what_follows_as_well() {
    // It is about the whole conversation, whichever of its questions somebody names.
    for named in [None, Some(0), Some(1)] {
        let is_revoked = named.is_some();
        let (world, gate) = waiting();
        let (mut desk, first, second) = held(&world, &gate);
        let run = [&first["run"], &second["run"]][named.unwrap_or(0)];
        let revoke = json!({"op": "revoke_web", "id": "w1", "run": run});
        if is_revoked {
            assert_eq!(desk.call(revoke.clone())["state"], "revoked");
        }
        gate.open();
        gate.open();
        desk.end(&first["run"]);
        desk.end(&second["run"]);
        let offers: Vec<_> = world.questions().iter().map(|request| offered(&request.json())).collect();
        assert_eq!(offers, [Some(true), if is_revoked { None } else { Some(true) }]);
        if is_revoked {
            assert_eq!(desk.call(revoke)["state"], "revoked");
            let start = json!({"op": "start", "id": "s2", "prompt": "Go on.", "conversation": first["conversation"], "web": "live"});
            assert_eq!(desk.refusal(start), "web_sealed");
        }
        shut_down(desk.0);
    }
}

/// It names the one that waits, and the one before it has another request to go.
fn a_search_ends_for_the_question_that_is_being_worked_on() {
    for is_revoked in [false, true] {
        let gate = Gate::new();
        let held_back = gate.clone();
        let world = World::searching(move |request, reply| {
            if request.path != "/v1/responses" {
                return model(request, reply);
            }
            held_back.hold();
            let note = json!({"type": "function_call", "id": "fc_1", "call_id": "c1", "name": "note", "status": "completed",
                "arguments": json!({"text": "Look there again."}).to_string()});
            play(reply, &[search("ws_1", &["marmalade"], &[PAPER]), note]);
        });
        world.save("host-exposition/openai", HOST_KEY);
        let mut desk = host(&world);
        let start = json!({"op": "start", "id": "s1", "prompt": "Settle this.", "web": "live", "persist": true});
        let first = desk.call(start);
        gate.reached(1);
        let queue = json!({"op": "queue", "id": "q1", "conversation": first["conversation"], "prompt": "And there?", "web": "live"});
        let second = desk.call(queue);
        assert_eq!(second["state"], "queued", "{second}");
        if is_revoked {
            assert_eq!(desk.call(json!({"op": "revoke_web", "id": "w1", "run": second["run"]}))["state"], "revoked");
        }
        gate.open();
        gate.reached(2);
        let offers: Vec<_> = world.questions().iter().map(|request| offered(&request.json())).collect();
        assert_eq!(offers, [Some(true), if is_revoked { None } else { Some(true) }]);
        // Everything has been seen, and the request that is out has no answer.
        desk.0.child.kill().unwrap();
    }
}

fn a_host_says_again_whether_a_question_that_waits_may_search() {
    for (web, expected) in [(json!("cached"), Some(false)), (Value::Null, None)] {
        let (world, gate) = waiting();
        let (mut desk, first, second) = held(&world, &gate);
        // One without the web in between holds back what comes after it.
        let conversation = &first["conversation"];
        let plain =
            desk.call(json!({"op": "queue", "id": "q2", "conversation": conversation, "prompt": "Never mind."}));
        assert_eq!(plain["state"], "queued");
        let late = json!({"op": "queue", "id": "q3", "conversation": conversation, "prompt": "hello", "web": "live"});
        assert_eq!(desk.refusal(late), "web_sealed");
        let capped = json!({"op": "queue", "id": "q4", "conversation": conversation, "prompt": "hello", "web": "live", "limits": {"dollars": "1"}});
        assert_eq!(desk.refusal(capped), "web_uncapped");
        desk.call(json!({"op": "stop", "id": "x2", "run": plain["run"]}));
        desk.call(json!({"op": "stop", "id": "x1", "run": first["run"]}));
        gate.open();
        gate.open();
        let state = |desk: &mut hosts::Desk| desk.call(json!({"op": "status", "id": "t1", "run": first["run"]}));
        while state(&mut desk)["state"] != "finished" {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut resume = json!({"op": "resume", "id": "r1", "run": second["run"], "web": web});
        resume["workspace"] = json!({"project": "p1"});
        assert_eq!(desk.refusal(resume.clone()), if web.is_null() { "no_workspace" } else { "web_sealed" });
        resume["workspace"] = Value::Null;
        assert_eq!(desk.call(resume)["state"], "active");
        desk.end(&second["run"]);
        shut_down(desk.0);
        assert_eq!(offered(&world.questions().last().unwrap().json()), expected);
    }
}

#[cfg(windows)]
pub mod windows {
    use std::time::Duration;

    use super::super::dialogs::Desk;
    use super::super::panels::{SIZE, at, choose, open as window_of, said};
    use super::*;
    use support::window::Window;

    pub const TESTS: &[(&str, fn())] = tests![
        a_conversation_searches_and_says_where_it_has_looked,
        what_was_said_without_the_web_needs_a_yes_before_a_search,
        a_question_of_its_own_takes_nothing_along,
        turning_it_off_counts_at_once_and_from_then_on,
        what_an_answer_says_after_the_web_is_off_needs_a_yes_as_well,
        turning_it_off_counts_for_the_other_conversation_as_well,
        a_model_without_a_search_is_asked_for_one_once,
        a_limit_in_dollars_comes_before_a_search,
        what_is_said_while_a_limit_keeps_the_web_away_needs_a_yes_as_well,
        what_is_added_once_persist_has_taken_the_web_away_stays_private,
        what_is_added_stays_private_if_the_window_closes_before_the_answer_ends,
        a_question_that_waits_gets_a_limit_and_loses_the_web,
        a_limit_asks_nothing_about_what_was_said_before_it,
        nobody_is_told_that_the_web_is_off_if_that_cannot_be_saved,
        whoever_reads_that_the_web_is_off_adds_something_private,
        what_was_private_stays_so_through_back_a_restart_and_an_older_file,
        an_addition_from_before_is_not_used_without_a_yes,
    ];

    /// What a question has got to see, and whether it could search.
    fn asked(world: &World) -> Vec<(Vec<String>, Option<bool>)> {
        world.questions().iter().map(|request| (said(request), offered(&request.json()))).collect()
    }

    fn id_of(window: &mut Window) -> String {
        window.send("/status");
        window.shows("Saved on this computer.");
        let text = window.terminal.text();
        text.split("Conversation ").nth(1).unwrap().split('.').next().unwrap().to_owned()
    }

    fn a_conversation_searches_and_says_where_it_has_looked() {
        let world = World::searching(searcher);
        let settings = fs::read(world.home().join("cli/settings.json")).unwrap();
        let mut window = at(&world);
        assert!(window.below().contains("Web live"), "{}", window.below());
        window.send("where is this shown?");
        window.shows("It is shown in §3.");
        window.shows("Searched the web for \"marmalade\" and \"quince\": 2 sources");
        window.shows("Source");
        window.until("the source", |window| {
            let text = window.above();
            text.contains("On marmalade") && text.lines().any(|line| line.trim() == PAPER)
        });
        assert_eq!(asked(&world), [(vec!["where is this shown?".into()], Some(true))]);
        let is_listed = |window: &Window| {
            let text = window.terminal.text();
            [
                "1 search (2 queries), 1 page opened",
                "cited, opened, the abstract page · arXiv:2601.01234v2",
                "Found",
                INDEX,
                "found, not opened",
                "what the provider says about it",
            ]
            .iter()
            .all(|part| text.contains(part))
        };
        window.send("/sources");
        window.until("the sources", is_listed);
        assert!(!window.terminal.text().contains("no title"));
        window.send("/usage");
        // With a price in front of it this can go on in the next line.
        window.until("the usage", |window| {
            let text = window.above().split_whitespace().collect::<Vec<_>>().join(" ");
            text.contains("On the web: 1 search (2 queries), 1 page opened.")
        });
        let id = id_of(&mut window);
        window.leave();
        // Another day it is all still there, and nobody has to be asked for it.
        let mut window = window_of(&world, &["resume", &id], SIZE);
        window.until("a place to write", |window| window.place().is_some() && window.below().contains("Web live"));
        window.send("/sources");
        window.until("the sources", is_listed);
        assert_eq!(world.questions().len(), 1);
        window.send("and since when?");
        window.until("another answer", |window| {
            let text = window.above();
            text.rfind("and since when?").is_some_and(|asked| text[asked..].contains("It is shown in §3."))
        });
        assert_eq!(asked(&world)[1], (vec!["where is this shown?".into(), "and since when?".into()], Some(true)));
        window.leave();
        // Nobody has chosen anything, so nothing is written down.
        assert_eq!(fs::read(world.home().join("cli/settings.json")).unwrap(), settings);
        // It is all on this computer, so it is there for whoever has signed out as well.
        let mut window = window_of(&world, &["resume", &id], SIZE);
        window.until("a place to write", |window| window.place().is_some() && window.below().contains("Web live"));
        window.send("/logout");
        window.until("nobody", |window| window.place().is_some() && window.below().contains("Not connected"));
        window.send("/sources");
        window.until("the sources", |window| {
            let text = window.terminal.text();
            text.contains("2 searches (4 queries), 2 pages opened") && text.contains(INDEX)
        });
        window.leave();
        assert_eq!(world.questions().len(), 2);
    }

    fn what_was_said_without_the_web_needs_a_yes_before_a_search() {
        const ASKS: &str = "Can what was said in this conversation be used for a search?";
        let world = World::new(searcher);
        let mut window = at(&world);
        assert!(!window.below().contains("Web"), "{}", window.below());
        window.send("my unpublished lemma");
        window.shows("You said my unpublished lemma.");
        for (keys, words) in [("No, this", "This one stays off the web."), ("Esc", "This one stays off the web.")] {
            window.send("/web live");
            window.asks(ASKS);
            match keys {
                "Esc" => window.terminal.press(&support::window::escape()),
                option => choose(&mut window, option),
            }
            window.until("the end of it", |window| window.panel().is_none());
            window.shows(words);
            window.until("the state", |window| window.below().contains("Web off"));
        }
        window.send("still private");
        window.shows("You said still private.");
        assert!(asked(&world).iter().all(|(_, search)| search.is_none()));
        let id = id_of(&mut window);
        window.leave();
        // Opening it again says nothing about that either.
        let mut window = window_of(&world, &["resume", &id], SIZE);
        window.until("the state", |window| window.place().is_some() && window.below().contains("Web off"));
        window.send("hello");
        window.shows("Hello from the model.");
        assert_eq!(asked(&world)[2].1, None);
        window.send("/web live");
        window.asks(ASKS);
        choose(&mut window, "Yes, all of this");
        window.until("the state", |window| window.place().is_some() && window.below().contains("Web live"));
        window.send("now look");
        window.shows("It is shown in §3.");
        let (all, search) = asked(&world).pop().unwrap();
        assert_eq!((all.len(), search), (4, Some(true)));
        window.leave();
        let mut window = window_of(&world, &["resume", &id], SIZE);
        window.until("the state", |window| window.place().is_some() && window.below().contains("Web live"));
        window.leave();
    }

    fn a_question_of_its_own_takes_nothing_along() {
        let world = World::new(searcher);
        let mut window = at(&world);
        window.send("my unpublished lemma");
        window.shows("You said my unpublished lemma.");
        window.send("/research where is this shown?");
        window.shows("This is a conversation of its own.");
        window.shows("It is shown in §3.");
        window.until("the way back", |window| window.below().contains("/back"));
        window.send("and since when?");
        window.until("another answer", |window| {
            let text = window.above();
            text.rfind("and since when?").is_some_and(|asked| text[asked..].contains("It is shown in §3."))
        });
        let bodies: Vec<_> = world.questions().iter().map(|request| request.body.clone()).collect();
        assert!(bodies[1..].iter().all(|body| !body.contains("unpublished")), "{bodies:?}");
        assert_eq!(asked(&world)[1], (vec!["where is this shown?".into()], Some(true)));
        assert_eq!(asked(&world)[2].1, Some(true));
        // Another one of these does not lead anywhere else than back to the first.
        window.send("/research where else, in §4?");
        window.until("one more answer", |window| {
            let text = window.above();
            text.rfind("where else, in §4?").is_some_and(|asked| text[asked..].contains("It is shown in §3."))
        });
        window.shows("opens the other one again.");
        assert_eq!(asked(&world)[3], (vec!["where else, in §4?".into()], Some(true)));
        window.send("/back");
        window.shows("Back in the conversation from before.");
        window.shows("lemma resume c");
        window.send("where was I?");
        window.shows("You said where was I?.");
        let (all, search) = asked(&world).pop().unwrap();
        assert_eq!((&all[..], search), (&["my unpublished lemma".to_owned(), "where was I?".into()][..], None));
        window.send("/back");
        window.shows("There is no other conversation to go back to.");
        window.send("/sources");
        window.shows("No sources are saved in this conversation.");
        window.leave();
        // This was only for one conversation.
        assert_eq!(settings::load(&world.home()).web.as_deref(), Some("off"));
    }

    fn turning_it_off_counts_at_once_and_from_then_on() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = World::searching(move |request, reply| {
            if request.path == "/v1/responses" && said(request).last().is_some_and(|text| text == "hold") {
                waiting.hold();
            }
            searcher(request, reply);
        });
        let mut window = at(&world);
        window.send("hold");
        gate.reached(1);
        window.send("private from here on");
        window.send("/web");
        window.shows("/web off counts at once.");
        window.write("/research another thing");
        window.terminal.press(&support::window::enter());
        window.shows("This was not sent, because it needs a conversation of its own.");
        window.until("the words", |window| window.written() == "/research another thing");
        window.terminal.press(&support::terminal::key(85, '\x15', true));
        window.send("/web off");
        window.shows("Web off. The request on its way can still have searched.");
        assert_eq!(settings::load(&world.home()).web.as_deref(), Some("off"));
        gate.open();
        window.shows("You said private from here on.");
        assert_eq!(asked(&world).iter().map(|(_, search)| *search).collect::<Vec<_>>(), [Some(true), None]);
        window.send("/web live");
        window.asks("Can what was said in this conversation be used for a search?");
        window.terminal.press(&support::window::escape());
        window.until("the end of it", |window| window.panel().is_none());
        window.leave();
    }

    /// Nothing else is asked after that, so nothing but the words themselves could say so.
    fn what_an_answer_says_after_the_web_is_off_needs_a_yes_as_well() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = World::searching(move |request, reply| {
            if request.path == "/v1/responses" {
                waiting.hold();
            }
            searcher(request, reply);
        });
        let mut window = at(&world);
        window.send("where is this shown?");
        gate.reached(1);
        window.send("/web off");
        window.shows("Web off. The request on its way can still have searched.");
        gate.open();
        window.shows("It is shown in §3.");
        window.until("the end", |window| window.place().is_some() && !window.below().contains("Esc"));
        window.send("/web live");
        window.asks("Can what was said in this conversation be used for a search?");
        window.terminal.press(&support::window::escape());
        window.until("the end of it", |window| window.panel().is_none());
        window.leave();
        assert_eq!(world.questions().len(), 1);
    }

    fn turning_it_off_counts_for_the_other_conversation_as_well() {
        let world = World::new(searcher);
        let mut window = at(&world);
        for question in ["where is this shown?", "and what else?"] {
            window.send(&format!("/research {question}"));
            window.until("an answer", |window| {
                let text = window.above();
                text.rfind(question).is_some_and(|asked| text[asked..].contains("It is shown in §3."))
            });
        }
        assert!(window.below().contains("Web live"), "{}", window.below());
        window.send("/web off");
        window.shows("Nothing from here on gets into a search.");
        window.send("/back");
        window.shows("Back in the conversation from before.");
        assert!(!window.below().contains("Web live"), "{}", window.below());
        window.send("this is private");
        window.shows("You said this is private.");
        assert_eq!(asked(&world).pop().unwrap().1, None);
        window.leave();
    }

    fn a_model_without_a_search_is_asked_for_one_once() {
        let world = World::searching(searcher);
        let mut window = at(&world);
        window.send("turned down");
        window.shows("From here on there is no search with this model. Ask again to go on without it.");
        window.until("the state", |window| window.below().contains("Web off"));
        window.send("turned down");
        window.shows("You said turned down.");
        window.send("/web live");
        window.shows("This model or account has no web search that Lemma can use.");
        // The text comes back to where it was written.
        window.write("/research something");
        window.terminal.press(&support::window::enter());
        window.shows("This was not sent.");
        assert_eq!(asked(&world).iter().map(|(_, search)| *search).collect::<Vec<_>>(), [Some(true), None]);
        window.interrupt();
        window.leave();
    }

    fn a_limit_in_dollars_comes_before_a_search() {
        let world = World::searching(searcher);
        world.choose("api_key", |_| {});
        let mut desk = Desk::at(&world);
        let opening = desk.ready();
        assert!(opening.contains("Web live"), "{opening}");
        let on = desk.enter("/persist");
        dialogs::holds(&on, &["Web off for it.", "Nobody can say what a search costs at most", "Web off"]);
        let off = desk.enter("/persist off");
        assert!(off.contains("Web live"), "{off}");
        let menu = desk.enter("/web");
        dialogs::holds(
            &menu,
            &["May the model look things up on the web?", "each search has a price of its own", "Cached"],
        );
        dialogs::holds(
            &desk.enter("2"),
            &["Web cached: the model can search what the provider has kept", "Web cached"],
        );
        dialogs::holds(&desk.enter("where is this shown?"), &["Source", "On marmalade", PAPER]);
        assert_eq!(asked(&world), [(vec!["where is this shown?".into()], Some(false))]);
        assert_eq!(settings::load(&world.home()).web.as_deref(), Some("cached"));
        dialogs::holds(&desk.enter("/web everything"), &["Type /web live, /web cached or /web off."]);
        desk.leave();
    }

    /// Whether a request that could search has had these words in it, wherever they stand.
    fn has_leaked(world: &World, words: &str) -> bool {
        world.questions().iter().any(|request| offered(&request.json()).is_some() && request.body.contains(words))
    }

    fn what_is_said_while_a_limit_keeps_the_web_away_needs_a_yes_as_well() {
        for turns_on in [false, true] {
            let world = World::searching(searcher);
            world.choose("api_key", |_| {});
            let mut desk = Desk::at(&world);
            desk.ready();
            let on = desk.enter("/persist");
            assert!(on.contains("Web off for it."), "{on}");
            dialogs::holds(&desk.enter("MARKER unpublished"), &["You said MARKER unpublished."]);
            if turns_on {
                dialogs::holds(
                    &desk.enter("/web live"),
                    &["Can what was said in this conversation be used for a search?"],
                );
                desk.enter("");
            }
            desk.enter("where is this shown?");
            assert_eq!(asked(&world).last().unwrap().1, None);
            assert!(!has_leaked(&world, "MARKER"));
            // A question of its own can still look around, and takes nothing along.
            desk.enter("/research where is this shown?");
            assert_eq!(asked(&world).last().unwrap(), &(vec!["where is this shown?".into()], Some(true)));
            assert!(!has_leaked(&world, "MARKER"));
            desk.leave();
        }
    }

    /// Somebody pays with a key, and "hold" gets its answer once the gate opens.
    fn holding() -> (World, Arc<Gate>) {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = World::searching(move |request, reply| {
            if request.path == "/v1/responses" && said(request).last().is_some_and(|text| text == "hold") {
                waiting.hold();
            }
            searcher(request, reply);
        });
        world.choose("api_key", |_| {});
        (world, gate)
    }

    fn what_is_added_once_persist_has_taken_the_web_away_stays_private() {
        let (world, gate) = holding();
        let mut window = at(&world);
        window.send("hold");
        gate.reached(1);
        window.send("/persist");
        window.shows("Web off for it.");
        window.send("/now MARKER unpublished");
        window.shows("Added to this question.");
        gate.open();
        window.shows("You said MARKER unpublished.");
        window.until("the end", |window| window.place().is_some() && window.below().contains("Web off"));
        let before = world.questions().len();
        window.send("where is this shown?");
        window.until("the next question", |_| world.questions().len() > before);
        window.leave();
        assert_eq!(asked(&world)[before].1, None);
        assert!(!has_leaked(&world, "MARKER"));
    }

    fn what_is_added_stays_private_if_the_window_closes_before_the_answer_ends() {
        for (command, shown) in [("/persist", "Web off for it."), ("/web off", "Web off.")] {
            let (world, gate) = holding();
            let mut window = at(&world);
            window.send("hold");
            gate.reached(1);
            window.send(command);
            window.shows(shown);
            window.send("/now MARKER unpublished");
            window.shows("Added to this question.");
            window.terminal.close();
            drop(window);
            gate.open();
            let db = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
            let id: String = db.query_row("SELECT id FROM conversation", [], |row| row.get(0)).unwrap();
            // Somebody has it on in another window.
            settings::update(&world.home(), |all| all.web = Some("live".into())).unwrap();
            let mut window = window_of(&world, &["resume", &id], SIZE);
            window.until("the state", |window| window.place().is_some() && window.below().contains("Web off"));
            let before = world.questions().len();
            window.send("where is this shown?");
            window.until("the next question", |_| world.questions().len() > before);
            window.leave();
            assert_eq!(asked(&world)[before].1, None, "{command}");
            assert!(!has_leaked(&world, "MARKER"), "{command}");
        }
    }

    fn a_question_that_waits_gets_a_limit_and_loses_the_web() {
        let (world, gate) = holding();
        let mut window = at(&world);
        window.send("/limits $off");
        window.shows("Persist may use up to");
        window.send("/persist");
        window.shows("Persist on for your next question");
        window.send("hold");
        gate.reached(1);
        window.send("/pause");
        window.shows("Pausing.");
        gate.open();
        window.until("the pause", |window| window.place().is_some() && !window.below().contains("Esc"));
        window.send("/limits default");
        window.shows("$");
        window.send("/persist");
        window.shows("Persist on for the question that is paused");
        window.shows("Nobody can say what a search costs at most");
        // Nothing has been sent since, so only what is saved can say that this is private.
        window.send("/now MARKER unpublished");
        window.shows("Added to this question.");
        window.send("/stop");
        window.until("the state", |window| window.place().is_some() && window.below().contains("Web off"));
        let before = world.questions().len();
        window.send("where is this shown?");
        window.until("the next question", |_| world.questions().len() > before);
        window.leave();
        assert_eq!(asked(&world)[before].1, None);
        assert!(!has_leaked(&world, "MARKER"));
    }

    fn whoever_reads_that_the_web_is_off_adds_something_private() {
        let (world, gate) = holding();
        let mut window = at(&world);
        window.send("/limits $off 1");
        window.shows("Persist may use up to");
        window.send("/persist");
        window.shows("Persist on for your next question");
        window.send("hold");
        gate.reached(1);
        gate.open();
        window.shows("/resume");
        window.until("the pause", |window| window.place().is_some() && !window.below().contains("Esc"));
        window.send("/persist");
        window.shows("question gets it instead.");
        window.send("/limits default");
        window.until("the state", |window| window.below().contains("Web off"));
        window.send("/now MARKER unpublished");
        window.shows("Added to this question.");
        let before = world.questions().len();
        window.send("/resume 4");
        window.until("the next request", |_| world.questions().len() > before);
        window.until("the end", |window| window.place().is_some() && !window.below().contains("Esc"));
        window.leave();
        assert!(!has_leaked(&world, "MARKER"));
    }

    fn nobody_is_told_that_the_web_is_off_if_that_cannot_be_saved() {
        let (world, gate) = holding();
        let mut window = at(&world);
        window.send("hold");
        gate.reached(1);
        let db = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
        let refuses =
            "CREATE TRIGGER refuses BEFORE UPDATE OF sealed ON conversation BEGIN SELECT RAISE(ABORT, 'no'); END";
        db.execute_batch(refuses).unwrap();
        window.send("/web off");
        window.shows("Lemma cannot save conversations in its folder.");
        assert!(!window.terminal.text().contains("Web off. The request"), "{}", window.terminal.text());
        db.execute_batch("DROP TRIGGER refuses").unwrap();
        gate.open();
        window.shows("It is shown in §3.");
        window.leave();
    }

    fn a_limit_asks_nothing_about_what_was_said_before_it() {
        let world = World::searching(searcher);
        world.choose("api_key", |_| {});
        let mut desk = Desk::at(&world);
        desk.ready();
        desk.enter("where is this shown?");
        desk.enter("/persist");
        let live = desk.enter("/web live");
        assert!(!live.contains("Can what was said") && live.contains("Web off for the next question."), "{live}");
        assert!(desk.enter("/persist off").contains("Web live"));
        desk.enter("and since when?");
        assert_eq!(asked(&world).last().unwrap().1, Some(true));
        desk.leave();
    }

    fn what_was_private_stays_so_through_back_a_restart_and_an_older_file() {
        let world = World::searching(searcher);
        let mut window = at(&world);
        window.send("/web off");
        window.shows("Nothing from here on gets into a search.");
        window.send("MARKER unpublished");
        window.shows("You said MARKER unpublished.");
        let id = id_of(&mut window);
        window.send("/research where is this shown?");
        window.shows("It is shown in §3.");
        window.send("/web live");
        window.until("the web", |window| window.place().is_some() && window.below().contains("Web live"));
        window.send("/back");
        window.shows("Back in the conversation from before.");
        window.until("the state", |window| window.below().contains("Web off"));
        window.send("still private");
        window.shows("You said still private.");
        window.leave();
        // The file as an earlier version has left it does not say what was private, so all of it is.
        let steps =
            "DROP TRIGGER unsearched; ALTER TABLE dispatch DROP COLUMN web; ALTER TABLE dispatch DROP COLUMN looked;
            ALTER TABLE conversation DROP COLUMN sealed; PRAGMA user_version = 5";
        let folder = world.home().join("cli");
        for way in ["again", "older", "restored"] {
            match way {
                "older" => {
                    let db = rusqlite::Connection::open(folder.join("conversations.db")).unwrap();
                    db.execute_batch(steps).unwrap();
                }
                "restored" => {
                    for name in ["conversations.db-wal", "conversations.db-shm"] {
                        let _ = fs::remove_file(folder.join(name));
                    }
                    fs::copy(folder.join("conversations.v5.db"), folder.join("conversations.db")).unwrap();
                }
                _ => {}
            }
            let mut window = window_of(&world, &["resume", &id], SIZE);
            window.until("the state", |window| window.place().is_some() && window.below().contains("Web off"));
            window.send(way);
            window.shows(&format!("You said {way}."));
            window.leave();
            assert_eq!(asked(&world).last().unwrap().1, None, "{way}");
        }
        assert!(!has_leaked(&world, "MARKER"));
        assert!(asked(&world).iter().any(|(_, search)| *search == Some(true)));
    }

    fn an_addition_from_before_is_not_used_without_a_yes() {
        let gate = Gate::new();
        let waiting = gate.clone();
        let world = World::searching(move |request, reply| {
            if request.path == "/v1/responses" && said(request).last().is_some_and(|text| text == "break off") {
                waiting.hold();
                reply.stream();
                return reply.hang_up();
            }
            searcher(request, reply);
        });
        let mut window = at(&world);
        window.send("break off");
        gate.reached(1);
        window.send("/pause");
        window.send("/web off");
        window.shows("Web off.");
        gate.open();
        window.terminal.listen(Duration::from_millis(300));
        window.until("the end", |window| window.place().is_some() && !window.below().contains("Esc"));
        window.write("this is private");
        window.terminal.press(&support::window::send_now());
        window.terminal.listen(Duration::from_millis(300));
        window.send("/web live");
        window.asks("Can what was said in this conversation be used for a search?");
        window.terminal.press(&support::window::escape());
        window.until("the end of it", |window| window.panel().is_none());
        window.leave();
        assert!(asked(&world)[1..].iter().all(|(_, search)| search.is_none()));
    }
}
