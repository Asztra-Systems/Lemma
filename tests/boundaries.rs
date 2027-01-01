//! Holds a run at the exact point before a decision, changes something from outside, and lets it go on.

#[macro_use]
mod support;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lemma::cancel::Cancel;
use lemma::cancel::lock;
use lemma::connect::Connection;
use lemma::demo::{QUESTION, Script, SquareZero};
use lemma::engine::{Checked, Checker, Failure, Item, Provider, Request, Sample, Show, Tool};
use lemma::stdio::{self, Host};
use lemma::store::{self, Store};
use serde_json::{Value, json};
use support::fixture::{self, Gates, child, hold};
use support::{Host as Child, Scratch, text};

fn main() {
    std::process::exit(match fixture::role().as_deref() {
        Some("serve") => serve(),
        #[cfg(windows)]
        Some("chat") => {
            let home = std::env::var_os("LEMMA_HOME").unwrap().into();
            lemma::chat::run(
                Some(connection(Arc::new(Mutex::new(Duration::ZERO)))),
                home,
                None,
                id().as_deref(),
                None,
                None,
            )
        }
        #[cfg(windows)]
        Some("redirect") => redirect(),
        Some(role) => panic!("{role}"),
        None => {
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut tests = tests![
                stop_before_admission_prevents_the_next_attempt,
                a_deadline_before_admission_prevents_the_next_attempt,
                nothing_changes_when_nothing_happens_at_the_boundary,
                stop_before_dispatch_prevents_the_check,
                late_results_never_reach_the_host_or_the_next_run,
                a_panic_ends_its_run_and_nothing_else,
                a_host_that_never_reads_cannot_keep_the_child_alive,
            ]
            .to_vec();
            #[cfg(windows)]
            tests.extend(tests![
                persist_off_before_admission_prevents_the_next_attempt,
                queued_messages_follow_a_finished_answer,
                a_redirected_conversation_is_only_its_answers,
            ]);
            fixture::run(&tests)
        }
    });
}

static REQUESTS: AtomicU32 = AtomicU32::new(0);
static CHECKS: AtomicU32 = AtomicU32::new(0);

/// The scripted provider, held at the point named by `HOLD`: `during 2` is inside the second reply, `after 2` is
/// after it is complete and before Lemma decides what to do with it.
struct Gated {
    late_by: Arc<Mutex<Duration>>,
}

impl Provider for Gated {
    fn sample(
        &mut self,
        request: &Request<'_>,
        cancel: &Cancel,
        text: &mut dyn FnMut(Show<'_>),
    ) -> Result<Sample, Failure> {
        let number = REQUESTS.fetch_add(1, Ordering::SeqCst) + 1;
        match request.items.last() {
            Some(Item::User(prompt)) if prompt == "panic" => panic!("private words"),
            Some(Item::User(prompt)) if prompt == "flood" => {
                for number in 0.. {
                    if cancel.tripped() {
                        break;
                    }
                    // By now there is far more than a pipe can hold.
                    if number == 16 {
                        hold("flooding");
                    }
                    text(Show::Text(&"x".repeat(16_000)));
                }
            }
            _ => {}
        }
        let target = std::env::var("HOLD").unwrap_or_default();
        let mut pieces = 0;
        let sample = Script.sample(request, cancel, &mut |piece| {
            text(piece);
            pieces += 1;
            if pieces == 1 && target == format!("during {number}") {
                hold(&target);
            }
        });
        if target == format!("after {number}") {
            hold(&target);
            if std::env::var_os("LATE").is_some() {
                *lock(&self.late_by) = Duration::from_secs(3600);
            }
        }
        sample
    }
}

struct Counted;

impl Checker for Counted {
    fn tool(&self) -> Tool {
        SquareZero.tool()
    }

    fn check(&self, arguments: &str) -> Checked {
        CHECKS.fetch_add(1, Ordering::SeqCst);
        SquareZero.check(arguments)
    }
}

fn connection(late_by: Arc<Mutex<Duration>>) -> Connection {
    let provider = Box::new(Gated { late_by });
    Connection {
        name: "Fixture".into(),
        suggestion: QUESTION,
        provider,
        checker: Some(&Counted),
        ..lemma::connect::demo()
    }
}

/// The conversation that a child should open.
#[cfg(windows)]
fn id() -> Option<String> {
    std::env::args().nth(3)
}

fn serve() -> i32 {
    lemma::cli::quiet_panics();
    let late_by = Arc::new(Mutex::new(Duration::ZERO));
    let clock = late_by.clone();
    let host = Host {
        demo: true,
        auth_methods: &[],
        provider: None,
        vendor: None,
        executes: Box::new(|| false),
        open: Box::new(move |_| Ok(connection(late_by.clone()))),
        party: Box::new(|_| lemma::connect::demo().party.ok_or("internal")),
        place: Box::new(|| None),
        accounts: None,
        store: Box::new(|| {
            let home = std::path::PathBuf::from(std::env::var_os("LEMMA_HOME").unwrap());
            Store::open(&home, "demo-host", store::wall())
        }),
        clock: Arc::new(move || Instant::now() + *lock(&clock)),
        give_up: || std::process::exit(1),
    };
    let code = stdio::serve(std::io::BufReader::new(std::io::stdin()), std::io::stdout(), host);
    eprintln!("requests {} checks {}", REQUESTS.load(Ordering::SeqCst), CHECKS.load(Ordering::SeqCst));
    code
}

fn start(id: &str, prompt: &str, persist: bool) -> String {
    json!({"v": 1, "op": "start", "id": id, "prompt": prompt, "persist": persist}).to_string()
}

/// Runs the question with Persist on, held at `gate`. `change` happens while it is held.
fn held(gate: &str, environment: &[(&str, &str)], change: fn(&mut Child)) -> (Vec<Value>, String) {
    let (scratch, gates) = (Scratch::new(), Gates::new());
    let mut command = child(&scratch, "serve");
    command.env("GATES", gates.address()).env("HOLD", gate).envs(environment.iter().copied());
    let mut host = Child::start(&mut command);
    host.hello();
    host.send(&start("s1", QUESTION, true));
    let held = gates.reached(gate);
    change(&mut host);
    held.release();
    let events = host.until("finished");
    host.send(r#"{"v":1,"op":"shutdown","id":"q1"}"#);
    assert_eq!(host.event()["event"], "ack");
    let (status, stderr) = host.end();
    assert_eq!(status.code(), Some(0));
    (events, stderr.trim_end().to_owned())
}

/// Sends Stop and reads up to its acknowledgement, all before the gate opens.
fn stop(host: &mut Child) {
    host.send(r#"{"v":1,"op":"stop","id":"c1","run":"r1"}"#);
    assert_eq!(host.until("ack").last().unwrap()["state"], "stopping");
}

fn stop_before_admission_prevents_the_next_attempt() {
    let (events, work) = held("after 2", &[], stop);
    assert_eq!(events.last().unwrap()["reason"], "stopped");
    assert!(events.iter().all(|event| event["event"] != "attempt"));
    assert_eq!(work, "requests 2 checks 1");
}

fn a_deadline_before_admission_prevents_the_next_attempt() {
    let (events, work) = held("after 2", &[("LATE", "1")], |_| {});
    let end = events.last().unwrap();
    assert_eq!((&end["reason"], &end["code"]), (&json!("limit"), &json!("time")));
    assert!(events.iter().all(|event| event["event"] != "attempt"));
    assert_eq!(work, "requests 2 checks 1");
}

fn nothing_changes_when_nothing_happens_at_the_boundary() {
    let (events, work) = held("after 2", &[], |_| {});
    assert_eq!(events.last().unwrap()["reason"], "supported");
    assert_eq!(events.iter().filter(|event| event["event"] == "attempt").count(), 1);
    assert_eq!(work, "requests 4 checks 2");
}

fn stop_before_dispatch_prevents_the_check() {
    let (events, work) = held("after 1", &[], stop);
    assert_eq!(events.last().unwrap()["reason"], "stopped");
    assert!(events.iter().all(|event| event["event"] != "check"));
    assert_eq!(work, "requests 1 checks 0");
}

fn late_results_never_reach_the_host_or_the_next_run() {
    let (scratch, gates) = (Scratch::new(), Gates::new());
    let mut command = child(&scratch, "serve");
    command.env("GATES", gates.address()).env("HOLD", "during 2");
    let mut host = Child::start(&mut command);
    host.hello();
    host.send(&start("s1", QUESTION, false));
    let held = gates.reached("during 2");
    let before = host.until("text");
    assert_eq!(text(&before), "I ");
    stop(&mut host);
    // The provider now goes on as if nothing had happened and completes its reply.
    held.release();
    let after = host.until("finished");
    assert_eq!((after.len(), &after[0]["reason"]), (1, &json!("stopped")));
    assert_eq!(after[0]["seq"].as_u64(), before.last().unwrap()["seq"].as_u64().map(|seq| seq + 1));

    host.send(&start("s2", "hello", false));
    let next = host.until("finished");
    assert_eq!((next[0]["run"].as_str(), text(&next).as_str()), (Some("r2"), "Hello!"));
}

fn a_panic_ends_its_run_and_nothing_else() {
    let scratch = Scratch::new();
    let mut host = Child::start(&mut child(&scratch, "serve"));
    host.hello();
    host.send(&start("s1", "panic", false));
    let events = host.until("finished");
    let end = events.last().unwrap();
    assert_eq!((&end["reason"], &end["code"]), (&json!("failed"), &json!("internal")));
    host.send(&start("s2", "hello", false));
    assert_eq!(text(&host.until("finished")), "Hello!");
    drop(host.stdin.take());
    let (status, stderr) = host.end();
    assert_eq!(status.code(), Some(0));
    assert!(stderr.contains("internal error at") && !stderr.contains("private words"), "{stderr}");
}

#[cfg(windows)]
fn terminal(scratch: &Scratch, gates: &Gates, gate: &str) -> support::terminal::Terminal {
    let program = std::env::current_exe().unwrap();
    let home = scratch.path().join("home").to_string_lossy().into_owned();
    let environment = [("GATES", &*gates.address()), ("HOLD", gate), ("LEMMA_HOME", &home)];
    support::terminal::Terminal::start(&program, &["--child", "chat"], scratch.path(), &environment, 100)
}

#[cfg(windows)]
fn persist_off_before_admission_prevents_the_next_attempt() {
    let (scratch, gates) = (Scratch::new(), Gates::new());
    let mut terminal = terminal(&scratch, &gates, "after 2");
    terminal.prompt(0);
    terminal.press("/persist\r");
    terminal.prompt(1);
    terminal.press(&format!("{QUESTION}\r"));
    let held = gates.reached("after 2");
    terminal.press("/persist off\r");
    terminal.shows("No further attempt will start.");
    held.release();
    let end = terminal.shows("2 requests, 1 check, 1 attempt");
    assert!(end.contains("Not verified") && !end.contains("attempt 2"), "{end}");
}

#[cfg(windows)]
fn queued_messages_follow_a_finished_answer() {
    let (scratch, gates) = (Scratch::new(), Gates::new());
    let mut terminal = terminal(&scratch, &gates, "after 1");
    terminal.prompt(0);
    terminal.press("/persist\r");
    terminal.prompt(1);
    terminal.press("hello\r");
    let held = gates.reached("after 1");
    terminal.press(&format!("{QUESTION}\r"));
    terminal.shows("Queued");
    held.release();
    // Persist covered the first message only, so the queued one ends after its failed attempt.
    let end = terminal.shows("2 requests, 1 check, 1 attempt");
    assert!(end.contains("Hello!") && end.contains("Sending: Find a nonzero"), "{end}");
    assert!(!end.contains("x works."), "{end}");
}

fn a_host_that_never_reads_cannot_keep_the_child_alive() {
    let (scratch, gates) = (Scratch::new(), Gates::new());
    let mut host = Child::start_unread(child(&scratch, "serve").env("GATES", gates.address()));
    host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
    host.send(&start("s1", "flood", false));
    let held = gates.reached("flooding");
    drop(host.stdin.take());
    held.release();
    assert_eq!(support::wait(&mut host.child).code(), Some(1));
}

/// Starts the real executable with the console as its keyboard and files as its outputs.
#[cfg(windows)]
fn redirect() -> i32 {
    let create = |name: &str| std::fs::File::create(name).unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_lemma"));
    command.arg("--demo").stdout(create("out.txt"));
    if std::env::var_os("BOTH").is_some() {
        command.stderr(create("err.txt"));
    }
    command.status().unwrap().code().unwrap()
}

#[cfg(windows)]
fn a_redirected_conversation_is_only_its_answers() {
    let program = std::env::current_exe().unwrap();
    for both in [false, true] {
        let scratch = Scratch::new();
        let home = scratch.path().join("home").to_string_lossy().into_owned();
        let mut environment = vec![("LEMMA_HOME", home.as_str())];
        environment.extend(both.then_some(("BOTH", "1")));
        let arguments = ["--child", "redirect"];
        let mut terminal = support::terminal::Terminal::start(&program, &arguments, scratch.path(), &environment, 100);
        let read = |name: &str| std::fs::read_to_string(scratch.path().join(name)).unwrap_or_default();
        // Without a terminal to print on, the files are the only sign of progress.
        let until = |name: &str, text: &str| {
            let start = Instant::now();
            while !read(name).contains(text) {
                assert!(start.elapsed() < support::PATIENCE, "{name} never contained {text}");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        if !both {
            terminal.prompt(0);
        }
        terminal.press("hello\r");
        until("out.txt", "Hello!\n");
        terminal.press("/nonsense\r");
        if both {
            until("err.txt", "no such command");
        } else {
            terminal.shows("no such command");
        }
        terminal.press("/quit\r");
        assert_eq!(terminal.exit(), 0);
        assert_eq!(read("out.txt"), "Hello!\n");
        let screen = terminal.text();
        assert!(!screen.contains("Lemma CLI") && !screen.contains("Hello!"), "{screen}");
        let notes = if both { read("err.txt") } else { screen };
        assert!(notes.contains("no such command"), "{notes}");
        assert!(!both || notes.lines().all(|line| line.starts_with("lemma: ")), "{notes:?}");
        assert!(!notes.contains(['\x1b', '─', '·']), "{notes:?}");
    }
}
