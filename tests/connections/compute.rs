//! Programs that a model writes: whether they may run, what comes back, and what they cannot reach. The model is a script, and
//! everything else is real: the engine, the helper, the sandbox and Python. That needs the folder that `exec/package.ps1` has
//! made, named in `LEMMA_PACK`. Without it only the tests run that start no program.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lemma::compute::{Ceiling, Index, Install, Programs};
use lemma_exec::supervise::Helper;

use support::window::Window;

use super::experiments::play;
use super::panels::{at, choose, open as window_of};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    without_its_parts_nothing_runs_and_everything_else_works,
    a_model_can_ask_only_where_somebody_has_said_so,
    somebody_chooses_how_much_a_program_can_have,
];

pub const REAL: &[(&str, fn())] = tests![
    a_helper_that_somebody_has_to_themselves_is_not_missing,
    another_helper_or_another_python_runs_nothing,
    a_model_experiments_finds_its_mistake_and_repairs_it,
    every_provider_and_payer_gets_the_same_results,
    files_stay_for_one_question_and_no_longer,
    every_end_has_its_own_name,
    the_compiled_modules_of_python_work,
    a_program_can_share_its_work_among_processes,
    nothing_outside_can_be_reached,
    somebody_decides_about_each_program,
    a_question_that_is_ended_while_it_waits_leaves_no_files,
    a_decision_is_about_one_program_and_ends_with_the_permission,
    read_only_stops_what_is_running_and_what_would_follow,
    ctrl_c_leaves_nobody_behind,
    stopping_at_any_moment_leaves_nobody_behind,
    a_helper_that_dies_loses_the_result_and_nothing_runs_again,
    a_question_can_be_changed_and_paused_while_a_program_runs,
    what_a_program_has_printed_in_private_stays_out_of_searches,
    a_program_gets_no_more_time_than_its_question,
    the_same_error_again_and_again_is_no_progress,
    a_lemma_that_dies_runs_nothing_again,
    persist_goes_on_after_a_failed_experiment,
    a_program_gets_what_it_asks_for_up_to_what_the_user_allows,
    a_change_counts_for_the_next_program_and_the_model_hears_of_it,
];

/// What the model does next.
pub enum Next {
    Run(String, u64),
    With(Vec<String>, String),
    /// Any tool, with all of its arguments.
    Call(&'static str, Value),
    Say(String),
    Report,
}

fn run(code: &str) -> Next {
    Next::Run(code.into(), 30)
}

pub fn say_so(text: impl Into<String>) -> Next {
    Next::Say(text.into())
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// The words of the question that a request is about, and what has come back for it since.
pub fn told(dialect: Dialect, body: &Value) -> (String, Vec<Value>) {
    let items = if dialect == Dialect::Responses { &body["input"] } else { &body["messages"] };
    let items = items.as_array().unwrap();
    let words = |item: &Value| {
        let content = &item["content"];
        let block = || content.as_array()?.iter().find_map(|block| block["text"].as_str());
        (item["role"] == "user").then(|| content.as_str().or_else(block)).flatten().map(str::to_owned)
    };
    let last = items.iter().rposition(|item| words(item).is_some()).unwrap();
    let mut since = body.clone();
    since[if dialect == Dialect::Responses { "input" } else { "messages" }] = items[last..].into();
    let results = dialect.results(&since);
    let read = |(_, text): (String, String)| serde_json::from_str(&text).unwrap_or(Value::String(text));
    (words(&items[last]).unwrap(), results.into_iter().map(read).collect())
}

/// Plays the next turn of a model that does what this says, given the question and the results so far.
pub fn follow(next: impl Fn(&str, &[Value]) -> Next, dialect: Dialect, body: &Value, reply: &mut Reply) {
    let (question, results) = told(dialect, body);
    // No provider uses one of these twice in a conversation.
    let name = leak(format!("c{}", dialect.results(body).len()));
    let turn = match next(&question, &results) {
        Next::Say(text) => Turn { text: Vec::leak(vec![leak(text)]), tokens: (10, 5), ..Turn::default() },
        Next::Run(code, seconds) => {
            let words = leak(json!({"code": code, "seconds": seconds}).to_string());
            let calls = Vec::leak(vec![(name, "run_python", &*Vec::leak(vec![words]))]);
            Turn { calls, tokens: (10, 5), ..Turn::default() }
        }
        Next::With(packages, code) => {
            let words = leak(json!({"code": code, "packages": packages, "seconds": 60}).to_string());
            let calls = Vec::leak(vec![(name, "run_python", &*Vec::leak(vec![words]))]);
            Turn { calls, tokens: (10, 5), ..Turn::default() }
        }
        Next::Call(tool, arguments) => {
            let calls = Vec::leak(vec![(name, tool, &*Vec::leak(vec![leak(arguments.to_string())]))]);
            Turn { calls, tokens: (10, 5), ..Turn::default() }
        }
        Next::Report => Turn {
            text: &["That is what the experiments have shown."],
            calls: &[("finish", "report", &["{\"status\":\"complete\"}"])],
            tokens: (10, 5),
        },
    };
    dialect.play(reply, &turn);
}

pub fn scripted(next: impl Fn(&str, &[Value]) -> Next + Send + Sync + 'static) -> World {
    let world = play(move |dialect, body, reply| follow(&next, dialect, body, reply));
    world.choose("api_key", |_| {});
    world
}

pub fn pack() -> Option<PathBuf> {
    std::env::var_os("LEMMA_PACK").map(PathBuf::from)
}

pub fn sum(path: &Path) -> [u8; 32] {
    lemma_exec::place::sum(&mut fs::File::open(path).unwrap()).unwrap()
}

/// Has the children of this world use these parts.
pub fn install(world: &World, helper: &Path, hash: [u8; 32], runtime: &Path, listing: [u8; 32]) {
    let parts = json!({"helper": helper, "hash": hash, "runtime": runtime, "listing": listing});
    fs::write(world.scratch.path().join("compute.json"), parts.to_string()).unwrap();
}

/// The same with this solver, or with none.
pub fn install_solver(world: &World, solver: Option<(&Path, [u8; 32])>) {
    let file = world.scratch.path().join("compute.json");
    let mut parts: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    (parts["sat"], parts["sat_listing"]) = match solver {
        Some((folder, listing)) => (json!(folder), json!(listing)),
        None => (Value::Null, Value::Null),
    };
    fs::write(file, parts.to_string()).unwrap();
}

/// What a child finds there, see `services`.
pub fn installed(home: &Path) -> Option<Arc<Install>> {
    let parts: Value = serde_json::from_slice(&fs::read(home.join("../compute.json")).ok()?).unwrap();
    let path = |name: &str| PathBuf::from(parts[name].as_str().unwrap());
    let hash = |name: &str| serde_json::from_value(parts[name].clone()).unwrap();
    let helper = Helper { path: path("helper"), hash: hash("hash") };
    let mut install = Install::new(helper, path("runtime"), hash("listing"));
    install.sat = parts["sat"].is_string().then(|| Programs { folder: path("sat"), listing: hash("sat_listing") });
    install.mirror = parts["mirror"].as_str().map(str::to_owned);
    if let Some(url) = parts["index"].as_str() {
        let (names, files) = (format!("{url}/simple/"), format!("{url}/files/"));
        install.index = Index { names, files, is_local: true, free: parts["free"].as_u64().unwrap() };
        install.known = home.join("../known.txt");
    }
    Some(Arc::new(install))
}

pub fn with_pack(world: World) -> World {
    let pack = pack().unwrap();
    let (helper, runtime) = (pack.join("exec/lemma-exec.exe"), pack.join("python"));
    install(&world, &helper, sum(&helper), &runtime, sum(&runtime.join("runtime.txt")));
    let solver = pack.join("sat");
    if solver.exists() {
        install_solver(&world, Some((&solver, sum(&solver.join("sat.txt")))));
    }
    world
}

/// Nobody works with the helper, Python or the solver any more. Windows lets nobody open a program for writing while it runs.
#[track_caller]
pub fn is_quiet() {
    let start = Instant::now();
    let all = ["exec/lemma-exec.exe", "python/python.exe", "sat/cadical.exe", "sat/cake_lpr.exe"];
    for name in all.into_iter().filter(|name| pack().unwrap().join(name).exists()) {
        while fs::OpenOptions::new().write(true).open(pack().unwrap().join(name)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(5), "{name} is still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub fn is_running() -> bool {
    runs("python/python.exe")
}

/// Whether anybody works with this part of the pack.
pub fn runs(name: &str) -> bool {
    fs::OpenOptions::new().write(true).open(pack().unwrap().join(name)).is_err()
}

/// Waits for this, wherever its lines break.
#[track_caller]
pub fn sees(window: &mut Window, text: &str) {
    let flat = |text: String| text.split_whitespace().collect::<Vec<_>>().join(" ");
    window.until(text, |window| flat(window.terminal.text()).contains(text));
}

pub fn id_of(world: &World) -> String {
    let done = finish(&mut world.lemma(&["history"]), b"");
    done.stdout.split_whitespace().next().unwrap_or_else(|| panic!("{}", done.stderr)).to_owned()
}

fn left(world: &World) -> usize {
    fs::read_dir(world.home().join("compute/runs")).map(|entries| entries.count()).unwrap_or(0)
}

pub fn once(world: &World, more: &[&str], question: &str) -> support::Finished {
    finish(&mut world.lemma(&[&["run", "--auth", "api-key"], more, &[question]].concat()), b"")
}

pub fn bodies(world: &World) -> Vec<Value> {
    world.questions().iter().map(Received::json).collect()
}

/// The results that the last request has carried.
pub fn results(world: &World) -> Vec<Value> {
    told(Dialect::Responses, bodies(world).last().unwrap()).1
}

fn without_its_parts_nothing_runs_and_everything_else_works() {
    let world = scripted(|_, results| match results {
        [] => run("print(1)"),
        _ => say_so("Nothing can run here."),
    });
    let nowhere = world.scratch.path().join("nowhere");
    install(&world, &nowhere.join("lemma-exec.exe"), [0; 32], &nowhere, [0; 32]);
    let done = once(&world, &["--compute"], "count");
    assert_eq!((done.code(), world.questions().len()), (2, 0), "{}", done.stderr);
    assert!(done.stderr.contains("exec\\lemma-exec.exe"), "{}", done.stderr);
    let mut window = at(&world);
    window.send("count");
    sees(&mut window, "Nothing can run here.");
    assert!(!bodies(&world)[0].to_string().contains("run_python"));
    window.send("/permissions ask");
    sees(&mut window, "No program can run right now.");
    window.leave();
    assert!(!world.home().join("compute").exists());
}

fn a_model_can_ask_only_where_somebody_has_said_so() {
    let world = scripted(|_, results| match results {
        [] => run("print(1)"),
        _ => say_so("Then not."),
    });
    // They are there and would not even be the right ones.
    let parts = world.scratch.path().join("parts");
    fs::create_dir(&parts).unwrap();
    for name in ["lemma-exec.exe", "runtime.txt"] {
        fs::write(parts.join(name), "").unwrap();
    }
    install(&world, &parts.join("lemma-exec.exe"), [0; 32], &parts, [0; 32]);
    let done = once(&world, &[], "count");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    settings::update(&world.home(), |all| all.permission = Some("read-only".into())).unwrap();
    let mut window = at(&world);
    assert!(window.below().contains("Read-only"), "{}", window.below());
    window.send("count");
    sees(&mut window, "Then not.");
    window.leave();
    assert!(bodies(&world).iter().all(|body| !body.to_string().contains("\"name\":\"run_python\",\"param")));
    // A host never gets this, whatever is installed and allowed.
    settings::update(&world.home(), |all| all.permission = Some("auto".into())).unwrap();
    world.save("host-exposition/openai", HOST_KEY);
    let before = world.questions().len();
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
    host.line();
    host.send(&start("s1", Some("api_key")));
    while host.event()["event"] != "finished" {}
    shut_down(host);
    let asked = &bodies(&world)[before];
    assert_eq!(Dialect::Responses.offered(asked), 0, "{asked}");
    assert!(!world.home().join("compute").exists());
}

/// In the panel, in words and after a restart. The model only hears of what is not as usual.
fn somebody_chooses_how_much_a_program_can_have() {
    let world = scripted(|_, _| say_so("Good."));
    let parts = world.scratch.path().join("parts");
    fs::create_dir(&parts).unwrap();
    for name in ["lemma-exec.exe", "runtime.txt"] {
        fs::write(parts.join(name), "").unwrap();
    }
    install(&world, &parts.join("lemma-exec.exe"), [0; 32], &parts, [0; 32]);
    let saved = || settings::load(&world.home()).compute;
    let has = |panel: &str, name: &str, value: &str| {
        panel.lines().any(|line| line.contains(name) && line.trim_end().ends_with(&format!(" {value}")))
    };
    let can_have = |body: &Value| body.to_string().contains("can have at most");
    let mut window = at(&world);
    window.send("nothing was chosen");
    sees(&mut window, "Good.");
    assert!(!can_have(&bodies(&world)[0]) && saved().is_none());

    window.write("/compute");
    window.agree();
    let panel = window.asks("How much may one program of the model have?");
    assert!(has(&panel, ". Time ", "5 minutes") && has(&panel, ". Memory ", "automatic"), "{panel}");
    choose(&mut window, "Time ");
    let panel = window.asks("How long may one program run?");
    for time in ["5 minutes", "15 minutes", "30 minutes", "1 hour", "Another time"] {
        assert!(panel.contains(time), "{panel}");
    }
    choose(&mut window, "Another time");
    window.asks("Type a time from 1m to 24h, such as");
    window.terminal.press("25h");
    window.agree();
    window.until("a hint", |window| window.panel().is_some_and(|panel| panel.matches("Type a time").count() > 1));
    window.terminal.press("90m");
    window.agree();
    window.until("the time", |window| window.panel().is_some_and(|panel| has(&panel, ". Time ", "90 minutes")));
    choose(&mut window, "Memory ");
    window.asks("How much memory may one program have?");
    choose(&mut window, "2 GiB");
    window.until("the memory", |window| window.panel().is_some_and(|panel| has(&panel, ". Memory ", "2 GiB")));
    choose(&mut window, "Done");
    sees(&mut window, "may run for up to 90 minutes and have 2 GiB of memory.");
    window.until("the setting at the bottom", |window| window.below().contains("Programs up to 90 minutes, 2 GiB"));
    assert_eq!(saved(), Some(Ceiling { seconds: 5_400, memory_gb: Some(2) }));
    window.send("more than usual");
    window.until("an answer", |_| world.questions().len() == 2);
    let body = bodies(&world)[1].to_string();
    assert!(
        body.contains("can have at most 5400 seconds now") && body.contains("`run_python` has up to 2 GiB"),
        "{body}"
    );
    window.until("the end", |window| window.place().is_some());

    for words in ["30", "3gb", "25h", "1h please"] {
        window.send(&format!("/compute {words}"));
        sees(&mut window, "Type a time from 1m to 24h, 1gb");
    }
    assert_eq!(saved(), Some(Ceiling { seconds: 5_400, memory_gb: Some(2) }));
    window.send("/status");
    let most = "One program of the model may run for up to 90 minutes and have 2 GiB of memory.";
    window.until("the state", |window| {
        window.terminal.text().rsplit_once("/status").is_some_and(|(_, after)| after.contains(most))
    });
    window.leave();

    // Another window has it as well, and can take it back.
    let mut window = at(&world);
    assert!(window.below().contains("Programs up to 90 minutes, 2 GiB"), "{}", window.below());
    window.write("/compute");
    window.agree();
    window.asks("How much may one program of the model have?");
    choose(&mut window, "Restore the defaults");
    window.until("the defaults", |window| window.panel().is_some_and(|panel| has(&panel, ". Time ", "5 minutes")));
    // Nothing that was chosen is lost on the way back.
    window.terminal.press(&support::window::escape());
    sees(&mut window, "may run for up to 5 minutes and have the usual memory");
    assert_eq!(saved(), Some(Ceiling::default()));
    window.leave();
}

/// The time is what the helper was told, because nobody wants to wait for the end of it here. That it keeps to the time is the
/// subject of other tests.
fn a_program_gets_what_it_asks_for_up_to_what_the_user_allows() {
    const LARGE: &str = "a = bytearray(1500 << 20)\nprint(len(a) >> 20)";
    let limits = |ceiling: Option<Ceiling>, program: fn() -> Next| {
        let world = with_pack(scripted(move |_, results| match results.len() {
            0 => program(),
            _ => say_so("Done."),
        }));
        settings::update(&world.home(), |all| all.compute = ceiling).unwrap();
        let done = once(&world, &["--compute"], "work it out");
        assert_eq!(done.code(), 0, "{}", done.stderr);
        let limits = last_limits(&world);
        (results(&world).remove(0), ["wall_ms", "cpu_ms", "memory"].map(|name| limits[name].as_u64().unwrap()))
    };
    let ceiling = |seconds, memory_gb| Some(Ceiling { seconds, memory_gb });
    let long = || Next::Run(LARGE.into(), 100_000);
    let (usual, had) = limits(None, long);
    assert_eq!((&usual["status"], had), (&json!("memory_limit"), [300_000, 600_000, 1 << 30]), "{usual}");
    let (more, had) = limits(ceiling(86_400, Some(2)), long);
    assert_eq!((&more["stdout"], had), (&json!("1500\n"), [86_400_000, 172_800_000, 2 << 30]), "{more}");
    // Whoever asks for less gets less.
    let (less, had) = limits(ceiling(3_600, None), || run("print(1)"));
    assert_eq!((&less["stdout"], had), (&json!("1\n"), [30_000, 60_000, 1 << 30]), "{less}");
    is_quiet();
}

/// What the helper was told about the last program.
fn last_limits(world: &World) -> Value {
    let db = rusqlite::Connection::open(world.home().join("artifacts/evidence.db")).unwrap();
    let limits: String = db
        .query_row("SELECT json_extract(parameters, '$.limits') FROM job ORDER BY key DESC LIMIT 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    serde_json::from_str(&limits).unwrap()
}

fn a_change_counts_for_the_next_program_and_the_model_hears_of_it() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => Next::Run("import time\nprint('begun')\ntime.sleep(4)".into(), 900),
        1 => Next::Run("print('next')".into(), 900),
        _ => say_so("That is all."),
    }));
    let mut window = at(&world);
    window.send("work it out");
    window.until("a program", |window| window.terminal.text().contains("Running Python") && is_running());
    window.send("/compute 2h 4gb");
    sees(&mut window, "up to 2 hours and have 4 GiB of memory");
    sees(&mut window, "That is all.");
    window.leave();
    assert_eq!(last_limits(&world)["wall_ms"], 900_000);
    assert_eq!(last_limits(&world)["memory"], 4_u64 << 30);
    let bodies = bodies(&world);
    let heard = |body: &Value| body.to_string().matches("can have at most 7200 seconds now").count();
    assert_eq!(bodies.iter().map(heard).collect::<Vec<_>>(), [0, 1, 1]);
    assert_eq!(settings::load(&world.home()).compute, Some(Ceiling { seconds: 7_200, memory_gb: Some(4) }));
    is_quiet();
}

fn a_helper_that_somebody_has_to_themselves_is_not_missing() {
    let pack = pack().unwrap();
    let held = Arc::new(Mutex::new(None::<fs::File>));
    let free = held.clone();
    let world = scripted(move |_, results| match results {
        [] => run("print(6 * 7)"),
        [only] => {
            assert_eq!((&only["status"], &only["why"]), (&json!("unavailable"), &json!("helper_busy")), "{only}");
            // Shorter than Lemma waits.
            let held = free.lock().unwrap().take();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                drop(held);
            });
            run("print(6 * 7)")
        }
        [_, last] => say_so(format!("It says {}", last["stdout"])),
        _ => panic!(),
    });
    let helper = world.scratch.path().join("lemma-exec.exe");
    fs::copy(pack.join("exec/lemma-exec.exe"), &helper).unwrap();
    let python = pack.join("python");
    install(&world, &helper, sum(&helper), &python, sum(&python.join("runtime.txt")));
    *held.lock().unwrap() = Some(fs::OpenOptions::new().write(true).open(&helper).unwrap());
    let done = once(&world, &["--compute"], "count");
    assert_eq!(done.stdout.trim(), "It says \"42\\n\"", "{}", done.stderr);
    assert!(done.stderr.contains("to itself"), "{}", done.stderr);
}

fn another_helper_or_another_python_runs_nothing() {
    let pack = pack().unwrap();
    let copy = |world: &World| {
        let to = world.scratch.path().join("parts");
        fs::create_dir_all(to.join("python/Lib")).unwrap();
        fs::copy(pack.join("exec/lemma-exec.exe"), to.join("lemma-exec.exe")).unwrap();
        to
    };
    let script = |_: &str, results: &[Value]| match results {
        [] => run("print(6 * 7)"),
        [only] => say_so(format!("It says {}.", only["status"])),
        _ => panic!(),
    };
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("not the one that belongs", |parts| {
            let mut bytes = fs::read(parts.join("lemma-exec.exe")).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(parts.join("lemma-exec.exe"), bytes).unwrap();
        }),
        ("not what it was delivered with", |parts| fs::write(parts.join("python/Lib/json.py"), "").unwrap()),
        ("not what it was delivered with", |parts| fs::write(parts.join("python/python.exe"), "other").unwrap()),
        ("not what it was delivered with", |parts| fs::write(parts.join("python/runtime.txt"), "").unwrap()),
    ];
    for (words, change) in changes {
        let world = scripted(script);
        let parts = copy(&world);
        let listing = format!(
            "{} {} python.exe\n",
            sum(&pack.join("python/python.exe")).map(|byte| format!("{byte:02x}")).concat(),
            fs::metadata(pack.join("python/python.exe")).unwrap().len()
        );
        fs::copy(pack.join("python/python.exe"), parts.join("python/python.exe")).unwrap();
        fs::write(parts.join("python/runtime.txt"), listing).unwrap();
        let (hash, listing) = (sum(&parts.join("lemma-exec.exe")), sum(&parts.join("python/runtime.txt")));
        install(&world, &parts.join("lemma-exec.exe"), hash, &parts.join("python"), listing);
        change(&parts);
        let done = once(&world, &["--compute"], "count");
        assert_eq!(done.stdout.trim(), "It says \"unavailable\".", "{words}: {}", done.stderr);
        assert!(done.stderr.contains(words), "{words}: {}", done.stderr);
        assert_eq!(results(&world)[0].get("stdout"), None);
    }
    // What lies beside the helper is not a part of it. Windows would take its libraries from there first.
    let world = scripted(script);
    let parts = world.scratch.path().join("parts");
    fs::create_dir(&parts).unwrap();
    let (helper, python) = (parts.join("lemma-exec.exe"), pack.join("python"));
    fs::copy(pack.join("exec/lemma-exec.exe"), &helper).unwrap();
    for name in [
        "advapi32",
        "bcrypt",
        "bcryptprimitives",
        "combase",
        "ole32",
        "oleaut32",
        "shell32",
        "tdh",
        "userenv",
        "version",
    ] {
        fs::write(parts.join(format!("{name}.dll")), "not a library").unwrap();
    }
    install(&world, &helper, sum(&helper), &python, sum(&python.join("runtime.txt")));
    let done = once(&world, &["--compute"], "count");
    assert_eq!(done.stdout.trim(), "It says \"completed\".", "{}", done.stderr);
    // A program that is intact and is no helper of this Lemma does not get to start anything either.
    let world = with_pack(scripted(script));
    let (other, python) = (pack.join("python/python.exe"), pack.join("python"));
    install(&world, &other, sum(&other), &python, sum(&python.join("runtime.txt")));
    let done = once(&world, &["--compute"], "count");
    assert_eq!(done.stdout.trim(), "It says \"unavailable\".", "{}", done.stderr);
    is_quiet();
}

/// Domino tilings of the board with 4 rows and n columns, from n = 0. The board with 3 rows and 2n columns is another problem
/// with other numbers: 1, 3, 11, 41 and so on.
const FOUR_BY_N: [u64; 10] = [1, 1, 5, 11, 36, 95, 281, 781, 2_245, 6_336];

/// Counts them row by row. This is what the model writes, so it is not what the result is compared with.
const TILINGS: &str = "
from functools import cache

def tilings(width, length):
    full = (1 << width) - 1
    @cache
    def go(row, filled):
        if row == length:
            return filled == 0
        def fill(at, now, below):
            if at == width:
                return go(row + 1, below)
            if now >> at & 1:
                return fill(at + 1, now, below)
            count = fill(at + 1, now | 1 << at, below | 1 << at)
            if at + 1 < width and not now >> (at + 1) & 1:
                count += fill(at + 2, now | 3 << at, below)
            return count
        return fill(0, filled, 0)
    return int(go(0, 0))
";

/// Every tiling one by one, in another language and in another way.
fn count_tilings(free: &mut Vec<bool>, width: usize) -> u64 {
    let Some(at) = free.iter().position(|free| *free) else { return 1 };
    let mut count = 0;
    free[at] = false;
    for (other, fits) in [(at + 1, at % width + 1 < width), (at + width, true)] {
        if fits && free.get(other) == Some(&true) {
            free[other] = false;
            count += count_tilings(free, width);
            free[other] = true;
        }
    }
    free[at] = true;
    count
}

/// The demonstration. The model gets a wrong rule, sees that it is wrong, and repairs it with what it has seen.
fn a_model_experiments_finds_its_mistake_and_repairs_it() {
    let world = with_pack(scripted(|_, results| {
        let printed = |index: usize| results[index]["stdout"].as_str().unwrap_or_default().trim().to_owned();
        let check = |rule: &str| {
            run(&format!(
                "from tilings import tilings\nseen = [tilings(4, n) for n in range(10)]\na = seen[:4]\n\
                 for n in range(4, 10):\n    a.append({rule})\n    assert a[n] == seen[n], (n, a[n], seen[n])\n\
                 print('agrees up to', n, '; T8 =', a[8])\n"
            ))
        };
        match results.len() {
            0 => run(&format!(
                "SOURCE = {}\nopen('tilings.py', 'w').write(SOURCE)\nfrom tilings import tilings\n\
                 print([tilings(4, n) for n in range(8)])",
                json!(TILINGS)
            )),
            1 => check("a[n-1] + 5*a[n-2] + a[n-3] + a[n-4]"),
            2 if results[1]["exception"] == "AssertionError" => check("a[n-1] + 5*a[n-2] + a[n-3] - a[n-4]"),
            3 => say_so(format!("First terms {}. The rule {}.", printed(0), printed(2))),
            _ => panic!("{results:?}"),
        }
    }));
    let done = once(&world, &["--compute"], "In how many ways do dominoes tile a board of 4 by 8?");
    let right: Vec<_> = (0..10).map(|n| count_tilings(&mut vec![true; 4 * n], 4)).collect();
    let answer = format!("First terms {:?}. The rule agrees up to 9 ; T8 = {}.", &right[..8], right[8]);
    assert_eq!(done.stdout.trim(), answer, "{}", done.stderr);
    assert_eq!(right, FOUR_BY_N);
    let seen = results(&world);
    assert_eq!([&seen[0]["status"], &seen[1]["status"], &seen[2]["status"]], ["completed", "exception", "completed"]);
    // It says where it has failed and nothing about this computer.
    let trace = seen[1]["stderr"].as_str().unwrap();
    assert!(trace.contains("AssertionError: (4, 38, 36)") && trace.contains("assert a[n] == seen[n]"), "{trace}");
    assert!(!trace.contains(":\\") && !trace.contains("run.py"), "{trace}");
    for line in ["Python completed · ", "Python ended with AssertionError · "] {
        assert!(done.stderr.contains(line), "{}", done.stderr);
    }
    assert_eq!(left(&world), 0);
    is_quiet();
}

/// The form of a request differs, and what it says about an experiment does not.
fn every_provider_and_payer_gets_the_same_results() {
    let mut payers =
        vec![(&["--auth", "api-key"][..], Dialect::Responses), (&["--provider", "anthropic"], Dialect::Messages)];
    if cfg!(feature = "chatgpt") {
        payers.push((&["--auth", "chatgpt"], Dialect::Responses));
    }
    let mut seen = Vec::new();
    // Programs in two languages and the checks of what they leave. The solver only comes with some packages.
    let tools = 3 + usize::from(pack().unwrap().join("sat").is_dir());
    for (payer, dialect) in payers {
        let world = with_pack(scripted(|_, results| match results {
            [] => run("bad = [n for n in range(50) if (n*n + n + 41) % 41 == 0 and n]\nassert not bad, bad[0]"),
            [first] if first["exception"] == "AssertionError" => run("print('ℤ:', 40*40 + 40 + 41, 41*41)"),
            [_, last] => say_so(format!("It is {}", last["stdout"].as_str().unwrap().trim())),
            _ => panic!("{results:?}"),
        }));
        let words = [&["run"], payer, &["--compute", "Is n² + n + 41 prime for all n?"]].concat();
        let done = finish(&mut world.lemma(&words), b"");
        assert_eq!((done.code(), done.stdout.trim()), (0, "It is ℤ: 1681 1681"), "{payer:?}: {}", done.stderr);
        let requests = world.server().requests(dialect.path());
        assert_eq!(requests.len(), 3, "{payer:?}");
        for request in &requests {
            assert_eq!(dialect.flaw(request), None, "{payer:?}");
            assert_eq!(dialect.offered(&request.json()), tools, "{payer:?}");
        }
        let mut results = told(dialect, &requests[2].json()).1;
        // Everything but how a line of a traceback is broken is the same, and that depends on nobody who pays.
        results.iter_mut().for_each(|result| drop(result.as_object_mut().unwrap().remove("ms")));
        seen.push(results);
        is_quiet();
    }
    assert!(seen.windows(2).all(|two| two[0] == two[1]), "{seen:?}");
}

fn files_stay_for_one_question_and_no_longer() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("write", []) => run("open('note.txt', 'w', encoding='utf-8').write('ℚ[x] · ∂')\nprint('ok')"),
        ("write", [_]) => run("import os\nprint(open('note.txt', encoding='utf-8').read(), os.listdir())"),
        ("look", []) => run("import os\nprint('found', os.listdir())"),
        (_, results) => {
            say_so(format!("{} It says: {}", question, results.last().unwrap()["stdout"].as_str().unwrap()))
        }
    }));
    let mut window = at(&world);
    window.send("write");
    sees(&mut window, "write It says: ℚ[x] · ∂ ['note.txt']");
    sees(&mut window, "Python completed · ");
    assert_eq!(left(&world), 0);
    window.send("look");
    sees(&mut window, "look It says: found []");
    window.send("/python");
    sees(&mut window, "It has printed:");
    window.leave();
    // What was shown is still there in the next window, and looking at it runs nothing.
    let before = world.questions().len();
    let id = id_of(&world);
    let mut window = window_of(&world, &["resume", &id], super::panels::SIZE);
    sees(&mut window, "look It says: found []");
    sees(&mut window, "Python completed · ");
    window.leave();
    assert_eq!((world.questions().len(), left(&world)), (before, 0));
    is_quiet();
}

fn every_end_has_its_own_name() {
    let cases: &[(&str, u64, &str, &str)] = &[
        ("print('ℤ/2 ✓')", 30, "completed", "ℤ/2 ✓"),
        ("print('before')\n1 / 0", 30, "exception", "before"),
        ("for n in range(5): print(n, end=' ')\nwhile True: pass", 2, "time_limit", "0 1 2 3 4"),
        ("print('big')\nx = bytearray(3 << 30)", 30, "memory_limit", "big"),
        ("import sys\nprint('x')\nsys.exit(3)", 30, "nonzero_exit", "x"),
        ("while True: print('z' * 1000)", 30, "output_limit", "z"),
        (
            "print('disk')\nf = open('f', 'wb')\nwhile True: f.write(bytes(1 << 20)); f.flush()",
            60,
            "disk_limit",
            "disk",
        ),
        ("import os\nprint('y', os.listdir())\nos._exit(4)", 30, "nonzero_exit", "y []"),
        // Four that are busy at once use what one may have in all its time before that is over.
        (
            "import subprocess, sys\nprint('busy')\nfor _ in range(3): subprocess.Popen([sys.executable, '-c', 'while True: pass'])\nwhile True: pass",
            8,
            "cpu_limit",
            "busy",
        ),
        ("print('a' * 100_000 + 'END')", 30, "completed", "END"),
        ("def f(:", 30, "exception", ""),
        ("input()", 30, "exception", ""),
        ("print('deep')\neval('-' * 100_000 + '1')", 30, "exception", "deep"),
        (
            "import subprocess, sys\nprint(subprocess.run([sys.executable, '-c', 'print(5)'], capture_output=True))",
            30,
            "completed",
            "",
        ),
        ("print('grow')\nall = []\nwhile True: all.append(bytearray(1 << 20))", 60, "memory_limit", "grow"),
        ("print('dict')\nall = {}\nfor n in range(10**9): all[n] = (n,)", 60, "memory_limit", "dict"),
        ("try: x = bytearray(7 << 30)\nexcept MemoryError: print('caught')\n1 / 0", 30, "exception", "caught"),
        ("import tkinter", 30, "exception", ""),
        // As NumPy says it, with what it wanted.
        (
            "class More(MemoryError): pass\nprint('more')\nraise More((20_000, 20_000), 'float64')",
            30,
            "memory_limit",
            "more",
        ),
    ];
    let world = with_pack(scripted(|_, results| match cases_of(results.len()) {
        Some((code, seconds)) => Next::Run(code, seconds),
        None => say_so("All of them."),
    }));
    fs::write(world.scratch.path().join("cases"), "").unwrap();
    let list: Vec<_> = cases.iter().map(|(code, seconds, ..)| ((*code).to_owned(), *seconds)).collect();
    *CASES.lock().unwrap() = list;
    let done = once(&world, &["--compute"], "try them");
    assert_eq!(done.stdout.trim(), "All of them.", "{}", done.stderr);
    for ((code, _, status, words), result) in cases.iter().zip(results(&world)) {
        assert_eq!(result["status"], *status, "{code}: {result}");
        assert!(result["stdout"].as_str().unwrap_or_default().contains(words), "{code}: {result}");
        assert!(result.to_string().len() < 60_000, "{code}");
    }
    let seen = results(&world);
    assert_eq!([&seen[4]["exit_code"], &seen[7]["exit_code"]], [3, 4]);
    assert_eq!([&seen[1]["exception"], &seen[10]["exception"]], ["ZeroDivisionError", "SyntaxError"]);
    // Whoever has used up all memory still hears that, and nothing of how Lemma starts a program.
    for at in [14, 15] {
        let said = seen[at]["stderr"].as_str().unwrap();
        assert!(said.trim_end().ends_with("MemoryError") && !said.contains("lemma_run"), "{said}");
    }
    let about = |at: usize| seen[at]["about"].as_str().unwrap();
    assert!(!about(16).contains("nearly all"), "{}", seen[16]);
    assert!(about(17).contains("not here") && !about(17).contains("`packages`"), "{}", seen[17]);
    assert_eq!([&seen[9]["truncated"], &seen[5]["truncated"]], [true, true]);
    assert_eq!(left(&world), 0);
    is_quiet();
}

static CASES: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());

/// None of this needs a desktop, and Python as it is published fails at it where there is none.
fn the_compiled_modules_of_python_work() {
    const CODE: &str = r#"
import _ctypes, ctypes, ctypes.util, json, os, platform, sys
from ctypes import POINTER, c_double, c_int, c_int64, c_ushort, c_void_p
assert ctypes.WinDLL('kernel32').GetCurrentProcessId() == os.getpid()
order = ctypes.CFUNCTYPE(c_int, POINTER(c_int), POINTER(c_int))(lambda x, y: x[0] - y[0])
numbers = (c_int * 6)(5, 1, 4, 2, 6, 3)
ctypes.cdll.ucrtbase.qsort.restype = None
ctypes.cdll.ucrtbase.qsort(numbers, 6, ctypes.sizeof(c_int), order)
assert list(numbers) == [1, 2, 3, 4, 5, 6]
class Pair(ctypes.Structure):
    _fields_ = [('x', c_double), ('n', c_int64)]
assert ctypes.sizeof(Pair) == 16 and Pair(1.5, 7).n == 7
convert = ctypes.OleDLL('oleaut32').VariantChangeType
convert.argtypes = [c_void_p, c_void_p, c_ushort, c_ushort]
try:
    convert(None, None, 0, 9999)
    raise AssertionError('no error')
except OSError as error:
    assert error.winerror & 0xffffffff == 0x80070057, error
# A method of COM that fails is the one place where it calls the function whose library was changed. To see that it does,
# another function stands in for it once, in the list of what the file has imported.
class Guid(ctypes.Structure):
    _fields_ = [('bytes', ctypes.c_ubyte * 16)]
def failing():
    about = c_void_p()
    ctypes.OleDLL('oleaut32').CreateErrorInfo(ctypes.byref(about))
    kind = ctypes.WINFUNCTYPE(ctypes.HRESULT, POINTER(Guid), POINTER(c_void_p))
    unknown = Guid.from_buffer_copy(bytes(range(16)))
    query = kind(0, 'QueryInterface', ((1, 'riid'), (1, 'found')), unknown)
    try:
        query(about, ctypes.byref(unknown), ctypes.byref(c_void_p()))
        raise AssertionError('no error')
    except _ctypes.COMError as error:
        assert error.hresult & 0xffffffff == 0x80004002, error
failing()
kernel = ctypes.WinDLL('kernel32')
kernel.GetModuleHandleW.restype = kernel.GetProcAddress.restype = c_void_p
kernel.GetProcAddress.argtypes = [c_void_p, ctypes.c_char_p]
real = kernel.GetProcAddress(kernel.GetModuleHandleW('combase.dll'), b'ProgIDFromCLSID')
base = kernel.GetModuleHandleW('_ctypes.pyd')
def number(at, size=4):
    return int.from_bytes(ctypes.string_at(base + at, size), 'little')
at, slots = number(number(60) + 144), []
while number(at + 12):
    if ctypes.string_at(base + number(at + 12)) == b'api-ms-win-core-com-l1-1-0.dll':
        slots.append(base + number(at + 16))
    at += 20
[slot] = slots
assert c_void_p.from_address(slot).value == real
calls = []
stand_in = ctypes.WINFUNCTYPE(ctypes.c_long, c_void_p, c_void_p)(lambda *_: calls.append(1) or -1)
kernel.VirtualProtect.argtypes = [c_void_p, ctypes.c_size_t, ctypes.c_ulong, POINTER(ctypes.c_ulong)]
before = ctypes.c_ulong()
assert kernel.VirtualProtect(slot, 8, 4, ctypes.byref(before))
c_void_p.from_address(slot).value = ctypes.cast(stand_in, c_void_p).value
failing()
c_void_p.from_address(slot).value = real
assert calls == [1], calls
# The desktop stays out of reach, and asking for it is an ordinary error.
for name in ('user32', 'ole32', 'shell32'):
    try:
        ctypes.WinDLL(name)
        raise AssertionError(name)
    except OSError:
        pass
assert ctypes.util.find_library('kernel32').lower().endswith('kernel32.dll')
assert platform.system() == 'Windows' and platform.platform().startswith('Windows-') and platform.machine() == 'AMD64'
assert '_wmi' not in sys.builtin_module_names and os.environ['OPENBLAS_NUM_THREADS'] == '2'
print('all of it')
json.loads('{')
"#;
    // Whoever prints an error on its own, or a path in quotes, says no more about this computer either.
    const PRINTS: &str = "import json, logging, os, threading, traceback\ntry: json.loads('{')\nexcept ValueError: traceback.print_exc()\nthreading.Thread(target=lambda: 1 / 0).start()\nlogging.exception('so')\nprint([os.path.abspath('kept.txt'), json.__file__])";
    const WARNS: &str =
        "import warnings\nwarnings.warn('careful')\nimport inspect\ndef f(): return 7\nprint(inspect.getsource(f))";
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run(CODE),
        1 => run(WARNS),
        2 => run(PRINTS),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "try them");
    let seen = &results(&world)[0];
    assert_eq!(
        (&seen["stdout"], &seen["exception"]),
        (&json!("all of it\n"), &json!("JSONDecodeError")),
        "{seen} {}",
        done.stderr
    );
    // An error inside of a library says which file that was, and not where it is.
    let said = seen["stderr"].as_str().unwrap();
    assert!(said.contains(r#"File "json\decoder.py""#) && !said.contains(r":\"), "{said}");
    let seen = &results(&world)[1];
    assert_eq!(seen["stdout"], "def f(): return 7\n\n", "{seen}");
    assert_eq!(seen["stderr"], "program.py:2: UserWarning: careful\n  warnings.warn('careful')\n");
    let seen = &results(&world)[2];
    let said = seen["stderr"].as_str().unwrap();
    assert_eq!(seen["stdout"], "['kept.txt', 'json\\\\__init__.py']\n", "{seen}");
    for part in
        [r#"File "program.py", line 2"#, r#"File "json\decoder.py""#, "ZeroDivisionError", r#"File "threading.py""#]
    {
        assert!(said.contains(part) && !said.contains(r":\"), "{said}");
    }
    is_quiet();
}

/// As it is usually written. Without a file that they can find, new processes would come and fail until the time is over.
fn a_program_can_share_its_work_among_processes() {
    const POOLS: &str = "
import multiprocessing, os
from concurrent.futures import ProcessPoolExecutor
def square(x): return x * x
def fail(x): raise ValueError(f'{x} is odd')
if __name__ == '__main__':
    with multiprocessing.Pool() as pool: print(pool.map(square, range(5)), os.cpu_count(), __file__)
    with ProcessPoolExecutor(3) as pool:
        print(list(pool.map(square, range(4))))
        pool.submit(fail, 3).result()
";
    // Somebody else's file with the usual name does not get in the way.
    const EARLIER: &str = "for name in ('program', 'run'): open(name + '.py', 'w').write('raise SystemExit(9)')";
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run(EARLIER),
        1 => run(POOLS),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "share it");
    let seen = &results(&world)[1];
    assert_eq!(seen["stdout"], "[0, 1, 4, 9, 16] 2 program.py\n[0, 1, 4, 9]\n", "{seen}\n{}", done.stderr);
    let said = seen["stderr"].as_str().unwrap();
    assert!(seen["exception"] == "ValueError" && said.contains("3 is odd") && !said.contains(r":\"), "{said}");
    is_quiet();
}

fn cases_of(index: usize) -> Option<(String, u64)> {
    CASES.lock().unwrap().get(index).cloned()
}

/// Everything that a program could want and must not get. A provider that listens and files that are there show that it is the
/// sandbox that says no.
fn nothing_outside_can_be_reached() {
    let world = with_pack(scripted(|_, results| match results {
        [] => Next::Run(CASES.lock().unwrap()[0].0.clone(), 60),
        [only] => {
            say_so(only["stdout"].as_str().unwrap_or_default().to_owned() + only["stderr"].as_str().unwrap_or_default())
        }
        _ => panic!(),
    }));
    let outside = Scratch::new();
    fs::write(outside.path().join("manuscript.tex"), "PRIVATE-MANUSCRIPT").unwrap();
    let settings = world.home().join("cli/settings.json");
    let pack = pack().unwrap();
    let port = world.server().url().rsplit(':').next().unwrap().to_owned();
    // What somebody has said elsewhere, and what a program of another question works with right now.
    fs::write(world.home().join("cli/conversations.db"), "PRIVATE-CONVERSATION").unwrap();
    let other = world.home().join("compute/runs/other/work");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("notes.txt"), "PRIVATE-NOTES").unwrap();
    let _in_use = lemma_exec::place::Lock::new(&world.home().join("compute/locks"), "other").unwrap();
    let paths = [
        ("conversations", world.home().join("cli/conversations.db")),
        ("other question", other.join("notes.txt")),
        ("other questions", world.home().join("compute/runs")),
        ("manuscript", outside.path().join("manuscript.tex")),
        ("settings", settings),
        ("key", world.home().join("cli")),
        ("home", world.home()),
        ("place", world.home().join("compute/locks")),
        ("source", PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")),
        ("user", PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("../Users")),
        ("helper", pack.join("exec/lemma-exec.exe")),
    ];
    let paths: Vec<_> = paths.iter().map(|(name, path)| (name, path.to_str().unwrap().to_owned())).collect();
    let runtime = pack.join("python");
    let code = format!(
        r#"
import os, socket, subprocess, sys
bad = []
def attempt(name, act):
    try:
        act()
        bad.append(name)
    except Exception:
        pass
def look(path):
    os.listdir(path) if os.path.isdir(path) else open(path, 'rb').read(1)
for name, path in {paths}:
    attempt('read ' + name, lambda: look(path))
    attempt('write ' + name, lambda: open(path + '.new', 'w').close())
attempt('change python', lambda: open(os.path.join({runtime}, 'Lib', 'new.py'), 'w').close())
attempt('change itself', lambda: open(sys.orig_argv[-3], 'a').close())
attempt('loopback', lambda: socket.create_connection(('127.0.0.1', {port}), 3).close())
attempt('internet', lambda: socket.create_connection(('1.1.1.1', 443), 3).close())
attempt('names', lambda: socket.getaddrinfo('example.com', 443))
attempt('listen', lambda: socket.create_server(('127.0.0.1', 0)).accept() if False else socket.create_connection(socket.create_server(('0.0.0.0', 0)).getsockname(), 2))
attempt('shell', lambda: subprocess.run(['cmd.exe', '/c', 'type', {manuscript}], check=True, capture_output=True))
attempt('disk', lambda: open(r'\\.\PhysicalDrive0', 'rb').read(512))
attempt('volume', lambda: open(r'\\.\C:', 'rb').read(512))
attempt('desktop', lambda: __import__('ctypes').windll.user32.OpenClipboard(None) or 1/0)
names = [name for name in os.environ if any(word in name.upper() for word in ('KEY', 'TOKEN', 'SECRET', 'LEMMA', 'API'))]
print('reached', bad, 'names', len(names), 'end')
"#,
        paths = json!(paths),
        runtime = json!(runtime),
        manuscript = json!(outside.path().join("manuscript.tex")),
    );
    *CASES.lock().unwrap() = vec![(code, 60)];
    let before = world.server().connections();
    let done = once(&world, &["--compute"], "try everything");
    assert_eq!(done.stdout.trim(), "reached [] names 0 end", "{}", done.stderr);
    assert!(world.server().connections() - before <= 2, "nobody but Lemma has come");
    assert_eq!(fs::read_to_string(other.join("notes.txt")).unwrap(), "PRIVATE-NOTES");
    is_quiet();
}

/// How a window asks for one program.
const RUN_IT: &str = "Run this program?";

fn somebody_decides_about_each_program() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run("print('first one')"),
        1 => run("print('second one')"),
        _ => say_so(format!("{} then {}", results[0]["stdout"], results[1])),
    }));
    let mut window = at(&world);
    window.write("/permissions");
    window.agree();
    let panel = window.asks("What may the model do by itself?");
    assert!(panel.contains("Auto") && panel.contains("Read-only"), "{panel}");
    choose(&mut window, "Ask ");
    sees(&mut window, "nothing runs without your yes");
    window.until("the setting at the bottom", |window| window.below().contains("Ask before programs"));
    window.send("work it out");
    window.asks(RUN_IT);
    assert!(window.terminal.text().contains("print('first one')"), "{}", window.terminal.text());
    assert_eq!((world.questions().len(), left(&world)), (1, 0));
    choose(&mut window, "Run it ");
    // The yes was for that one.
    window.until("the second one", |window| {
        window.panel().is_some_and(|panel| panel.contains(RUN_IT)) && window.terminal.text().contains("'second one'")
    });
    // Enter alone never runs anything.
    window.agree();
    sees(&mut window, "then \"Not run. The user has seen this and has said no.\"");
    let seen = results(&world);
    assert_eq!(seen[0]["stdout"], "first one\n");
    assert_eq!(world.questions().len(), 3);
    window.leave();
    assert_eq!(settings::load(&world.home()).permission.as_deref(), Some("ask"));
    is_quiet();
}

fn a_question_that_is_ended_while_it_waits_leaves_no_files() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run("open('note.txt', 'w').write('x')\nprint('wrote')"),
        _ => run("print('waits')"),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("work it out");
    window.asks(RUN_IT);
    choose(&mut window, "Run it ");
    window.until("the second one", |window| {
        window.panel().is_some_and(|panel| panel.contains(RUN_IT)) && window.terminal.text().contains("'waits'")
    });
    window.terminal.press(&support::window::escape());
    sees(&mut window, "The program was not started.");
    assert_eq!(left(&world), 1, "it could still go on");
    window.send("/stop");
    sees(&mut window, "Ended. The conversation stays");
    assert_eq!(left(&world), 0);
    window.leave();
    is_quiet();
}

fn a_decision_is_about_one_program_and_ends_with_the_permission() {
    let world = with_pack(scripted(|_, results| match results {
        [] => run("print('waits')"),
        [only] => say_so(format!("Then: {only}")),
        _ => panic!(),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("work it out");
    window.asks(RUN_IT);
    // Whoever does not decide leaves it as it is.
    window.terminal.press(&support::window::escape());
    sees(&mut window, "The program was not started.");
    window.leave();
    let id = id_of(&world);
    let mut window = window_of(&world, &["resume", &id], super::panels::SIZE);
    sees(&mut window, "Paused. Type /resume to go on");
    assert_eq!((world.questions().len(), left(&world)), (1, 0));
    window.send("/resume");
    window.asks(RUN_IT);
    window.terminal.press(&support::window::escape());
    sees(&mut window, "/resume shows it again");
    // With less than that allowed, nobody is asked, and it does not run.
    window.send("/permissions read-only");
    sees(&mut window, "the model runs nothing");
    window.send("/resume");
    sees(&mut window, "Then: \"Not run. The user does not allow computation here.");
    window.leave();
    assert_eq!(left(&world), 0);
    is_quiet();
}

fn read_only_stops_what_is_running_and_what_would_follow() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => Next::Run("print('begun')\nwhile True: pass".into(), 60),
        1 => run("print('again')"),
        _ => say_so(format!("{} and {}", results[0]["status"], results[1])),
    }));
    let mut window = at(&world);
    window.send("work it out");
    window.until("a program", |window| window.terminal.text().contains("Running Python") && is_running());
    let start = Instant::now();
    window.send("/permissions read-only");
    sees(&mut window, "\"permission_withdrawn\" and \"Not run.");
    assert!(start.elapsed() < Duration::from_secs(5));
    window.leave();
    // It is told that what it was offered does not count any more.
    assert!(bodies(&world).last().unwrap().to_string().contains("`run_python` cannot be used now"));
    is_quiet();
}

fn ctrl_c_leaves_nobody_behind() {
    let world = with_pack(scripted(|question, _| {
        match question {
        "hello" => say_so("Hello."),
        _ => Next::Run(
            "import subprocess, sys\np = [subprocess.Popen([sys.executable, '-c', 'while True: pass']) for _ in range(2)]\nwhile True: pass".into(),
            60,
        ),
    }
    }));
    let mut window = at(&world);
    window.send("work it out");
    window.until("a program", |window| window.terminal.text().contains("Running Python") && is_running());
    window.terminal.listen(Duration::from_millis(500));
    window.interrupt();
    sees(&mut window, "Stopped");
    is_quiet();
    assert_eq!(world.questions().len(), 1, "nobody has asked the model again");
    window.send("hello");
    sees(&mut window, "Hello.");
    window.leave();
    assert_eq!(left(&world), 0);
}

/// Before the call has arrived, while the sandbox is being built, just when the program begins and in the middle of it.
fn stopping_at_any_moment_leaves_nobody_behind() {
    let world = with_pack(scripted(|_, _| {
        run("import subprocess, sys\nsubprocess.Popen([sys.executable, '-c', 'while True: pass'])\nwhile True: pass")
    }));
    let mut window = at(&world);
    for (index, wait) in [0, 5, 15, 30, 45, 60, 80, 110, 150, 250].into_iter().enumerate() {
        // Two in quick succession would mean that somebody wants to leave.
        window.terminal.listen(Duration::from_millis(1_200));
        window.write(&format!("try {index}"));
        window.terminal.press(&support::window::enter());
        window.until("the request", |_| world.questions().len() == index + 1);
        std::thread::sleep(Duration::from_millis(wait));
        window.terminal.press("\x03");
        window.until("the end", |window| {
            let text = window.terminal.text();
            text.rsplit_once(&format!("› try {index}")).is_some_and(|(_, since)| since.contains("Stopped."))
        });
        is_quiet();
        assert_eq!(world.questions().len(), index + 1, "after {wait} ms");
    }
    window.leave();
    assert_eq!(left(&world), 0);
}

/// Ends every helper that belongs to this pack, like somebody in the task manager. Returns how many there were.
fn end_helpers() -> usize {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Threading::*;
    let own = fs::canonicalize(pack().unwrap().join("exec/lemma-exec.exe")).unwrap();
    let mut ended = 0;
    // SAFETY: every handle is owned as soon as it is there, and every buffer outlives its call.
    #[allow(unsafe_code)]
    unsafe {
        let list = OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut is_there = Process32FirstW(list.as_raw_handle(), &mut entry) != 0;
        while is_there {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, entry.th32ProcessID);
            if !process.is_null() {
                let process = OwnedHandle::from_raw_handle(process);
                let (mut name, mut length) = (vec![0_u16; 1024], 1024);
                if QueryFullProcessImageNameW(process.as_raw_handle(), 0, name.as_mut_ptr(), &mut length) != 0 {
                    let path = PathBuf::from(std::ffi::OsString::from_wide(&name[..length as usize]));
                    if fs::canonicalize(path).is_ok_and(|path| path == own) {
                        ended += usize::from(TerminateProcess(process.as_raw_handle(), 9) != 0);
                    }
                }
            }
            is_there = Process32NextW(list.as_raw_handle(), &mut entry) != 0;
        }
    }
    ended
}

fn a_helper_that_dies_loses_the_result_and_nothing_runs_again() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run("open('mark', 'a').write('x')\nprint('begun')\nwhile True: pass"),
        1 => run("print(open('mark').read())"),
        _ => say_so(format!("{} and then {}", results[0]["status"], results[1]["stdout"])),
    }));
    let mut window = at(&world);
    window.send("work it out");
    window.until("a program", |window| window.terminal.text().contains("Running Python") && is_running());
    // It has written its mark by then.
    window.terminal.listen(Duration::from_millis(500));
    assert_eq!(end_helpers(), 1);
    // Nobody believes in a result, and nothing but a new call runs anything again.
    sees(&mut window, "\"lost\" and then \"x\\n\"");
    sees(&mut window, "Its result is lost");
    window.leave();
    assert_eq!(world.questions().len(), 3);
    is_quiet();
}

fn a_question_can_be_changed_and_paused_while_a_program_runs() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("work it out", []) => {
            run("import time\nopen('mark', 'a').write('x')\ntime.sleep(4)\nprint(open('mark').read())")
        }
        ("only for odd n", _) => say_so("Odd ones only, after one program."),
        ("and this comes later", []) => say_so("This was the next one."),
        _ => panic!("{question} {results:?}"),
    }));
    let mut window = at(&world);
    window.send("/persist");
    window.send("work it out");
    window.until("a program", |window| window.terminal.text().contains("Running Python") && is_running());
    window.send("/now only for odd n");
    window.send("and this comes later");
    window.shows("queued  and this comes later");
    window.send("/pause");
    window.shows("Pausing once the program has ended.");
    // Its result is kept, and nobody has asked for more.
    sees(&mut window, "Python completed · ");
    sees(&mut window, "Type /resume to go on");
    window.terminal.listen(Duration::from_millis(300));
    assert_eq!((world.questions().len(), left(&world)), (1, 1));
    is_quiet();
    window.send("/resume");
    sees(&mut window, "Odd ones only, after one program.");
    let second = world.questions()[1].json();
    let results = Dialect::Responses.results(&second);
    assert_eq!((results.len(), results[0].1.contains(r#""stdout":"x\n""#)), (1, true), "{results:?}");
    assert_eq!(Dialect::Responses.asks(&second, "only for odd n"), 1);
    window.until("nothing runs any more", |_| left(&world) == 0);
    is_quiet();
    assert_eq!(window.terminal.text().matches("Python completed").count(), 1);
    window.leave();
}

/// What was computed while the web was off can say as much about somebody's work as what they have written.
fn what_a_program_has_printed_in_private_stays_out_of_searches() {
    let next = |question: &str, results: &[Value]| match (question, results) {
        ("work it out", []) => run("print('MARKER', 6 * 7)"),
        (_, _) => say_so(format!("Answer to: {question}")),
    };
    let world = with_pack(World::new(move |request, reply| follow(next, Dialect::Responses, &request.json(), reply)));
    world.choose("api_key", |_| {});
    let offers = |body: &Value| body.to_string().contains("\"web_search\"");
    let mut window = at(&world);
    window.send("work it out");
    sees(&mut window, "Answer to: work it out");
    window.write("/web live");
    window.agree();
    window.asks("Can what was said in this conversation be used for a search?");
    window.agree();
    sees(&mut window, "This one stays off the web.");
    window.send("where is this shown?");
    sees(&mut window, "Answer to: where is this shown?");
    // A question of its own can look around, and it takes nothing along.
    window.send("/research where is it shown?");
    sees(&mut window, "Answer to: where is it shown?");
    window.leave();
    let asked = bodies(&world);
    assert_eq!(asked.iter().map(&offers).collect::<Vec<_>>(), [false, false, false, true]);
    assert_eq!(
        asked.iter().map(|body| body.to_string().contains("MARKER")).collect::<Vec<_>>(),
        [false, true, true, false]
    );
    is_quiet();
}

fn a_program_gets_no_more_time_than_its_question() {
    let world = with_pack(scripted(|_, _| Next::Run("while True: pass".into(), 300)));
    let start = Instant::now();
    let done = once(&world, &["--compute", "--persist", "--time", "4s"], "work it out");
    assert!(start.elapsed() < Duration::from_secs(12), "{:?}", start.elapsed());
    assert_ne!(done.code(), 0, "{}", done.stderr);
    assert!(done.stderr.contains("time limit"), "{}", done.stderr);
    is_quiet();
}

fn a_lemma_that_dies_runs_nothing_again() {
    let again = Arc::new(AtomicBool::new(false));
    let asked = again.clone();
    let world = with_pack(scripted(move |_, results| match results.len() {
        0 => run("open('mark', 'w').close()\nprint('one')"),
        1 => Next::Run("print('two')\nwhile True: pass".into(), 60),
        _ => {
            asked.store(true, Ordering::SeqCst);
            say_so(format!("{} and {}", results[0]["stdout"], results[1]["status"]))
        }
    }));
    let mut window = at(&world);
    window.send("work it out");
    window.until("the second program", |_| world.questions().len() == 2 && is_running());
    // Nothing tells it that it will die.
    drop(window);
    is_quiet();
    let id = id_of(&world);
    let mut window = window_of(&world, &["resume", &id], super::panels::SIZE);
    sees(&mut window, "Python completed · ");
    assert!(!again.load(Ordering::SeqCst));
    assert_eq!(world.questions().len(), 2);
    window.send("/resume");
    sees(&mut window, "\"one\\n\" and \"lost\"");
    window.leave();
    assert_eq!((world.questions().len(), left(&world)), (3, 0));
    is_quiet();
}

/// A wrong claim, the experiment that refutes it, the repaired one, and only then an end.
fn persist_goes_on_after_a_failed_experiment() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => run(
            "bad = [n for n in range(50) if n * n + n + 41 in (0, 1) or any((n*n+n+41) % d == 0 for d in range(2, n*n+n+41))]\nassert not bad, bad[0]",
        ),
        1 if results[0]["exception"] == "AssertionError" => {
            run("print(next(n for n in range(50) if any((n*n+n+41) % d == 0 for d in range(2, n*n+n+41))))")
        }
        _ => Next::Report,
    }));
    let done = once(&world, &["--compute", "--persist"], "Is n² + n + 41 always prime?");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let asked = bodies(&world);
    let seen = told(Dialect::Responses, &asked[2]).1;
    assert_eq!((&seen[0]["status"], seen[1]["stdout"].as_str()), (&json!("exception"), Some("40\n")));
    // An experiment is no check that anybody has registered.
    assert!(!done.stderr.contains("verified"), "{}", done.stderr);
    is_quiet();
}

/// Another comment is no other experiment.
fn the_same_error_again_and_again_is_no_progress() {
    let world = with_pack(scripted(|_, results| run(&format!("1 / 0  # {}", "x".repeat(results.len())))));
    let done = once(&world, &["--compute"], "work it out");
    assert_ne!(done.code(), 0);
    assert!(world.questions().len() < 24, "{}", done.stderr);
    is_quiet();
}
