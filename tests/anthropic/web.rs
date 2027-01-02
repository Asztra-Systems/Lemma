//! Searching and reading at Anthropic. Every answer here is made up from its documentation.

use lemma::engine::{Checked, Checker, Tool, WEB_OFF, WEB_ON};
use lemma::price::{Rates, Tariff};
use lemma::web::{Counts, Research, Stage, What};

use super::*;

fn live() -> Control {
    let control = plain();
    control.set_web(Web::Live);
    control
}

fn search(index: usize, id: &str, query: &str) -> Vec<Value> {
    let (half, rest) = query.split_at(query.len() / 2);
    vec![
        begin(
            index,
            json!({"type": "server_tool_use", "id": id, "name": "web_search", "input": {}, "caller": {"type": "direct"}}),
        ),
        delta(index, json!({"type": "input_json_delta", "partial_json": format!("{{\"query\": \"{half}")})),
        delta(index, json!({"type": "input_json_delta", "partial_json": format!("{rest}\"}}")})),
        end(index),
    ]
}

fn fetch(index: usize, id: &str, url: &str) -> Vec<Value> {
    let input = json!({"url": url});
    vec![begin(index, json!({"type": "server_tool_use", "id": id, "name": "web_fetch", "input": input})), end(index)]
}

fn found(index: usize, id: &str, urls: &[&str]) -> Vec<Value> {
    let place = |url: &&str| json!({"type": "web_search_result", "url": url, "title": "A page", "encrypted_content": "PRIVATE+/=", "page_age": null});
    let content: Vec<_> = urls.iter().map(place).collect();
    vec![begin(index, json!({"type": "web_search_tool_result", "tool_use_id": id, "content": content})), end(index)]
}

fn failed(index: usize, kind: &str, id: &str, code: &str) -> Vec<Value> {
    let content = json!({"type": format!("{kind}_tool_result_error"), "error_code": code});
    vec![
        begin(index, json!({"type": format!("{kind}_tool_result"), "tool_use_id": id, "content": content})),
        end(index),
    ]
}

/// A paper as a PDF of so many bytes.
fn paper(index: usize, id: &str, url: &str, bytes: usize) -> Vec<Value> {
    let source = json!({"type": "base64", "media_type": "application/pdf", "data": "J".repeat(bytes)});
    let content = json!({"type": "web_fetch_result", "url": url, "retrieved_at": "2026-12-28T10:30:02Z",
        "content": {"type": "document", "source": source, "citations": {"enabled": true}}});
    vec![begin(index, json!({"type": "web_fetch_tool_result", "tool_use_id": id, "content": content})), end(index)]
}

fn cited(index: usize, words: &str, citations: &[Value]) -> Vec<Value> {
    let mut events = vec![begin(index, json!({"type": "text", "text": "", "citations": []}))];
    events.extend(
        citations.iter().map(|citation| delta(index, json!({"type": "citations_delta", "citation": citation}))),
    );
    events.push(delta(index, json!({"type": "text_delta", "text": words})));
    events.push(end(index));
    events
}

fn plainly(index: usize, words: &str) -> Vec<Value> {
    vec![begin(index, json!({"type": "text", "text": words})), end(index)]
}

/// The blocks as they were complete.
fn messages(received: &Received) -> Vec<Value> {
    received.json()["messages"].as_array().unwrap().clone()
}

#[test]
fn a_request_offers_both_tools_and_no_programs_and_otherwise_stays_as_it_was() {
    let server = answering(|_| whole(said("Hi."), "end_turn"));
    let (mut provider, mut conversation) = (provider(&server), Conversation::default());
    ask(&mut provider, &mut conversation, &live());
    ask(&mut provider, &mut Conversation::default(), &plain());
    let requests: Vec<_> = server.received().iter().map(Received::json).collect();
    assert_eq!(
        requests[0]["tools"],
        json!([{"type": "web_search_20250305", "name": "web_search", "max_uses": 10},
            {"type": "web_fetch_20250910", "name": "web_fetch", "max_uses": 10, "citations": {"enabled": true},
                "max_content_tokens": 100_000}])
    );
    assert_eq!(requests[0]["messages"][0]["content"][1]["text"], WEB_ON);
    let mut other = requests[0].clone();
    other.as_object_mut().unwrap().remove("tools");
    other["messages"][0]["content"].as_array_mut().unwrap().remove(1);
    assert_eq!(other, requests[1]);
}

#[test]
fn only_live_is_possible_and_only_if_the_list_does_not_deny_it() {
    let server = sending(Vec::new());
    let mut provider = provider(&server);
    for (listed, can) in [(None, true), (Some(true), true), (Some(false), false)] {
        provider.traits.web = listed;
        assert_eq!([Web::Live, Web::Cached, Web::Off].map(|web| provider.searches(web)), [can, false, false]);
    }
}

#[test]
fn a_search_a_page_and_what_is_cited_all_arrive_and_go_back_as_they_came() {
    let (page, pdf) = ("https://example.org/a", "https://arxiv.org/pdf/2501.01234");
    let place = json!({"type": "web_search_result_location", "url": page, "title": "A page", "encrypted_index": "Eo8=",
        "cited_text": "∀x"});
    let sheet = json!({"type": "page_location", "document_index": 0, "document_title": null, "start_page_number": 31,
        "end_page_number": 32, "cited_text": "Theorem 7"});
    let blocks = [
        plainly(0, "Let me look."),
        search(1, "srvtoolu_1", "Erdős"),
        found(2, "srvtoolu_1", &[page, pdf]),
        fetch(3, "srvtoolu_2", pdf),
        paper(4, "srvtoolu_2", pdf, 100),
        fetch(5, "srvtoolu_3", "https://example.org/gone"),
        failed(6, "web_fetch", "srvtoolu_3", "url_not_accessible"),
        plainly(7, "By "),
        cited(8, "Theorem 7", &[place.clone(), sheet.clone()]),
        plainly(9, " it holds."),
    ]
    .concat();
    let mut first = whole(blocks, "end_turn");
    let usage = json!({"input_tokens": 30_000, "output_tokens": 50, "server_tool_use": {"web_search_requests": 1, "web_fetch_requests": 2}});
    let at = first.len() - 2;
    first[at]["usage"] = usage;
    let server = answering(move |number| if number == 1 { first.clone() } else { whole(said("Yes."), "end_turn") });
    let (mut shown, mut steps, mut settled) = (String::new(), Vec::new(), None);
    let rates = Rates::new(0, 0, 0, 0);
    let tariff = Some(Tariff { usual: rates, long: None, regional: 100, search: 7 });
    let (mut provider, mut conversation) = (Anthropic { tariff, ..provider(&server) }, Conversation::default());
    let control = live();
    let job = Job { provider: &mut provider, checker: None, control: &control, journal: None };
    let outcome = run(&mut conversation, "Hello".into(), job, &mut |event| match event {
        Event::Text(text) => shown += text,
        Event::Web(act) => steps.push((act.what, act.stage, act.words())),
        Event::Settled(ended, _) => settled = Some((ended.looked, ended.cost)),
        _ => {}
    });
    assert_eq!((outcome.reason, outcome.requests), (Reason::Answered, 1), "{outcome:?}");
    assert_eq!((&*shown, &*outcome.answer), ("Let me look.\n\nBy Theorem 7 it holds.", &*shown));
    let words: Vec<_> = steps.iter().map(|(.., words)| words.as_deref().unwrap_or("-")).collect();
    let expected = [
        "-",
        "Searched the web for \"Erdős\": 2 sources",
        "-",
        "Opened https://arxiv.org/pdf/2501.01234",
        "-",
        "Could not open https://example.org/gone",
    ];
    assert_eq!(words, expected);
    assert_eq!((steps[0].0, steps[0].1, steps[2].0), (What::Search, Stage::Begun, What::Open));
    let looked = Counts { searches: 1, queries: 1, pages: 2, failed: 1, paid: Some(1), ..Counts::default() };
    assert_eq!(settled, Some((looked, Some(7))));

    ask(&mut provider, &mut conversation, &live());
    let second = &server.received()[1];
    let content = messages(second)[1]["content"].as_array().unwrap().clone();
    let kinds: Vec<_> = content.iter().map(|block| block["type"].as_str().unwrap()).collect();
    let (call, page_result) = ("server_tool_use", "web_fetch_tool_result");
    assert_eq!(
        kinds,
        ["text", call, "web_search_tool_result", call, page_result, call, page_result, "text", "text", "text"]
    );
    assert_eq!(
        content[1],
        json!({"type": call, "id": "srvtoolu_1", "name": "web_search", "input": {"query": "Erdős"}, "caller": {"type": "direct"}})
    );
    assert_eq!(content[2]["content"][0]["encrypted_content"], "PRIVATE+/=");
    assert_eq!(content[8], json!({"type": "text", "text": "Theorem 7", "citations": [place, sheet]}));
    // The advice is still there, so nobody repeats it.
    assert_eq!(second.body.matches("Lemma note").count(), 1);

    let research = Research::of((1..).zip(&conversation.items));
    let cited: Vec<_> = research
        .cited(0, 9)
        .map(|(source, form)| (&*form.url, source.citations[0].pages, source.standing(form)))
        .collect();
    assert_eq!(
        cited,
        [(page, None, "cited, not opened".into()), (pdf, Some((31, 31)), "cited, opened, the paper itself".into())]
    );
}

#[test]
fn a_document_counts_for_what_the_provider_has_counted() {
    let pdf = "https://arxiv.org/pdf/2501.01234";
    let weigh = |ends_unread: bool, bytes: usize| {
        let mut blocks =
            [search(0, "s1", "x"), found(1, "s1", &[pdf]), fetch(2, "s2", pdf), paper(3, "s2", pdf, bytes)].concat();
        if !ends_unread {
            blocks.extend(plainly(4, "It is Theorem 7."));
        }
        let mut events = whole(blocks, if ends_unread { "pause_turn" } else { "end_turn" });
        let at = events.len() - 2;
        events[at]["usage"] = json!({"input_tokens": 120_000, "output_tokens": 40});
        let server =
            answering(move |number| if number == 1 { events.clone() } else { whole(said("Yes."), "end_turn") });
        let mut conversation = Conversation::default();
        ask(&mut provider(&server), &mut conversation, &live());
        (conversation.frame.tokens, server.received().len(), conversation.frame.window)
    };
    // Read, it is as long as the provider says, however many bytes it has.
    assert_eq!(weigh(false, 2_000_000), (120_040, 1, 0));
    // Nobody knows how long it is as long as nobody has read it, so a new window begins without it if it could be too much.
    let (_, requests, window) = weigh(true, 2_000_000);
    assert!(requests == 2 && window > 0, "{requests} {window}");
    // Longer than usual is no reason to throw away what was just opened.
    let (_, requests, window) = weigh(true, 400_000);
    assert_eq!((requests, window), (2, 0));
}

/// Something local that can be asked for next to a search.
struct Local;

impl Checker for Local {
    fn tool(&self) -> Tool {
        Tool { name: "f", about: "Does something.", schema: r#"{"type":"object"}"# }
    }

    fn check(&self, _: &str) -> Checked {
        Checked {
            accepted: false,
            evidence: None,
            summary: String::new(),
            output: "no".into(),
            failed: false,
            is_known: false,
        }
    }
}

fn mixed(number: u32) -> Vec<Value> {
    match number {
        1 => whole([search(0, "s1", "x"), call(1, "c1", &["{}"])].concat(), "tool_use"),
        2 => whole([found(0, "s1", &["https://example.org/a"]), plainly(1, "It holds.")].concat(), "end_turn"),
        _ => whole(said("Yes."), "end_turn"),
    }
}

#[test]
fn a_search_that_waits_for_a_call_of_ours_is_made_after_it() {
    let server = answering(mixed);
    let (mut provider, mut conversation, control) = (provider(&server), Conversation::default(), live());
    let mut steps = Vec::new();
    let job = Job { provider: &mut provider, checker: Some(&Local), control: &control, journal: None };
    let outcome = run(&mut conversation, "Hello".into(), job, &mut |event| {
        if let Event::Web(act) = event {
            steps.push(act.stage);
        }
    });
    assert_eq!((outcome.reason, &*outcome.answer), (Reason::Unverified, "It holds."), "{outcome:?}");
    assert_eq!(steps, [Stage::Begun, Stage::Done]);
    let second = messages(&server.received()[1]);
    assert_eq!(second[1]["content"][0]["type"], "server_tool_use");
    assert_eq!(second[2]["content"], json!([{"type": "tool_result", "tool_use_id": "c1", "content": "no"}]));
    // Afterwards the call and what came of it stay where they are, and the search is still known.
    ask(&mut provider, &mut conversation, &live());
    let third = messages(&server.received()[2]);
    assert_eq!(third[..3], second[..]);
    assert_eq!(third[3]["content"][0]["type"], "web_search_tool_result");
    let research = Research::of((1..).zip(&conversation.items));
    assert_eq!((research.queries, research.counts.searches, research.sources.len()), (vec!["x".to_owned()], 1, 1));
}

#[test]
fn a_search_that_waits_next_to_a_note_is_no_answer() {
    let note = |index| {
        let input = json!({"text": "Look at marmalade."});
        vec![begin(index, json!({"type": "tool_use", "id": "c1", "name": "note", "input": input})), end(index)]
    };
    let report = |index| {
        let input = json!({"status": "candidate", "addressed": []});
        vec![begin(index, json!({"type": "tool_use", "id": "c2", "name": "report", "input": input})), end(index)]
    };
    let server = answering(move |number| match number {
        1 => whole([plainly(0, "Let me look that up."), search(1, "s1", "x"), note(2)].concat(), "tool_use"),
        _ => {
            let answer = plainly(1, "It holds, because marmalade is made of quinces.");
            whole([found(0, "s1", &["https://example.org/a"]), answer, report(2)].concat(), "tool_use")
        }
    });
    let control = Control::new(true, Limits { cost: None, ..Limits::standard(true) });
    control.set_web(Web::Live);
    let mut conversation = Conversation::default();
    let (outcome, _) = ask(&mut provider(&server), &mut conversation, &control);
    assert_eq!((outcome.requests, outcome.attempts), (2, 1), "{outcome:?}");
    assert_eq!(&*outcome.answer, "It holds, because marmalade is made of quinces.");
    let second = messages(&server.received()[1]);
    let [asked, results] = &second[second.len() - 2..] else { panic!("{second:?}") };
    assert!(asked["content"].as_array().unwrap().iter().any(|block| block["id"] == "s1"));
    // Anthropic only makes the search if nothing but results follows.
    assert!(results["content"].as_array().unwrap().iter().all(|block| block["type"] == "tool_result"), "{results}");
}

fn report(index: usize, status: &str) -> Vec<Value> {
    let input = json!({"status": status, "addressed": []});
    vec![begin(index, json!({"type": "tool_use", "id": "r1", "name": "report", "input": input})), end(index)]
}

fn persistent() -> Control {
    let control = Control::new(true, Limits { cost: None, ..Limits::standard(true) });
    control.set_web(Web::Live);
    control
}

#[test]
fn a_remark_before_a_search_is_not_the_answer_that_a_report_is_about() {
    let page = "https://example.org/a";
    let looked = move || [plainly(0, "Let me look that up."), search(1, "s1", "x"), found(2, "s1", &[page])].concat();
    let server = answering(move |number| match number {
        1 => whole([looked(), report(3, "complete")].concat(), "tool_use"),
        _ => whole(said("It is Theorem 7."), "end_turn"),
    });
    let mut conversation = Conversation::default();
    let (outcome, _) = ask(&mut provider(&server), &mut conversation, &persistent());
    assert_eq!((outcome.requests, &*outcome.answer), (2, "It is Theorem 7."), "{outcome:?}");
    // Nothing of it is gone all the same.
    assert!(server.received()[1].body.contains("Let me look that up."));
}

#[test]
fn many_remarks_between_searches_are_no_answer_either() {
    let page = "https://example.org/a";
    let steps = move || -> Vec<Value> {
        let step = |index: usize| {
            let id = format!("s{index}");
            let remark = plainly(3 * index, "This page only cites it, so now I look for the paper that it comes from.");
            [remark, search(3 * index + 1, &id, "x"), found(3 * index + 2, &id, &[page])].concat()
        };
        (0..7).flat_map(step).collect()
    };
    let server = answering(move |number| match number {
        1 => whole([steps(), report(21, "complete")].concat(), "tool_use"),
        _ => whole(said("It is Theorem 7."), "end_turn"),
    });
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &persistent());
    assert_eq!((outcome.requests, &*outcome.answer), (2, "It is Theorem 7."), "{outcome:?}");
}

#[test]
fn a_whole_answer_stays_one_if_a_last_search_follows_it() {
    let whole_answer = "It holds for every n. ".repeat(20);
    let looked =
        |text: &str| [plainly(0, text), search(1, "s1", "x"), found(2, "s1", &["https://example.org/a"])].concat();
    let reply = looked(&whole_answer);
    let server = answering(move |_| whole([reply.clone(), report(3, "complete")].concat(), "tool_use"));
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &persistent());
    assert_eq!((outcome.reason, outcome.requests, &*outcome.answer), (Reason::Answered, 1, &*whole_answer));
}

#[test]
fn an_answer_with_its_citations_and_a_report_need_one_request() {
    let page = "https://example.org/a";
    let place = json!({"type": "web_search_result_location", "url": page, "title": "A page", "encrypted_index": "Eo8=",
        "cited_text": "∀x"});
    let answer = move || {
        [search(0, "s1", "x"), found(1, "s1", &[page]), cited(2, "∀x: $x \\le 7$", std::slice::from_ref(&place))]
            .concat()
    };
    for (status, reason) in
        [("complete", Reason::Answered), ("candidate", Reason::Unverified), ("partial", Reason::Partial)]
    {
        let answer = answer.clone();
        let server = answering(move |_| whole([answer(), report(3, status)].concat(), "tool_use"));
        let mut conversation = Conversation::default();
        let (outcome, _) = ask(&mut provider(&server), &mut conversation, &persistent());
        assert_eq!((outcome.reason, outcome.requests, &*outcome.answer), (reason, 1, "∀x: $x \\le 7$"), "{outcome:?}");
        let research = Research::of((1..).zip(&conversation.items));
        assert_eq!(research.cited(0, 99).map(|(_, form)| &*form.url).collect::<Vec<_>>(), [page]);
    }
}

fn thought(index: usize, signature: &str) -> Vec<Value> {
    vec![begin(index, json!({"type": "thinking", "thinking": "", "signature": signature})), end(index)]
}

/// The kinds of blocks in a message, with what signs a thought.
fn kinds(message: &Value) -> Vec<&str> {
    let blocks = message["content"].as_array().unwrap().iter();
    blocks.map(|block| block["signature"].as_str().or(block["type"].as_str()).unwrap()).collect()
}

#[test]
fn a_thought_only_goes_back_together_with_everything_before_it() {
    let page = "https://example.org/a";
    // A text with nothing in it cannot go back.
    let server = answering(move |number| match number {
        1 => {
            let steps = [search(1, "s1", "x"), found(2, "s1", &[page]), plainly(3, "\n\n")].concat();
            whole([thought(0, "first"), steps, thought(4, "second"), plainly(5, "It holds.")].concat(), "end_turn")
        }
        _ => whole(said("Yes."), "end_turn"),
    });
    let (mut provider_, mut conversation) = (provider(&server), Conversation::default());
    ask(&mut provider_, &mut conversation, &live());
    ask(&mut provider_, &mut conversation, &live());
    let second = messages(&server.received()[1]);
    assert_eq!(kinds(&second[1]), ["first", "server_tool_use", "web_search_tool_result", "text"]);

    // Neither can a search that nobody makes any more.
    let server = answering(|number| match number {
        1 => {
            let steps = [search(1, "s1", "x"), thought(2, "second"), call(3, "c1", &["{}"])].concat();
            whole([thought(0, "first"), steps].concat(), "tool_use")
        }
        _ => whole(said("Yes."), "end_turn"),
    });
    let (mut provider_, control) = (provider(&server), live());
    let job = Job { provider: &mut provider_, checker: Some(&Local), control: &control, journal: None };
    run(&mut Conversation::default(), "Hello".into(), job, &mut |event| {
        if let Event::Check { .. } = event {
            assert!(control.amend("And for n = 2?"));
        }
    });
    assert_eq!(kinds(&messages(&server.received()[1])[1]), ["first", "tool_use"]);
}

#[test]
fn a_page_takes_no_more_than_its_share_of_what_a_model_can_read() {
    let server = answering(|_| whole(said("Hi."), "end_turn"));
    for (number, (context, most)) in
        [(200_000, 20_000), (1_000_000, 100_000), (2_000_000, 100_000)].into_iter().enumerate()
    {
        let mut provider = provider(&server);
        provider.traits.context = Some(context);
        ask(&mut provider, &mut Conversation::default(), &live());
        assert_eq!(server.received()[number].json()["tools"][1]["max_content_tokens"], most);
    }
}

#[test]
fn a_search_that_nobody_will_make_any_more_does_not_go_back() {
    // Somebody adds something, or takes back the permission, while the search still waits.
    for withdraws in [false, true] {
        let server = answering(|number| if number == 2 { whole(said("It holds."), "end_turn") } else { mixed(number) });
        let (mut provider, mut conversation, control) = (provider(&server), Conversation::default(), live());
        let job = Job { provider: &mut provider, checker: Some(&Local), control: &control, journal: None };
        let outcome = run(&mut conversation, "Hello".into(), job, &mut |event| {
            if let Event::Check { .. } = event {
                if withdraws { control.set_web(Web::Off) } else { assert!(control.amend("And for n = 2?")) }
            }
        });
        assert!(!outcome.answer.is_empty(), "{outcome:?}");
        let second = &server.received()[1];
        assert!(!second.body.contains("server_tool_use"));
        assert_eq!(messages(second)[1]["content"][0]["type"], "tool_use");
        assert_eq!(
            (second.body.contains(WEB_OFF), second.json()["tools"].as_array().unwrap().len()),
            (withdraws, if withdraws { 1 } else { 3 })
        );
        // And it does not come back later, because that would change what the model has thought about since.
        ask(&mut provider, &mut conversation, &live());
        let third = &server.received()[2];
        assert_eq!(messages(third)[..3], messages(second)[..]);
    }
}

#[test]
fn a_pause_goes_on_with_the_same_tools_or_with_a_word_that_they_are_gone() {
    for withdraws in [false, true] {
        let server = answering(move |number| {
            let first = [search(0, "s1", "x"), found(1, "s1", &["https://example.org/a"]), search(2, "s2", "y")];
            match (number, withdraws) {
                (1, _) => whole(first.concat(), "pause_turn"),
                (_, true) => whole(said("It may hold."), "end_turn"),
                (_, false) => whole([found(0, "s2", &[]), plainly(1, "It holds.")].concat(), "end_turn"),
            }
        });
        let (mut provider, mut conversation, control) = (provider(&server), Conversation::default(), live());
        let job = Job { provider: &mut provider, checker: None, control: &control, journal: None };
        let outcome = run(&mut conversation, "Hello".into(), job, &mut |event| {
            if withdraws && matches!(event, Event::Settled(..)) {
                control.set_web(Web::Off);
            }
        });
        let second = &server.received()[1];
        let last = messages(second).pop().unwrap();
        if withdraws {
            assert_eq!(last, json!({"role": "user", "content": [{"type": "text", "text": WEB_OFF}]}));
            assert!(second.json().get("tools").is_none() && !second.body.contains("\"s2\""));
            assert_eq!((outcome.reason, &*outcome.answer), (Reason::Answered, "It may hold."), "{outcome:?}");
        } else {
            assert_eq!((last["role"].as_str(), last["content"][2]["id"].as_str()), (Some("assistant"), Some("s2")));
            assert_eq!(second.json()["tools"], server.received()[0].json()["tools"]);
            assert_eq!((outcome.reason, &*outcome.answer), (Reason::Answered, "It holds."), "{outcome:?}");
        }
    }
}

#[test]
fn a_pause_that_brings_nothing_does_not_go_on_forever() {
    let server = answering(|number| {
        let id = format!("s{number}");
        whole([search(0, &id, "x"), found(1, &id, &["https://example.org/a"])].concat(), "pause_turn")
    });
    let control = Control::new(false, Limits { requests: Some(12), ..Limits::standard(false) });
    control.set_web(Web::Live);
    let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &control);
    assert_ne!(outcome.reason, Reason::Answered);
    assert!((4..12).contains(&server.received().len()), "{} {outcome:?}", server.received().len());
}

#[test]
fn an_organization_that_allows_no_search_says_so_and_nothing_is_sent_again() {
    for (message, web, code) in [
        ("SECRET: Web search is not enabled for this organization", Web::Live, "web_unsupported"),
        ("SECRET: web_fetch is not enabled", Web::Live, "web_unsupported"),
        ("SECRET: something is not enabled", Web::Live, "invalid_request_error"),
    ] {
        let server = Server::start(move |_, reply| {
            reply.json(400, &json!({"type": "error", "error": {"type": "invalid_request_error", "message": message}}));
        });
        let control = plain();
        control.set_web(web);
        let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &control);
        assert_eq!((outcome.reason, outcome.code.as_deref()), (Reason::Failed, Some(code)));
        assert!(!format!("{outcome:?}").contains("SECRET"));
        assert_eq!(server.received().len(), 1);
    }
}

#[test]
fn what_was_searched_for_a_response_that_never_ends_is_counted() {
    let all = whole(
        [
            search(0, "s1", "x"),
            found(1, "s1", &[]),
            search(2, "s2", "y"),
            failed(3, "web_search", "s2", "unavailable"),
            search(4, "s3", "z"),
        ]
        .concat(),
        "end_turn",
    );
    // The last search has begun, and nobody knows what has come of it. It also counts if not even its question was whole.
    for cut in [3, 4] {
        let server = sending(all[..all.len() - cut].to_vec());
        let mut looked = None;
        let (mut provider, control) = (provider(&server), live());
        let job = Job { provider: &mut provider, checker: None, control: &control, journal: None };
        let outcome = run(&mut Conversation::default(), "Hello".into(), job, &mut |event| {
            if let Event::Settled(ended, _) = event {
                looked = Some(ended.looked);
            }
        });
        assert_eq!(outcome.reason, Reason::Interrupted);
        assert_eq!(
            looked,
            Some(Counts { searches: 2, queries: 2, failed: 1, others: 1, ..Counts::default() }),
            "{cut}"
        );
    }
}

#[test]
fn a_response_that_was_cut_short_costs_what_the_provider_says() {
    let blocks =
        [search(0, "s1", "x"), failed(1, "web_search", "s1", "unavailable"), fetch(2, "s2", "https://a.example/")];
    let mut events = whole(blocks.concat(), "max_tokens");
    let at = events.len() - 2;
    events[at]["usage"] = json!({"input_tokens": 9, "output_tokens": 9, "server_tool_use": {"web_search_requests": 0}});
    let server = sending(events);
    let tariff = Some(Tariff { usual: Rates::new(0, 0, 0, 0), long: None, regional: 100, search: 7 });
    let (mut provider, control, mut settled) = (Anthropic { tariff, ..provider(&server) }, live(), None);
    let job = Job { provider: &mut provider, checker: None, control: &control, journal: None };
    run(&mut Conversation::default(), "Hello".into(), job, &mut |event| {
        if let Event::Settled(ended, _) = event {
            settled = Some((ended.looked, ended.cost));
        }
    });
    let looked = Counts { searches: 1, queries: 1, failed: 1, others: 1, paid: Some(0), ..Counts::default() };
    assert_eq!(settled, Some((looked, Some(0))));
}

#[test]
fn odd_results_are_no_disaster() {
    for (block, expected) in [
        (json!({"type": "web_search_tool_result", "tool_use_id": "other", "content": 7}), None),
        (json!({"type": "web_search_tool_result", "content": [{"url": 7}, null]}), None),
        (
            json!({"type": "web_fetch_tool_result", "tool_use_id": "s1", "content": {"type": "web_fetch_result", "url": "javascript:alert(1)"}}),
            None,
        ),
        (
            json!({"type": "server_tool_use", "id": "s1", "name": "code_execution", "input": {}}),
            Some("unsupported_content"),
        ),
        (json!({"type": "server_tool_use", "id": 7, "name": "web_search", "input": {}}), Some("unreadable_response")),
        (
            json!({"type": "code_execution_tool_result", "tool_use_id": "s1", "content": {}}),
            Some("unsupported_content"),
        ),
    ] {
        let server =
            sending(whole([vec![begin(0, block.clone()), end(0)], plainly(1, "It holds.")].concat(), "end_turn"));
        let (outcome, _) = ask(&mut provider(&server), &mut Conversation::default(), &live());
        assert_eq!(outcome.code.as_deref(), expected, "{block}");
    }
}
