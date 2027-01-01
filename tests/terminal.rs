//! The conversation as a person sees it, in a real pseudo-console.
#![cfg(all(windows, feature = "demo"))]

mod support;

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use serde_json::json;
use support::terminal::{Terminal, key};
use support::{Host, Scratch, finish, lemma};

const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";
const LEMMA: &str = env!("CARGO_BIN_EXE_lemma");

fn open(scratch: &Scratch, columns: u16, environment: &[(&str, &str)]) -> Terminal {
    let home = scratch.path().join("home").to_string_lossy().into_owned();
    let mut variables = vec![("LEMMA_HOME", &*home)];
    variables.extend(environment);
    Terminal::start(Path::new(LEMMA), &["--demo"], scratch.path(), &variables, columns)
}

#[test]
fn a_conversation_takes_several_prompts() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    let opening = terminal.prompt(0);
    assert!(opening.contains("Lemma CLI") && opening.contains("Demo"), "{opening}");
    terminal.press("hello\r");
    terminal.shows("Hello!");
    terminal.prompt(1);
    terminal.press("Zażółć 🦀 ℚ\r");
    terminal.shows("cannot answer “Zażółć 🦀 ℚ”");
    terminal.prompt(2);
    terminal.press("/quit\r");
    assert_eq!(terminal.exit(), 0);
    let names = |path: &Path| {
        let names = std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect::<Vec<_>>()
    };
    // What the demo saves is apart from everything else.
    assert_eq!(
        (names(scratch.path()), names(&scratch.path().join("home"))),
        (vec!["home".into()], vec!["demo".into()])
    );
}

#[test]
fn an_empty_conversation_suggests_something_to_ask() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    assert!(terminal.prompt(0).contains(QUESTION));
    terminal.press("hello\r");
    terminal.shows("Hello!");
    assert_eq!(terminal.prompt(1).matches(QUESTION).count(), 1);
}

#[test]
fn a_person_a_pipe_and_a_host_get_the_same_run() {
    for (prompt, persist) in [("hello", false), (QUESTION, false), (QUESTION, true)] {
        let scratch = Scratch::new();
        let mut host = Host::start(lemma(&scratch).args(["serve", "--stdio", "--demo"]));
        host.hello();
        host.send(&json!({"v": 1, "op": "start", "id": "s1", "prompt": prompt, "persist": persist}).to_string());
        let events = host.until("finished");
        let of = |kind: &str| events.iter().filter(|event| event["event"] == kind).collect::<Vec<_>>();
        // What each of the other two has to show, taken from the host's events alone.
        let checks: Vec<_> = of("check")
            .iter()
            .map(|check| {
                let verdict = if check["accepted"] == true { "accepted" } else { "rejected" };
                format!("{verdict}: {}", check["summary"].as_str().unwrap())
            })
            .collect();
        let last_attempt = events.iter().rposition(|event| event["event"] == "attempt").unwrap_or(0);
        let answer = support::text(&events[last_attempt..]);
        let earlier = support::text(&events[..last_attempt]);
        let end = events.last().unwrap();
        let ending = match end["reason"].as_str().unwrap() {
            "answered" => "",
            "unverified" => "Not verified: the check rejected this attempt.",
            "supported" => "The answer cites an accepted check.",
            other => panic!("{other}"),
        };
        let count = |what: &str| end[what].as_u64().unwrap_or(1);
        let requests = count("requests");

        let mut arguments = vec!["run", "--demo", prompt];
        arguments.extend(persist.then_some("--persist"));
        let once = finish(lemma(&scratch).args(&arguments), b"");
        assert_eq!(once.stdout.trim_end(), answer);

        let mut terminal = open(&scratch, 200, &[]);
        terminal.prompt(0);
        if persist {
            terminal.press("/persist\r");
            terminal.prompt(1);
        }
        terminal.press(&format!("{prompt}\r"));
        let screen = terminal.prompt(1 + usize::from(persist));
        assert!(screen.contains(&answer) && screen.contains(earlier.trim_end()), "{screen}");

        for (place, shown) in [("one-shot", &once.stderr), ("terminal", &screen)] {
            let is_check = |line: &&str| line.contains("accepted: ") || line.contains("rejected: ");
            let seen: Vec<_> = shown.lines().filter(is_check).collect();
            assert_eq!(seen.len(), checks.len(), "{place}: {shown}");
            assert!(seen.iter().zip(&checks).all(|(line, check)| line.ends_with(check.as_str())), "{place}: {shown}");
            assert!(shown.contains(ending), "{place}: {shown}");
            if requests > 1 {
                for (what, name) in [("requests", "request"), ("checks", "check"), ("attempts", "attempt")] {
                    assert!(shown.contains(&format!("{} {name}", count(what))), "{place}: {shown}");
                }
            }
        }
        if prompt == QUESTION {
            let expected = if persist { [4, 2, 2] } else { [2, 1, 1] };
            assert_eq!(["requests", "checks", "attempts"].map(count), expected);
        }
    }
}

#[test]
fn persist_applies_to_the_next_question_only() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    let opening = terminal.prompt(0);
    assert!(opening.contains("Persist off"), "{opening}");

    terminal.press(&format!("{QUESTION}\r"));
    let off = terminal.prompt(1);
    assert!(off.contains("That attempt failed") && off.contains("2 requests, 1 check"), "{off}");
    assert!(!off.contains("x works."), "{off}");

    terminal.press("/persist\r");
    let armed = terminal.prompt(2);
    assert!(armed.contains("Persist on") && armed.contains("15 minutes") && armed.contains("24 requests"), "{armed}");
    terminal.press(&format!("{QUESTION}\r"));
    let on = terminal.prompt(3);
    assert!(on.contains("x works.") && on.contains("4 requests, 2 checks, 2 attempts"), "{on}");
    let status = on.lines().rfind(|line| line.contains("Persist o")).unwrap();
    assert!(status.contains("Persist off"), "{on}");

    terminal.press("/persist\r");
    terminal.prompt(4);
    terminal.press("/persist off\r");
    let off = terminal.prompt(5);
    assert!(off.lines().rfind(|line| line.contains("Persist o")).unwrap().contains("Persist off"), "{off}");
}

#[test]
fn a_held_reply_can_be_stopped_by_command_or_by_ctrl_c() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    for (round, keys) in ["/stop\r", "\x03"].into_iter().enumerate() {
        terminal.press("wait\r");
        terminal.until("the held reply", |text| text.matches("Waiting until you stop me.").count() == round + 1);
        terminal.press(keys);
        let stopped = terminal.prompt(round + 1);
        assert_eq!(stopped.matches("Stopped.").count(), round + 1, "{stopped}");
    }
    terminal.press("hello\r");
    terminal.shows("Hello!");
    terminal.prompt(3);
    terminal.press("/quit\r");
    assert_eq!(terminal.exit(), 0);
}

#[test]
fn ctrl_c_at_an_idle_prompt_clears_the_line_and_then_leaves() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("half a question");
    terminal.shows("half a question");
    terminal.interrupt();
    let hint = terminal.shows("Press Ctrl+C twice or type /quit to leave.");
    assert!(!hint.contains("cannot answer"), "{hint}");
    terminal.press("hello\r");
    terminal.shows("Hello!");
    terminal.until("a prompt", |text| text.trim_end().ends_with('›'));
    // The earlier press no longer counts, and neither does this one after a while.
    for hints in [2, 3] {
        terminal.interrupt();
        terminal.until("another hint", |text| text.matches("Ctrl+C twice").count() == hints);
        if hints == 2 {
            sleep(Duration::from_millis(2100));
        }
    }
    terminal.interrupt();
    assert_eq!(terminal.exit(), 0);
}

#[test]
fn pasted_lines_are_one_message() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("first line\r/quit\r\rlast line");
    terminal.shows("last line");
    assert!(!terminal.text().contains("cannot answer"), "{}", terminal.text());
    terminal.press("\r");
    terminal.shows("cannot answer “first line\n/quit\n\nlast line”");

    // One that looks like a command but is none, with a pause that a slow connection can cause.
    terminal.prompt(1);
    terminal.press_at_a_pace(&["/usr/bin and\rmore\r", "of it\r"], Duration::from_millis(60));
    terminal.shows("cannot answer “/usr/bin and\nmore\nof it”");
}

/// Somebody has pasted the wrong text, or has pressed Enter too early.
#[test]
fn ctrl_c_takes_back_everything_that_was_entered() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    let wrong = "a line of the wrong text\r";
    terminal.press(&format!("{}\x03", wrong.repeat(120)));
    terminal.shows("Press Ctrl+C twice or type /quit to leave.");
    terminal.press("wait\r");
    terminal.shows("Waiting until you stop me.");
    terminal.press(&format!("{}\x03", wrong.repeat(500)));
    terminal.shows("Stopped.");
    sleep(Duration::from_millis(100));
    terminal.press("wait\r\x03");
    terminal.until("an end", |text| text.matches("Ctrl+C twice").count() + text.matches("Stopped.").count() == 3);
    terminal.press("hello\r");
    let text = terminal.shows("Hello!");
    assert!(!text.contains("cannot answer") && !text.contains("Queued") && !text.contains("Not sent"), "{text}");
}

/// Lemma uses this key itself to end a line. Whoever types it means something as well.
#[test]
fn ctrl_and_backslash_does_the_same_as_ctrl_c() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("a wrong line");
    terminal.press(&key(220, '\x1c', true));
    terminal.shows("Press Ctrl+C twice or type /quit to leave.");
    terminal.press("hello\r");
    terminal.shows("Hello!");
}

#[test]
fn holding_ctrl_c_does_not_leave() {
    for question in ["wait\r", ""] {
        let scratch = Scratch::new();
        let mut terminal = open(&scratch, 100, &[]);
        terminal.prompt(0);
        terminal.press(question);
        terminal.until("the question", |text| question.is_empty() || text.contains("Waiting until you stop me."));
        terminal.hold();
        terminal.press("hello\r");
        let text = terminal.shows("Hello!");
        // At a prompt the first press shows how to leave. No other says anything.
        assert_eq!(text.matches("Ctrl+C twice").count(), usize::from(question.is_empty()), "{text}");
    }
}

/// A busy computer or a slow terminal can keep Lemma from a key for a while. What counts is when it was pressed.
#[test]
fn ctrl_c_counts_from_when_it_was_pressed() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    let press_unnoticed = |terminal: &mut Terminal| {
        terminal.interrupt();
        sleep(Duration::from_millis(2100));
    };
    terminal.prompt(0);
    terminal.stall(press_unnoticed);
    terminal.prompt(1);
    // Too long after the first one.
    terminal.interrupt();
    terminal.prompt(2);
    terminal.stall(press_unnoticed);
    assert_eq!(terminal.exit(), 0);
}

/// The console has small windows of its own, here the one for earlier lines. Such a window keeps the line below it.
#[test]
fn ctrl_c_counts_once_even_if_the_console_is_busy() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("hello\r");
    terminal.shows("Hello!");
    terminal.prompt(1);
    terminal.press(&key(118, '\0', false));
    terminal.shows("0: hello");
    for hints in [1, 2] {
        terminal.interrupt();
        terminal.until("another hint", |text| text.matches("Ctrl+C twice").count() == hints);
        if hints == 1 {
            sleep(Duration::from_millis(2100));
        }
    }
    terminal.press("ℚ\r");
    terminal.shows("cannot answer “ℚ”");
}

/// Somebody types quickly, or has pasted a command together with what it is for.
#[test]
fn a_command_acts_at_once() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("wait\r");
    terminal.shows("Waiting until you stop me.");
    terminal.press("/persist\r");
    terminal.shows("Persist on for this question: request 1 of 24, 14 minutes left.");
    terminal.press("/stop\rhel");
    terminal.shows("Stopped.");
    terminal.press("lo\r");
    // Until then the command would still be about the greeting.
    terminal.prompt(2);
    terminal.press(&format!("/persist\r{QUESTION}\r"));
    terminal.shows("4 requests, 2 checks, 2 attempts");
}

#[test]
fn a_very_long_line_arrives_whole() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 200, &[]);
    terminal.prompt(0);
    let long = format!("start{}end", "x".repeat(6_000));
    terminal.press(&format!("{long}\r"));
    terminal.shows("xend”.");
}

#[test]
fn messages_typed_during_a_reply_are_not_sent_after_a_stop() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("wait\r");
    terminal.shows("Waiting until you stop me.");
    terminal.press("hello\r");
    terminal.shows("Queued until this answer is finished: hello");
    terminal.press("/model\r");
    terminal.shows("While an answer is running you can use");
    terminal.press("/stop\r");
    let stopped = terminal.shows("Not sent: hello");
    assert!(!stopped.contains("Hello!"), "{stopped}");
}

#[test]
fn quitting_during_a_reply_stops_it() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("wait\r");
    terminal.shows("Waiting until you stop me.");
    terminal.press("/quit\r");
    assert_eq!(terminal.exit(), 0);
}

#[test]
fn unknown_commands_are_not_sent() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("/presist\r");
    let text = terminal.prompt(1);
    assert!(text.contains("/help") && !text.contains("cannot answer"), "{text}");
    terminal.press("/help\r");
    let help = terminal.prompt(2);
    assert!(["/persist", "/stop", "/quit"].iter().all(|command| help.contains(command)), "{help}");
    // A leading space sends the text as it is.
    terminal.press(" /presist\r");
    terminal.shows("cannot answer “ /presist”");
}

#[test]
fn the_demo_has_nothing_to_connect() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    for (number, command) in ["/account", "/model", "/effort", "/logout"].into_iter().enumerate() {
        terminal.press(&format!("{command}\r"));
        let text = terminal.prompt(number + 1);
        assert_eq!(text.matches("The demo has no account").count(), number + 1, "{text}");
    }
    terminal.press("hello\r");
    terminal.shows("Hello!");
}

#[test]
fn nobody_can_help_in_the_demo_whenever_somebody_asks() {
    let scratch = Scratch::new();
    let mut terminal = open(&scratch, 100, &[]);
    terminal.prompt(0);
    terminal.press("/delegation auto\r");
    let text = terminal.prompt(1);
    assert_eq!(text.matches("Nobody can help in the demo.").count(), 1, "{text}");
    terminal.press("wait\r");
    terminal.shows("Waiting until you stop me.");
    terminal.press("/delegation auto\r");
    terminal.until("the same words", |text| text.matches("Nobody can help in the demo.").count() == 2);
}

#[test]
fn the_mark_has_its_colors_and_does_not_bleed() {
    let scratch = Scratch::new();
    for (theme, lavender) in [("dark", (199, 184, 247)), ("light", (139, 116, 224))] {
        let mut terminal = open(&scratch, 80, &[("LEMMA_THEME", theme)]);
        terminal.prompt(0);
        let (lavender, ink) = (vt100::Color::Rgb(lavender.0, lavender.1, lavender.2), vt100::Color::Rgb(12, 12, 13));
        for column in 0..9 {
            for (row, block) in [(0, "▀"), (2, "▄")] {
                let cell = terminal.cell(row, column);
                assert_eq!((cell.contents(), cell.fgcolor()), (block, lavender), "{theme} {row} {column}");
                assert_eq!(cell.bgcolor(), vt100::Color::Default);
            }
            let cell = terminal.cell(1, column);
            let filled = (1..8).contains(&column);
            assert_eq!(cell.bgcolor(), if filled { lavender } else { vt100::Color::Default }, "{theme} {column}");
            let eye = [3, 5].contains(&column);
            assert_eq!(cell.contents() == "^", eye, "{theme} {column}");
            assert!(!eye || cell.fgcolor() == ink);
        }
        for (row, start) in [(0, "Lemma CLI"), (1, "Demo")] {
            for column in 9..11 {
                let cell = terminal.cell(row, column);
                assert_eq!((cell.contents().trim(), cell.bgcolor()), ("", vt100::Color::Default));
            }
            assert!(terminal.rows()[row as usize].chars().skip(11).collect::<String>().starts_with(start));
        }
    }
}

#[test]
fn without_color_the_mark_is_ascii() {
    let scratch = Scratch::new();
    for variable in [("NO_COLOR", "1"), ("TERM", "dumb"), ("LEMMA_THEME", "plain")] {
        let mut terminal = open(&scratch, 80, &[variable]);
        terminal.prompt(0);
        let rows = terminal.rows();
        assert!(rows[0].starts_with("=========  Lemma CLI"), "{rows:?}");
        assert!(rows[1].starts_with(" [ ^ ^ ]   Demo"), "{rows:?}");
        assert!(rows[2].starts_with("=========  "), "{rows:?}");
        for row in 0..12 {
            for column in 0..80 {
                let cell = terminal.cell(row, column);
                assert_eq!((cell.fgcolor(), cell.bgcolor()), (vt100::Color::Default, vt100::Color::Default));
                assert!(!cell.bold() && !cell.dim());
            }
        }
    }
}

#[test]
fn a_long_path_is_shortened_and_a_narrow_window_drops_the_mark() {
    let scratch = Scratch::new();
    let deep = scratch.path().join("a rather long directory name").join("研究ノート").join("final");
    std::fs::create_dir_all(&deep).unwrap();
    let start = |columns| {
        let home = scratch.path().join("home").to_string_lossy().into_owned();
        let environment = [("LEMMA_HOME", &*home)];
        let mut terminal = Terminal::start(Path::new(LEMMA), &["--demo"], &deep, &environment, columns);
        terminal.prompt(0);
        terminal.rows()
    };
    let rows = start(60);
    assert!(rows[0].starts_with("▀▀▀▀▀▀▀▀▀  Lemma CLI"), "{rows:?}");
    assert!(rows[2].starts_with("▄▄▄▄▄▄▄▄▄  …") && rows[2].trim_end().ends_with(r"研究ノート\final"), "{rows:?}");
    assert_eq!(rows[3].trim(), "", "the header wrapped: {rows:?}");

    let rows = start(24);
    assert!(rows[0].starts_with("Lemma CLI"), "{rows:?}");
    assert!(rows.iter().all(|row| !row.contains('▀') && !row.contains('^')), "{rows:?}");
}

#[test]
fn ctrl_c_ends_a_one_shot_run_with_130() {
    let scratch = Scratch::new();
    let run = ["run", "--demo", "--report", "stopped.json", "wait"];
    let mut terminal = Terminal::start(Path::new(LEMMA), &run, scratch.path(), &[], 80);
    let text = terminal.shows("Waiting until you stop me.");
    assert!(!text.contains('▀') && !text.contains("Lemma CLI"), "{text}");
    terminal.interrupt();
    assert_eq!(terminal.exit(), 130);
    assert!(terminal.text().contains("Stopped."), "{}", terminal.text());
    // Whoever stops an experiment still learns what it has used.
    let report = std::fs::read(scratch.path().join("stopped.json")).unwrap();
    let report: serde_json::Value = serde_json::from_slice(&report).unwrap();
    assert_eq!((&report["reason"], &report["answer"]), (&"stopped".into(), &"part".into()), "{report}");
}
