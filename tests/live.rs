//! The conversation in a terminal that can show more than lines, in a real pseudo-console.
#![cfg(all(windows, feature = "demo"))]

mod support;

use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use support::Scratch;
use support::terminal::{Terminal, key, key_with};
use support::window::{self, DELETE, DOWN, UP, enter, escape, send_now};

const LEMMA: &str = env!("CARGO_BIN_EXE_lemma");
const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";
const SHIFT: u32 = 0x10;
const COLUMNS: u16 = 100;
const ROWS: u16 = 30;
const WAITING: &str = "Waiting until you stop me.";

struct Window {
    window: window::Window,
    _scratch: Scratch,
}

impl Deref for Window {
    type Target = window::Window;

    fn deref(&self) -> &window::Window {
        &self.window
    }
}

impl DerefMut for Window {
    fn deref_mut(&mut self) -> &mut window::Window {
        &mut self.window
    }
}

impl Window {
    fn open() -> Self {
        Self::with(&[], (COLUMNS, ROWS))
    }

    fn with(environment: &[(&str, &str)], size: (u16, u16)) -> Self {
        let scratch = Scratch::new();
        let home = scratch.path().join("home").to_string_lossy().into_owned();
        let environment = [&[("LEMMA_HOME", &*home)], environment].concat();
        let terminal = Terminal::sized(Path::new(LEMMA), &["--demo"], scratch.path(), &environment, size);
        let mut window = Self { window: window::Window::over(terminal), _scratch: scratch };
        window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
        window
    }

    /// Asks for something that only ends when somebody stops it.
    #[track_caller]
    fn wait(&mut self) {
        self.send("wait");
        self.shows(WAITING);
    }
}

#[test]
fn the_conversation_is_above_and_the_place_to_write_below() {
    let mut window = Window::open();
    let (start, rows) = window.place().unwrap();
    // The header is at the top, the place to write at the bottom, and nothing in between.
    let above = window.above();
    let lines: Vec<_> = above.lines().collect();
    assert!(lines[0].ends_with("Lemma CLI 0.1.0") && lines[1].contains("Demo, scripted replies"), "{above}");
    assert!(lines[2].contains("lemma-") && lines[3..].iter().all(|line| line.is_empty()), "{above}");
    assert_eq!(rows, [format!("› Try “{QUESTION}”")]);
    assert_eq!(start + rows.len() + 2, usize::from(ROWS));
    assert_eq!(window.terminal.cursor(), Some((start as u16, 2)));

    window.send("hello");
    window.shows("Hello!");
    let above = window.above();
    let lines: Vec<_> = above.lines().skip(3).take(5).collect();
    assert_eq!(lines, ["", "› hello", "", "Hello!", ""]);
    assert_eq!(window.place().unwrap(), (start, vec!["›".to_owned()]));
    window.write("/quit");
    window.terminal.press(&enter());
    assert_eq!(window.terminal.exit(), 0);
    // What was said stays in the terminal, and the place to write is gone.
    let text = window.terminal.text();
    assert!(text.contains("› hello\n\nHello!") && !text.contains("───"), "{text}");
}

#[test]
fn a_suggestion_is_never_sent() {
    let mut window = Window::open();
    window.terminal.press(&enter());
    window.terminal.listen(Duration::from_millis(300));
    assert!(window.above().lines().skip(3).all(str::is_empty), "{}", window.above());
    window.write("h");
    assert!(!window.terminal.text().contains("Try"));
}

#[test]
fn the_mark_is_lavender_on_dark_and_darker_on_light() {
    for (theme, light) in [("", vt100::Color::Rgb(0xC7, 0xB8, 0xF7)), ("light", vt100::Color::Rgb(0x8B, 0x74, 0xE0))] {
        let window = Window::with(&[("LEMMA_THEME", theme), ("COLORTERM", "truecolor")], (COLUMNS, ROWS));
        let colors: Vec<_> = (0..9).map(|column| window.terminal.cell(1, column).bgcolor()).collect();
        assert!(colors[1..8].iter().all(|color| *color == light), "{theme}: {colors:?}");
        assert_eq!(window.terminal.cell(1, 9).bgcolor(), vt100::Color::Default);
    }
}

#[test]
fn without_color_everything_is_still_there() {
    let mut window = Window::with(&[("NO_COLOR", "1")], (COLUMNS, ROWS));
    assert!(window.above().starts_with("========="), "{}", window.above());
    window.write("/");
    window.shows("/persist");
    window.terminal.press(&escape());
    window.terminal.press("\x7f");
    window.wait();
    let text = window.terminal.text();
    assert!(text.is_ascii(), "{text}");
    let colors = window.terminal.received();
    assert!(!colors.contains("\x1b[38") && !colors.contains("\x1b[48"), "{colors:?}");
}

/// What the scripted answer looks like in windows of several widths, and again after the window has changed.
#[test]
fn an_answer_about_mathematics_looks_like_one() {
    let kept = [
        "a*b*c = 1 with a, b, c > 0",
        "s_n = ∑_{k≤n} x_k",
        "x_n &= \\frac{x_0}{1 + n\\,|x_0|} \\\\",
        "    &\\le \\frac{1}{n}",
        "\\end{aligned}",
        "f_*(μ) = μ only for μ = δ_0.",
        "   - On a torus it holds with ‖x‖",
        "  | * | # | * |",
        "  def orbit(x, steps):",
        "          x = x / (1 + abs(x))  # never negative",
        "╞══════╪════════╪════════╪",
        "│   10 │   1/12 │ 0.1000 │",
        "  fn step(x: f64) -> f64 { x / (1.0 + x.abs()) } // rounds",
        "Still open is the case of infinitely many starts at once.",
    ];
    for columns in [80, 120, 160] {
        let mut window = Window::with(&[("COLORTERM", "truecolor")], (columns, 50));
        window.send("write");
        window.shows("starts at once.");
        let check = |window: &mut Window| {
            let all = window.terminal.history().join("\n");
            let flat = all.split_whitespace().collect::<Vec<_>>().join(" ");
            for text in kept {
                // Words can be in the next row, and a program or a formula cannot.
                assert!(
                    all.contains(text) || !text.starts_with(' ') && flat.contains(text),
                    "{columns}: {text}\n{all}"
                );
            }
            for mark in ["**", "`", "## ", "|---", "***", "](http"] {
                assert!(!all.contains(mark), "{columns}: {mark}\n{all}");
            }
        };
        check(&mut window);
        // A long program is one line for whoever copies it, and everything is still there in another width.
        window.terminal.resize(70, 40);
        window
            .until("the new width", |window| window.terminal.rows().iter().any(|row| row.trim_end() == "─".repeat(70)));
        window.shows("starts at once.");
    }
}

/// Where there is no window, or nobody wants one, the answer is what the model has written.
#[test]
fn without_a_window_the_answer_stays_as_it_was_written() {
    let written = include_str!("../src/demo.md").trim_end().replace("\r\n", "\n");
    let scratch = Scratch::new();
    let run = |theme: &str| {
        let mut command = support::lemma(&scratch);
        let output = command.args(["run", "--demo", "write"]).env("LEMMA_THEME", theme).output().unwrap();
        String::from_utf8(output.stdout).unwrap().replace("\r\n", "\n")
    };
    for theme in ["", "dark", "plain"] {
        assert_eq!(run(theme).trim_end(), written, "{theme}");
    }
    let mut window = Window::with(&[("NO_COLOR", "1")], (100, 60));
    window.send("write");
    window.shows("starts at once.");
    let all = window.terminal.history().join("\n");
    for text in ["## 1. Bound", "**monotone**", "```lean", "| 1000 | 1/1002 | 0.0010 |"] {
        assert!(all.contains(text), "{text}\n{all}");
    }
    assert!(!window.terminal.received().contains("\x1b[48"));
}

#[test]
fn some_people_want_lines() {
    for (name, value) in [("LEMMA_THEME", "plain"), ("LEMMA_THEME", "lines"), ("TERM", "dumb")] {
        let scratch = Scratch::new();
        let home = scratch.path().join("home").to_string_lossy().into_owned();
        let environment = [("LEMMA_HOME", &*home), (name, value)];
        let mut terminal =
            Terminal::sized(Path::new(LEMMA), &["--demo"], scratch.path(), &environment, (COLUMNS, ROWS));
        terminal.prompt(0);
        terminal.press("hello\r");
        terminal.shows("Hello!");
        assert!(!terminal.received().contains("\x1b[?2026"), "{name}={value}");
    }
}

#[test]
fn a_slash_shows_what_there_is() {
    let mut window = Window::open();
    let menu = |window: &window::Window| {
        let above = window.above();
        let rows = above.lines().skip(3).filter(|line| !line.is_empty());
        rows.map(|line| line.split_whitespace().take(2).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
    };
    window.write("/");
    window.shows("/persist");
    let all = menu(&window);
    assert_eq!(all[0], "› /persist");
    assert!(all.len() > 3 && all.iter().all(|line| line.contains('/')), "{all:?}");
    // It has nothing to connect, so it does not offer that.
    assert!(!window.above().contains("/login") && !window.above().contains("/steer"), "{}", window.above());
    window.terminal.press(DOWN);
    window.until("the next one", |window| menu(window)[1].starts_with('›'));
    window.terminal.press(UP);
    window.terminal.press("s");
    window.until("fewer", |window| menu(window) == ["› /status"]);
    window.terminal.press("x");
    window.until("none", |window| menu(window).is_empty());
    window.terminal.press("\x7f");
    window.until("one again", |window| menu(window).len() == 1);
    window.terminal.press("\t");
    window.until("the whole name", |window| window.written() == "/status");
    window.terminal.press(&escape());
    window.until("no menu", |window| menu(window).is_empty());
    assert_eq!(window.written(), "/status");
    window.terminal.press(&key(85, '\x15', true));
    window.until("nothing", |window| window.written().starts_with("Try"));
    // Nothing of it has become part of the conversation.
    assert!(window.above().lines().skip(3).all(str::is_empty), "{}", window.above());

    window.write("/sta");
    window.terminal.press(&enter());
    window.shows("› /status");
    window.shows("Persist off. /persist gives your next question");
}

#[test]
fn what_does_not_exist_is_not_sent() {
    let mut window = Window::open();
    for text in ["/steer over the integers", "/nothing"] {
        window.write(text);
        window.terminal.press(&enter());
        window.until("an explanation", |window| window.terminal.text().contains("There is no "));
        assert!(!window.terminal.text().contains("cannot answer"), "{}", window.terminal.text());
        window.interrupt();
    }
}

#[test]
fn messages_wait_in_their_order() {
    let mut window = Window::open();
    window.wait();
    window.send("one");
    window.send("two");
    window.send("three");
    window.shows("↑ queued messages");
    let queued = |window: &window::Window| {
        let above = window.above();
        let lines = above.lines().filter_map(|line| line.split_once("queued  "));
        lines.map(|(mark, text)| format!("{}{text}", mark.trim())).collect::<Vec<_>>()
    };
    window.until("three", |window| queued(window) == ["one", "two", "three"]);

    // The last one comes first, because it was the last thought.
    window.terminal.press(UP);
    window.until("a mark", |window| queued(window) == ["one", "two", "›three"]);
    window.terminal.press(UP);
    window.until("a mark", |window| queued(window) == ["one", "›two", "three"]);
    window.terminal.press(DELETE);
    window.until("one less", |window| queued(window).iter().filter(|text| text.contains("two")).count() == 0);
    window.terminal.press(&escape());
    window.until("no mark", |window| queued(window) == ["one", "three"]);

    // One can be changed.
    window.terminal.press(UP);
    window.until("a mark", |window| queued(window) == ["one", "›three"]);
    window.terminal.press(&enter());
    window.until("the text", |window| window.written() == "three" && queued(window) == ["one"]);
    window.write(" more");
    window.terminal.press(&enter());
    window.until("the new text", |window| queued(window) == ["one", "three more"]);

    // And one can go to the question that there is.
    window.terminal.press(UP);
    window.terminal.press(UP);
    window.until("a mark", |window| queued(window) == ["›one", "three more"]);
    window.terminal.press(&send_now());
    window.until("one less", |window| queued(window) == ["three more"]);
    window.shows("› one\n\n  Added to this question.");

    window.interrupt();
    window.shows("Not sent: three more");
    let text = window.terminal.text();
    assert!(!text.contains("two") && !text.contains("cannot answer"), "{text}");
    window.send("/resume");
    window.shows("cannot answer “three more”");
    let text = window.terminal.text();
    assert_eq!((text.matches("cannot answer").count(), text.contains("“one”")), (1, false), "{text}");
    window.write("/quit");
    window.terminal.press(&enter());
    assert_eq!(window.terminal.exit(), 0);
}

#[test]
fn a_message_can_go_to_the_question_at_once() {
    let mut window = Window::open();
    window.wait();
    window.write("only over the integers");
    window.terminal.press(&send_now());
    window.shows("› only over the integers\n\n  Added to this question. The next request contains it.");
    assert_eq!(window.written(), "");
    // Nobody has to have every key.
    window.send("/now and check it");
    window.shows("› and check it\n\n  Added to this question.");
    window.interrupt();
    window.shows("Stopped.");
    window.shows("Your additions were not sent. They stay in this conversation");
    assert!(!window.terminal.text().contains("cannot answer"), "{}", window.terminal.text());
}

#[test]
fn what_is_written_during_an_answer_stays() {
    let mut window = Window::open();
    window.wait();
    window.write("half a tho");
    for _ in 0..3 {
        window.terminal.listen(Duration::from_millis(700));
        assert_eq!(window.written(), "half a tho");
        let (row, _) = window.place().unwrap();
        assert_eq!(window.terminal.cursor(), Some((row as u16, 12)));
    }
    window.write("ught");
    // Stopping the answer is one thing, and what was written is another.
    window.interrupt();
    window.shows("Stopped.");
    assert_eq!(window.written(), "half a thought");
    window.interrupt();
    assert!(window.below().contains("Demo"), "{}", window.below());
}

#[test]
fn a_message_can_have_several_lines() {
    let mut window = Window::open();
    window.terminal.press("first");
    window.terminal.press(&key_with(13, '\r', SHIFT));
    window.terminal.press("second");
    window.terminal.press(&key(74, '\n', true));
    window.write("third");
    assert_eq!(window.written(), "first\nsecond\nthird");
    window.terminal.press(UP);
    window.terminal.press(UP);
    window.terminal.press("!");
    window.until("a change", |window| window.written().contains('!'));
    window.terminal.listen(Duration::from_millis(50));
    assert_eq!(window.written(), "first!\nsecond\nthird");
    window.terminal.press(&enter());
    window.shows("cannot answer “first!\nsecond\nthird”");
    window.shows("› first!\n  second\n  third");
    // It comes back as it was.
    window.terminal.press(UP);
    window.until("the message", |window| window.written() == "first!\nsecond\nthird");
}

#[test]
fn a_large_paste_is_one_message() {
    let mut window = Window::open();
    let paste: Vec<_> = (0..2_000).map(|line| format!("line {line} of a long text")).collect();
    window.terminal.press(&paste.join("\r"));
    window.until("the end", |window| window.written().ends_with("line 1999 of a long text"));
    let (_, rows) = window.place().unwrap();
    assert!(rows.len() <= 12, "{}", rows.len());
    assert!(!window.terminal.text().contains("cannot answer"));
    sleep(Duration::from_millis(300));
    window.terminal.press(&enter());
    window.shows("line 1999 of a long text”");
    let history = window.terminal.history();
    for line in [0, 1_000, 1_999] {
        let line = format!("line {line} of a long text");
        assert_eq!(history.iter().filter(|row| row.contains(&line)).count(), 2, "{line}");
    }
}

/// Somebody adds a few words to it, and types quickly.
#[test]
fn a_paste_ends_where_somebody_types() {
    let mut window = Window::open();
    window.terminal.press("one\rtwo");
    window.until("both", |window| window.written() == "one\ntwo");
    window.terminal.press_at_a_pace(&[".", ".", ".", &enter()], Duration::from_millis(60));
    window.shows("cannot answer “one\ntwo...”");
}

#[test]
fn letters_of_any_width_can_be_changed() {
    let mut window = Window::open();
    window.write("∀ε ℝⁿ 数学 ");
    let (row, _) = window.place().unwrap();
    assert_eq!(window.terminal.cursor(), Some((row as u16, 2 + 3 + 3 + 5)));
    window.write("e\u{301}x");
    // An accent belongs to its letter.
    window.terminal.press("\x7f\x7f");
    window.until("two less", |window| window.written() == "∀ε ℝⁿ 数学");
    window.terminal.press("\x7f\x7f");
    window.until("three less", |window| window.written() == "∀ε ℝⁿ 数");
    window.write("论");
    window.terminal.press(&enter());
    window.shows("cannot answer “∀ε ℝⁿ 数论”");
}

#[test]
fn a_window_can_change_its_size_at_any_time() {
    let mut window = Window::open();
    window.send("hello");
    window.shows("Hello!");
    window.wait();
    window.send("one more");
    window.write("a draft");
    for (columns, rows) in [(60, 30), (60, 14), (34, 20), (120, 40), (100, 30)] {
        window.terminal.resize(columns, rows);
        window.until("a new picture", |window| {
            let rule = window.terminal.rows().iter().rev().find(|row| row.starts_with("───")).cloned();
            rule.is_some_and(|rule| rule.chars().count() == usize::from(columns)) && window.place().is_some()
        });
        window.terminal.listen(Duration::from_millis(200));
        let text = window.terminal.text();
        assert_eq!(window.written(), "a draft", "{columns}x{rows}:\n{text}");
        assert_eq!((text.matches("a draft").count(), text.matches("queued  one more").count()), (1, 1), "{text}");
        let (row, _) = window.place().unwrap();
        assert_eq!(window.terminal.cursor(), Some((row as u16, 9)), "{columns}x{rows}:\n{text}");
    }
    window.interrupt();
    window.shows("Stopped.");
}

#[test]
fn a_narrow_window_keeps_what_matters() {
    let mut window = Window::with(&[], (36, 16));
    let above = window.above();
    assert!(above.contains("Lemma CLI") && above.contains("Demo"), "{above}");
    window.write("/");
    window.shows("/persist");
    window.terminal.press("\x7f");
    window.send("hello");
    window.shows("Hello!");
    let rows = window.terminal.rows();
    assert!(rows.iter().all(|row| row.trim_end().chars().count() <= 36), "{rows:#?}");
}

/// Whoever scrolls up finds everything once and in its order.
#[test]
fn the_terminal_keeps_what_has_left_the_screen() {
    let mut window = Window::with(&[], (80, 16));
    let messages: Vec<_> = (0..12).map(|number| format!("message number {number}")).collect();
    for message in &messages {
        window.send(message);
        window.shows(&format!("cannot answer “{message}”"));
        // What is above the place to write for a while leaves nothing behind.
        window.write("/");
        window.shows("/persist");
        window.terminal.press("\x7f");
        window.until("no menu", |window| !window.above().contains("/persist"));
    }
    let history = window.terminal.history();
    let asked: Vec<_> = history.iter().filter_map(|row| row.strip_prefix("› message")).collect();
    let expected: Vec<_> = (0..12).map(|number| format!(" number {number}")).collect();
    assert_eq!(asked.iter().map(|row| row.trim_end()).collect::<Vec<_>>(), expected);
    for message in &messages {
        let answer = format!("cannot answer “{message}”");
        assert_eq!(history.iter().filter(|row| row.contains(&answer)).count(), 1, "{message}");
    }
    assert_eq!(history.iter().filter(|row| row.contains("Lemma CLI")).count(), 1);
    assert_eq!(history.iter().filter(|row| row.contains("───")).count(), 2);
}

#[test]
fn persist_stands_out_and_shows_what_it_may_use() {
    let mut window = Window::open();
    assert!(window.below().contains("Persist off"), "{}", window.below());
    window.send("/persist");
    window.until("Persist", |window| window.below().contains("Persist on"));
    window.send("/persist off");
    window.until("no Persist", |window| window.below().contains("Persist off"));
    window.send("/persist");
    window.wait();
    window.shows("attempt 1");
    window.shows("request 1 of 24");
    window.interrupt();
    window.shows("Stopped.");
    window.send("/persist");
    window.send(QUESTION);
    window.shows("4 requests, 2 checks, 2 attempts");
    assert!(window.below().contains("Persist off"), "{}", window.below());
}

/// What arrives in a message cannot do anything to the terminal.
#[test]
fn control_characters_are_shown_and_do_nothing() {
    let mut window = Window::open();
    window.terminal.press(&key(219, '\x1b', false));
    window.terminal.press("a\u{9b}2J\u{202e}b\u{7}c");
    window.terminal.listen(Duration::from_millis(100));
    window.terminal.press(&enter());
    window.shows("cannot answer");
    let (text, sent) = (window.terminal.text(), window.terminal.received());
    assert!(text.contains("Lemma CLI"), "{text}");
    assert!(!sent.contains('\u{9b}') && !sent.contains('\u{202e}'), "{sent:?}");
}

#[test]
fn nothing_happens_while_nothing_happens() {
    let mut window = Window::open();
    window.send("hello");
    window.shows("Hello!");
    window.terminal.listen(Duration::from_millis(500));
    assert_eq!(window.terminal.listen(Duration::from_secs(2)), 0);
}

#[test]
fn ctrl_c_clears_and_then_leaves() {
    let mut window = Window::open();
    window.write("a wrong line");
    window.interrupt();
    window.until("nothing", |window| window.written().starts_with("Try"));
    // It is not lost.
    window.terminal.press(UP);
    window.until("the line", |window| window.written() == "a wrong line");
    window.interrupt();
    window.interrupt();
    window.shows("Press Ctrl+C again or type /quit to leave.");
    window.terminal.interrupt();
    assert_eq!(window.terminal.exit(), 0);
}

#[test]
fn holding_ctrl_c_stops_and_does_not_leave() {
    let mut window = Window::open();
    window.wait();
    window.terminal.hold();
    window.shows("Stopped.");
    window.send("hello");
    window.shows("Hello!");
}

#[test]
fn a_menu_gives_the_conversation_back() {
    let mut window = Window::with(&[], (80, 16));
    for text in ["hello", "hello", "hello"] {
        window.send(text);
        window.terminal.listen(Duration::from_millis(100));
    }
    let above = window.above();
    window.write("/");
    window.until("a menu", |window| window.above() != above);
    window.terminal.press(&escape());
    window.terminal.press("\x7f");
    window.until("the conversation", |window| window.above() == above);
}

#[test]
fn a_whole_command_means_itself() {
    let mut window = Window::open();
    window.send("/persist");
    window.until("Persist", |window| window.below().contains("Persist on"));
    window.send("/persist");
    window.terminal.listen(Duration::from_millis(200));
    assert!(window.below().contains("Persist on"), "{}", window.below());
    // Whoever goes to the longer one means that.
    window.write("/persist");
    window.terminal.press(DOWN);
    window.until("a mark", |window| window.terminal.text().contains("› /persist off"));
    window.terminal.press(&enter());
    window.until("Persist", |window| window.below().contains("Persist off"));
}

#[test]
fn a_tab_is_text_except_in_a_command() {
    let mut window = Window::open();
    window.terminal.press("1\t2");
    window.until("both", |window| window.written() == "1    2");
    window.terminal.listen(Duration::from_millis(60));
    window.terminal.press(&enter());
    window.until("an answer", |window| {
        let text = window.terminal.text();
        text.contains("cannot answer “1 ") && text.contains(" 2”")
    });
}

/// On many keyboards AltGr arrives as Ctrl and Alt, also with keys that have nothing there.
#[test]
fn alt_gr_is_no_command() {
    const CTRL_ALT: u32 = 0x08 | 0x01;
    let mut window = Window::open();
    window.terminal.press(&key_with(68, '\0', CTRL_ALT));
    window.write("two words");
    for code in [87, 67, 85, 68] {
        window.terminal.press(&key_with(code, '\0', CTRL_ALT));
    }
    window.terminal.press(&key_with(81, '@', CTRL_ALT));
    window.until("the sign", |window| window.written() == "two words@");
}

#[test]
fn a_draft_outlives_what_was_there_before() {
    let mut window = Window::open();
    window.send("hello");
    window.write("a draft");
    window.terminal.press(UP);
    window.until("the earlier one", |window| window.written() == "hello");
    window.terminal.press(&enter());
    window.until("the draft", |window| {
        window.written() == "a draft" && window.terminal.text().matches("Hello!").count() == 2
    });
    // Whatever somebody makes of an earlier message is something new.
    window.terminal.press(UP);
    window.until("the earlier one", |window| window.written() == "hello");
    window.write(" again");
    window.terminal.press(DOWN);
    window.terminal.listen(Duration::from_millis(100));
    assert_eq!(window.written(), "hello again");
    window.terminal.press(UP);
    window.until("the draft", |window| window.written() == "a draft");
}

/// A key that is held down arrives again and again, and all of it was meant for the message before.
#[test]
fn holding_enter_does_not_send_a_draft() {
    let mut window = Window::open();
    window.send("hello");
    window.write("half a draf");
    window.terminal.press(UP);
    window.until("the earlier one", |window| window.written() == "hello");
    for _ in 0..30 {
        window.terminal.press(&enter());
        window.terminal.listen(Duration::from_millis(33));
    }
    window.until("the draft", |window| window.written() == "half a draf");
    assert!(!window.terminal.text().contains("cannot answer"), "{}", window.terminal.text());
    // Whoever goes on writing means the next one.
    window.write("t");
    window.terminal.press(&enter());
    window.shows("cannot answer “half a draft”");
}

#[test]
fn a_draft_waits_until_a_queued_message_is_changed() {
    let mut window = Window::open();
    window.wait();
    window.send("one");
    window.shows("queued  one");
    window.write("a draft");
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  one"));
    window.terminal.press(&enter());
    window.until("the text", |window| window.written() == "one");
    window.write(" more");
    window.terminal.press(&enter());
    window.until("the draft", |window| window.written() == "a draft" && window.above().contains("queued  one more"));
    // Whoever empties it does not want it any more.
    window.terminal.press(UP);
    window.until("a mark", |window| window.above().contains("› queued  one more"));
    window.terminal.press(&enter());
    window.until("the text", |window| window.written() == "one more");
    window.terminal.press("\x15");
    window.until("nothing", |window| window.written().is_empty());
    window.terminal.press(&enter());
    window.until("the draft", |window| window.written() == "a draft");
}

#[test]
fn an_addition_needs_a_question() {
    let mut window = Window::open();
    window.write("/now over the integers");
    window.terminal.press(&enter());
    window.until("the words", |window| {
        window.written() == "over the integers" && window.below().contains("Enter asks it")
    });
    assert!(!window.above().contains("› over the integers"), "{}", window.above());
}

#[test]
fn what_looks_like_a_key_is_not_sent_at_once() {
    let mut window = Window::open();
    let key = "sk-synthetic-0123456789abcdef";
    window.write(key);
    window.terminal.press(&enter());
    window.until("a warning", |window| window.below().contains("looks like an API key"));
    assert!(!window.terminal.text().contains("cannot answer"));
    window.interrupt();
    // As a part of this command it is gone at once.
    window.write(&format!("/login {key}"));
    window.terminal.press(&enter());
    window.until("nothing", |window| window.place().is_some() && !window.terminal.text().contains("synthetic"));
}
