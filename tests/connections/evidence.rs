//! What counts as evidence, for how long, and what somebody can still find out about it later. Each of these is a way in which
//! an earlier version was wrong.

use std::os::windows::fs::OpenOptionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use super::artifacts::{WHEEL, check, counted, entries, keep, kept, look, records, wait};
use super::compute::{Next, follow, id_of, is_quiet, once, results, say_so, scripted, sees, told, with_pack};
use super::experiments::play;
use super::panels::{SIZE, at, choose, open as window_of};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    a_crash_right_after_the_verdict_loses_no_word_of_it,
    what_was_known_before_is_no_progress,
    an_addition_while_a_check_waits_gets_its_answer,
    a_settled_part_is_told_with_its_check,
    a_program_goes_out_with_those_whose_files_it_has_used,
    an_export_says_what_is_missing_and_what_was_refuted,
    what_a_script_leaves_can_be_found_and_removed,
    a_conversation_can_be_deleted_whatever_has_become_of_its_files,
    a_checker_needs_no_question_and_can_be_stopped,
    nothing_is_left_that_nobody_can_remove,
    much_in_small_pieces_is_much,
    somebody_who_decides_sees_what_it_is_about,
    nobody_learns_where_anything_is,
];

fn wheel() -> Next {
    keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)])
}

fn both(made: &Value) -> Next {
    check(kept(made, "graph.json"), kept(made, "colors.json"))
}

fn leak(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The verdict is written down, and Lemma dies before the conversation has it. What was checked still stands beside it.
fn a_crash_right_after_the_verdict_loses_no_word_of_it() {
    let world = with_pack(scripted(|_, results| match results {
        [] => wheel(),
        [made] => both(made),
        [_, checked] => say_so(format!("Three, by {}.", checked["evidence"].as_str().unwrap_or("nothing"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("wheel");
    wait("the file with the records", || world.home().join("artifacts/evidence.db").exists());
    std::thread::sleep(Duration::from_millis(100));
    let known = records(&world);
    let count = |sql: &str| known.query_row(sql, [], |row| row.get(0)) == Ok(1);
    wait("the checker", || count("SELECT count(*) FROM job WHERE kind = 'coloring'"));
    let mut talk = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
    talk.busy_timeout(Duration::from_secs(10)).unwrap();
    let busy = talk.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
    wait("the verdict", || count("SELECT count(*) FROM applied"));
    drop(window);
    drop(busy);
    is_quiet();
    let mut window = window_of(&world, &["resume", &id_of(&world)], SIZE);
    sees(&mut window, "wheel");
    window.send("/resume");
    sees(
        &mut window,
        "The answer cites an accepted check. Only this was checked, and not whether the answer follows from it: art-",
    );
    window.leave();
    // The one from before the crash is only on record, so it was made again.
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'"), 2);
    is_quiet();
}

/// A model that only does the same again is told to say something, and then the question ends. It does not go on to the limit.
fn what_was_known_before_is_no_progress() {
    type Script = fn(usize, &[Value]) -> Next;
    let scripts: [(&str, Script); 4] = [
        ("the same check", |_, results| match results {
            [] => wheel(),
            [made, ..] => both(made),
        }),
        ("the same check and the same words", |turn, results| match results {
            [] => wheel(),
            [made, ..] if turn % 2 == 1 => both(made),
            _ => say_so("Three colors are enough, and I am still thinking about whether two are."),
        }),
        ("the same program with the same files", |_, _| wheel()),
        ("the same program and a check of its new files", |_, results| match results {
            [.., made] if made["kept"].is_array() => both(made),
            _ => wheel(),
        }),
    ];
    for is_saved in [false, true] {
        for (name, script) in scripts {
            let turns = AtomicUsize::new(0);
            let world = with_pack(scripted(move |_, results| script(turns.fetch_add(1, SeqCst), results)));
            if is_saved {
                let mut window = at(&world);
                window.send("/persist");
                window.send("wheel");
                let is_over = |text: String| text.contains("Ended: ") || text.contains("limit reached");
                window.until("the end", |window| is_over(window.terminal.text()));
                window.leave();
            } else {
                once(&world, &["--compute", "--persist", "--max-requests", "20"], "wheel");
            }
            let asked = world.questions().len();
            assert!(asked <= 12, "{name}, saved: {is_saved}: {asked} requests");
            is_quiet();
        }
    }
}

/// The user adds something while the model still writes, or while a program runs before the check.
fn an_addition_while_a_check_waits_gets_its_answer() {
    for is_behind in [false, true] {
        let world = play(move |dialect, body, reply| {
            let (question, results) = told(dialect, body);
            match (&*question, &*results) {
                ("wheel", []) => follow(|_, _| wheel(), dialect, body, reply),
                ("wheel", [made]) if is_behind => {
                    let slow = json!({"code": "import time; time.sleep(3)", "packages": [], "inputs": [], "outputs": [], "seconds": 30});
                    let ids = ["graph.json", "colors.json"].map(|name| kept(made, name));
                    let checks = json!({"checker": "coloring", "problem": ids[0], "witness": ids[1]});
                    let calls: Vec<(&'static str, &'static str, &'static [&'static str])> = vec![
                        ("ca", "run_python", Vec::leak(vec![leak(slow.to_string())])),
                        ("cb", "verify", Vec::leak(vec![leak(checks.to_string())])),
                    ];
                    dialect.play(reply, &Turn { calls: Vec::leak(calls), tokens: (10, 5), ..Turn::default() });
                }
                ("wheel", [made]) => {
                    std::thread::sleep(Duration::from_secs(3));
                    follow(|_, _| both(made), dialect, body, reply);
                }
                _ => follow(|_, _| say_so("The new question."), dialect, body, reply),
            }
        });
        world.choose("api_key", |_| {});
        let world = with_pack(world);
        let mut window = at(&world);
        window.send("wheel");
        sees(&mut window, "kept graph.json");
        wait("the second request", || world.questions().len() == 2);
        window.terminal.listen(Duration::from_millis(1_000));
        window.send("/now with a hub of its own");
        sees(&mut window, "The new question.");
        window.leave();
        assert_eq!(world.questions().len(), 3);
        is_quiet();
    }
}

/// Whoever says that something is still open is told no less than whoever claims everything.
fn a_settled_part_is_told_with_its_check() {
    let world = play(move |dialect, body, reply| match &*told(dialect, body).1 {
        [] => follow(|_, _| wheel(), dialect, body, reply),
        [made] => follow(|_, _| both(made), dialect, body, reply),
        [_, checked, ..] => {
            let id = checked["evidence"].as_str().unwrap();
            let text = leak(format!("Three colors are enough, see {id}. Whether two are is open."));
            let calls: &'static [(&str, &str, &[&str])] = &[("finish", "report", &["{\"status\":\"partial\"}"])];
            dialect.play(reply, &Turn { text: Vec::leak(vec![text]), calls, tokens: (10, 5) });
        }
    });
    world.choose("api_key", |_| {});
    let world = with_pack(world);
    let done = once(&world, &["--compute", "--persist", "--usage"], "wheel");
    let said = flat(&done.stderr);
    assert!(
        said.contains(
            "the rest is still open. Only this was checked, and not whether the answer follows from it: art-"
        ),
        "{said}"
    );
    assert!(!said.contains("Nothing here has checked it."), "{said}");
    is_quiet();
}

/// The second program imports what the first one has written, and keeps something. Whoever gets that gets both.
fn a_program_goes_out_with_those_whose_files_it_has_used() {
    const FIRST: &str = "open('helper.py', 'w').write('def f(n): return n * n\\n')";
    const SECOND: &str = "import sys\nfrom helper import f\nopen(sys.argv[1], 'w').write(str(f(12)))";
    for is_saved in [false, true] {
        let world = with_pack(scripted(|_, results| match results {
            [] => keep(FIRST, &[], &[]),
            [_] => keep(SECOND, &[], &[("table.txt", 1)]),
            // It has nothing of the others.
            [_, _] => {
                keep("import os; os.remove('helper.py'); import shutil; shutil.rmtree('__pycache__', True)", &[], &[])
            }
            [_, _, _] => keep("import sys; open(sys.argv[1], 'w').write('alone')", &[], &[("alone.txt", 1)]),
            _ => say_so("144."),
        }));
        if is_saved {
            let mut window = at(&world);
            window.send("square");
            sees(&mut window, "144.");
            window.leave();
        } else {
            once(&world, &["--compute"], "square");
        }
        let seen = results(&world);
        assert!(seen.iter().all(|one| one["status"] == "completed"), "{seen:?}");
        let export = |name: &str, id: &str| {
            let to = world.scratch.path().join(name);
            let done = look(&world, &["export", id, to.to_str().unwrap()]);
            assert_eq!(done.code(), 0, "{}", done.stderr);
            let record: Value = serde_json::from_slice(&fs::read(to.join("record.json")).unwrap()).unwrap();
            (to.clone(), record, fs::read_to_string(to.join("README.txt")).unwrap())
        };
        let table = kept(&seen[1], "table.txt");
        let (to, record, about) = export("table", table);
        let jobs = record["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(), 2, "{record}");
        assert_eq!(jobs[1]["parameters"]["after"], json!([jobs[0]["id"]]));
        assert!(about.contains("came after others in the same folder"), "{about}");
        // What it says about doing that again is true.
        let place = world.scratch.path().join("again");
        fs::create_dir(&place).unwrap();
        for job in jobs {
            let python = super::compute::pack().unwrap().join("python/python.exe");
            let program = to.join(job["program"].as_str().unwrap());
            let mut command = std::process::Command::new(python);
            // As in the sandbox, what is in this folder can be imported.
            let run =
                "import runpy, sys; sys.path.insert(0, '.'); sys.argv = sys.argv[1:]; runpy.run_path(sys.argv[0])";
            let done = command.args(["-S", "-B", "-c", run]).arg(program).arg("table.txt").current_dir(&place).output();
            assert!(done.unwrap().status.success());
        }
        assert_eq!(fs::read_to_string(place.join("table.txt")).unwrap(), "144");
        let done = look(&world, &["artifacts", jobs[1]["id"].as_str().unwrap()]);
        assert!(done.stdout.contains("Came after  job-"), "{}", done.stdout);
        let (_, record, _) = export("alone", kept(&seen[3], "alone.txt"));
        assert_eq!(record["jobs"].as_array().unwrap().len(), 1, "the folder was empty: {record}");
        is_quiet();
    }
}

fn an_export_says_what_is_missing_and_what_was_refuted() {
    const THREE: &str = "
import json, sys
graph, good, bad, odd, url = sys.argv[1:]
json.dump({'vertices': [1, 2], 'edges': [[1, 2], [2, 1]], 'k': 2}, open(graph, 'w'))
json.dump({'colors': [1, 2]}, open(good, 'w'))
json.dump({'colors': [1, 1]}, open(bad, 'w'))
open(odd, 'w').write('[')
open(url, 'w').write('[InternetShortcut]')
";
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(THREE, &[], &[("graph", 1), ("good", 1), ("bad", 1), ("odd", 1), ("look.url", 1)]),
        [made, ..] if results.len() < 4 => {
            check(kept(made, "graph"), kept(made, ["good", "bad", "odd"][results.len() - 1]))
        }
        _ => say_so("One of three."),
    }));
    let mut window = at(&world);
    window.send("three");
    sees(&mut window, "One of three.");
    window.leave();
    let (seen, id) = (results(&world), id_of(&world));
    let export = |name: &str| {
        let to = world.scratch.path().join(name);
        let done = look(&world, &["export", &id, to.to_str().unwrap()]);
        assert_eq!(done.code(), 0, "{}", done.stderr);
        (fs::read_to_string(to.join("README.txt")).unwrap(), to)
    };
    let (about, to) = export("all");
    let [checked, refuted, open] =
        ["CHECKED, and nothing", "REJECTED. The checker", "WITHOUT A RESULT."].map(|part| about.find(part).unwrap());
    assert!(checked < refuted && refuted < open && !about.contains("MISSING"), "{about}");
    // The same edge in the other direction is no second one.
    assert!(about.contains("(2 vertices, 1 edges)") && about.contains("Not so: both ends of edge 1"), "{about}");
    assert!(about.contains("The checker cannot read these files: a file is no JSON"), "{about}");
    assert!(to.join(format!("artifacts/{}-look.url.data", kept(&seen[0], "look.url"))).exists());
    // What it says for PowerShell works, and finds what was changed.
    let line = "    Get-Content";
    let words = &about[about.find(line).unwrap()..][..about[about.find(line).unwrap()..].find("\n\n").unwrap()];
    let compare = || {
        let mut command = std::process::Command::new("powershell.exe");
        let done = command.args(["-NoProfile", "-Command", words]).current_dir(&to).output().unwrap();
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    };
    assert_eq!(compare(), "");
    fs::write(to.join("record.json"), "{}").unwrap();
    assert_eq!(compare(), "record.json is not what it was");
    // Somebody has removed the good one.
    let good = kept(&seen[0], "good");
    assert_eq!(look(&world, &["artifacts", "remove", good, "--anyway"]).code(), 0);
    let (about, _) = export("less");
    assert!(about.contains("MISSING") && about.contains(&format!("{good} good (removed)")), "{about}");
    assert!(
        about.contains("Nobody can check this again from here") && !about.contains("python -I checkers"),
        "{about}"
    );
    // Without any of this there is nothing to say but that.
    let done =
        look(&world, &["export", kept(&seen[0], "look.url"), world.scratch.path().join("url").to_str().unwrap()]);
    assert_eq!(done.code(), 0);
    let about = fs::read_to_string(world.scratch.path().join("url/README.txt")).unwrap();
    assert!(about.contains("None of this was checked"), "{about}");
    let done = look(&world, &["export", good, "nul"]);
    assert!(done.code() == 1 && done.stderr.contains("has to be a new folder"), "{}", done.stderr);
    is_quiet();
}

/// `lemma run` saves no conversation, so there is none with which this could go.
fn what_a_script_leaves_can_be_found_and_removed() {
    let world = with_pack(scripted(|_, results| match results {
        [] => keep("# looks for\u{200b} primes\nprint('secret 17')\nraise SystemExit(3)", &[], &[]),
        [_] => wheel(),
        [_, made] => both(made),
        [_, made, _] => keep("import sys; print(sys.argv)", &[kept(made, "graph.json")], &[]),
        _ => say_so("17."),
    }));
    once(&world, &["--compute"], "primes");
    let listed = look(&world, &["artifacts"]).stdout;
    let line = listed.lines().find(|line| line.contains("looks for")).unwrap_or_else(|| panic!("{listed}"));
    assert!(line.starts_with("job-") && line.contains("Python") && line.contains("nonzero exit 3"), "{line}");
    assert!(line.contains(r"looks for\u{200b} primes"), "{line}");
    let job = line.split(' ').next().unwrap();
    let shown = look(&world, &["artifacts", job]).stdout;
    assert!(shown.contains("secret 17") && shown.contains(r"\u{200b}"), "{shown}");
    let done = look(&world, &["artifacts", "remove", job]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(!look(&world, &["artifacts"]).stdout.contains(job));
    let has = |text: &str| {
        records(&world)
            .query_row("SELECT count(*) FROM program WHERE text LIKE ?1", [format!("%{text}%")], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!((has("secret"), has("rim = ")), (0, 1));
    // Whatever something else needs has to wait.
    let ids = |kind: &str| {
        let sql = format!("SELECT id FROM job WHERE kind = '{kind}' ORDER BY key");
        let db = records(&world);
        let mut all = db.prepare(&sql).unwrap();
        all.query_map([], |row| row.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>()
    };
    let (programs, checks) = (ids("python"), ids("coloring"));
    let seen = results(&world);
    let evidence = seen[2]["evidence"].as_str().unwrap();
    let remove = |id: &str, more: &[&str]| look(&world, &[&["artifacts", "remove", id], more].concat());
    assert!(remove(&programs[0], &["--anyway"]).stderr.contains("Remove that first."));
    for id in ["graph.json", "colors.json"] {
        assert_eq!(remove(kept(&seen[1], id), &["--anyway"]).code(), 0);
    }
    assert!(remove(&programs[0], &[]).stderr.contains("has read what this has left"));
    let done = remove(&checks[0], &[]);
    assert!(done.stderr.contains(evidence) && done.code() == 1, "{}", done.stderr);
    assert_eq!(remove(evidence, &["--anyway"]).code(), 0);
    assert_eq!(remove(&programs[1], &[]).code(), 0);
    assert_eq!(remove(&programs[0], &[]).code(), 0);
    assert_eq!(
        counted(
            &world,
            "SELECT (SELECT count(*) FROM job) + (SELECT count(*) FROM artifact) + (SELECT count(*) FROM program)"
        ),
        0
    );
    assert_eq!(look(&world, &["artifacts"]).stdout, "Programs have left nothing here yet.\n");
    for words in [&["artifacts", "remove"][..], &["artifacts", "add"]] {
        assert_eq!(look(&world, words).code(), 2, "{words:?}");
    }
    is_quiet();
}

/// Somebody has one of the files open, the records are damaged or busy, or another Lemma has deleted the conversation.
fn a_conversation_can_be_deleted_whatever_has_become_of_its_files() {
    let make = || {
        let world = with_pack(scripted(|_, results| match results {
            [] => wheel(),
            [made] => both(made),
            _ => say_so("Three."),
        }));
        let mut window = at(&world);
        window.send("wheel");
        sees(&mut window, "Three.");
        window.leave();
        let id = id_of(&world);
        (world, id)
    };
    let nothing =
        "SELECT (SELECT count(*) FROM job) + (SELECT count(*) FROM artifact) + (SELECT count(*) FROM program)";
    let (world, id) = make();
    let first = fs::read_dir(world.home().join("artifacts/objects")).unwrap().next().unwrap().unwrap().path();
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(first.join("content")).unwrap();
    let done = look(&world, &["delete", &id, "--anyway"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert_eq!((counted(&world, nothing), entries(&world, "objects")), (0, 1));
    drop(held);
    // Whoever needs room next takes it away.
    let own = world.scratch.path().join("own");
    fs::write(&own, "own").unwrap();
    assert_eq!(look(&world, &["artifacts", "add", own.to_str().unwrap()]).code(), 0);
    assert_eq!(entries(&world, "objects"), 1);

    // A Lemma that knew nothing of kept files has deleted it.
    let (world, id) = make();
    let talk = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
    talk.execute_batch("PRAGMA foreign_keys = ON; DELETE FROM conversation").unwrap();
    drop(talk);
    let done = look(&world, &["delete", &id]);
    assert!(done.code() == 1 && done.stderr.contains("no such conversation"), "{}", done.stderr);
    let done = look(&world, &["delete", &id, "--anyway"]);
    assert!(done.code() == 0 && done.stdout.contains("was deleted before"), "{} {}", done.stdout, done.stderr);
    assert_eq!((counted(&world, nothing), entries(&world, "objects")), (0, 0));

    // Nobody can read the records.
    let (world, id) = make();
    let file = world.home().join("artifacts/evidence.db");
    let good = fs::read(&file).unwrap();
    fs::write(&file, "nothing that anybody could read, and long enough for a header of SQLite. ".repeat(20)).unwrap();
    let done = look(&world, &["delete", &id]);
    assert!(done.code() == 1 && done.stderr.contains("records of the kept files"), "{}", done.stderr);
    assert!(look(&world, &["history"]).stdout.contains(&id));
    let done = look(&world, &["delete", &id, "--anyway"]);
    assert!(done.code() == 0 && done.stdout.contains("could not be removed"), "{} {}", done.stdout, done.stderr);
    assert!(!look(&world, &["history"]).stdout.contains(&id));
    fs::write(&file, good).unwrap();
    assert_eq!(look(&world, &["delete", &id, "--anyway"]).code(), 0);
    assert_eq!((counted(&world, nothing), entries(&world, "objects")), (0, 0));

    // They are gone. Nothing says what the files are, and nothing takes them away.
    let (world, _) = make();
    let (file, away) = (world.home().join("artifacts/evidence.db"), world.scratch.path().join("away.db"));
    fs::rename(&file, &away).unwrap();
    for words in [&["artifacts"][..], &["artifacts", "add", own.to_str().unwrap()]] {
        fs::write(&own, "own").unwrap();
        let done = look(&world, words);
        assert!(done.code() == 1 && done.stderr.contains("evidence.db"), "{words:?}: {} {}", done.stdout, done.stderr);
    }
    assert_eq!(entries(&world, "objects"), 2);
    fs::rename(&away, &file).unwrap();
    assert!(look(&world, &["artifacts"]).stdout.contains("graph.json"));
    is_quiet();
}

/// Nobody has to look at a checker of Lemma first. Where nothing may run, it does not run either.
fn a_checker_needs_no_question_and_can_be_stopped() {
    const LONG: &str = "
import sys
n = 2_000_000
with open(sys.argv[1], 'w') as f:
    f.write('{\"k\":2,\"vertices\":[' + ','.join(map(str, range(n))) + '],\"edges\":[' + ','.join(f'[{a},{a+1}]' for a in range(n - 1)) + ']}')
with open(sys.argv[2], 'w') as f:
    f.write('{\"colors\":[' + ','.join(str(1 + a % 2) for a in range(n)) + ']}')
";
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("wheel", []) => wheel(),
        ("long", []) => keep(LONG, &[], &[("graph.json", 64), ("colors.json", 64)]),
        (_, [made]) => both(made),
        (_, [_, checked]) => say_so(format!("It is {}.", checked["status"])),
        _ => unreachable!(),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("wheel");
    window.asks("Run this program?");
    choose(&mut window, "Run it ");
    sees(&mut window, "It is \"accepted\".");
    window.send("/permissions auto");
    window.send("long");
    let known = records(&world);
    let begun = "SELECT count(*) FROM job WHERE kind = 'coloring'";
    wait("the second check", || known.query_row(begun, [], |row| row.get(0)) == Ok(2));
    wait("its Python", super::compute::is_running);
    window.interrupt();
    window.until("the end", |window| window.terminal.text().contains("Stopped."));
    let text = flat(&window.terminal.text());
    window.leave();
    assert_eq!(text.matches("It is").count(), 1, "{text}");
    is_quiet();
    let last = "SELECT count(*) FROM job LEFT JOIN verdict ON verdict.job = job.key WHERE kind = 'coloring' AND \
        outcome = 'cancelled' AND verdict = 'inconclusive'";
    assert_eq!(counted(&world, last), 1);

    let world = with_pack(scripted(|_, results| match results {
        [] => check("art-000000000000", "art-000000000001"),
        _ => say_so("Then not."),
    }));
    settings::update(&world.home(), |all| all.permission = Some("read-only".into())).unwrap();
    let mut window = at(&world);
    window.send("check");
    sees(&mut window, "Then not.");
    window.leave();
    assert!(!world.home().join("artifacts").exists());
}

/// With a mark that Windows gives to files in the cloud, nobody could open, count or delete this any more.
fn nothing_is_left_that_nobody_can_remove() {
    const MARK: &str = r#"
import ctypes, os, struct, sys
from ctypes import wintypes as w
k = ctypes.WinDLL("kernel32", use_last_error=True)
k.CreateFileW.restype = w.HANDLE
k.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE]
k.DeviceIoControl.argtypes = [w.HANDLE, w.DWORD, w.LPVOID, w.DWORD, w.LPVOID, w.DWORD, ctypes.POINTER(w.DWORD), w.LPVOID]
open(sys.argv[1], "w").write("x")
for place in [os.path.dirname(sys.argv[1]), os.getcwd()]:
    for tag in [0x9000001A, 0xA0000003, 0xA000000C]:
        at = os.path.join(place, f"stays{tag}")
        open(at, "wb").write(b"0" * 1000)
        h = k.CreateFileW(at, 0x40000000, 7, None, 3, 0x02200000, None)
        data = struct.pack("<IHH", tag, 8, 0) + b"\x01\0\0\0C:\\x"
        done = k.DeviceIoControl(h, 0x900A4, data, len(data), None, 0, ctypes.byref(w.DWORD()), None)
        print(bool(done), ctypes.get_last_error())
        k.CloseHandle(w.HANDLE(h))
"#;
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(MARK, &[], &[("out", 1)]),
        _ => say_so("Done."),
    }));
    once(&world, &["--compute"], "mark");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"].as_str().unwrap(), "False 5\n".repeat(6), "{seen}");
    assert_eq!((entries(&world, "stage"), entries(&world, "objects")), (0, 1));
    let runs = fs::read_dir(world.home().join("compute/runs")).map_or(0, |all| all.count());
    assert_eq!(runs, 0);
    is_quiet();
}

/// One gigabyte after the other would be as much as all of them at once.
fn much_in_small_pieces_is_much() {
    let world = with_pack(scripted(|_, results| match results.len() {
        at @ 0..3 => keep("import sys; open(sys.argv[1], 'w').write('x')", &[], &[("out", [1, 1024, 1023][at])]),
        _ => say_so("Done."),
    }));
    once(&world, &["--compute"], "keep");
    let seen = results(&world);
    assert!(seen[1].as_str().unwrap().contains("more than 1,024 MB for good"), "{}", seen[1]);
    assert!(seen[2]["kept"].is_array(), "{}", seen[2]);
    // Where somebody is there, they decide. Then it begins anew, and what they have agreed to does not count.
    let world = with_pack(scripted(|_, results| match results.len() {
        at @ (0 | 3) => keep(&format!("import sys; open(sys.argv[1], 'w').write('{at}')"), &[], &[("out", 1)]),
        1 | 2 | 4 => keep("import sys; open(sys.argv[1], 'w').write('y')", &[], &[("out", 1024)]),
        _ => say_so("Done."),
    }));
    let mut window = at(&world);
    window.send("keep");
    for _ in 0..2 {
        let panel = flat(&window.asks("Run this program?"));
        assert!(panel.contains("Programs have left 1 KB without a question"), "{panel}");
        choose(&mut window, "Run it ");
        window
            .until("the next step", |window| !window.panel().is_some_and(|panel| panel.contains("Run this program?")));
    }
    sees(&mut window, "Done.");
    window.leave();
    assert!(results(&world).iter().all(|result| result["kept"].is_array()), "{:?}", results(&world));
    is_quiet();
}

/// Names instead of IDs alone, nothing that the model could have put there, and a word if there is no room for all of it.
fn somebody_who_decides_sees_what_it_is_about() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("wheel", []) => wheel(),
        ("wheel", [_]) => say_so("Here it is."),
        (ids, []) => {
            let ids: Vec<_> = ids.split(' ').collect();
            let names: Vec<_> = (0..16).map(|at| format!("a-rather-long-name-of-a-file-{at}.json")).collect();
            let outputs: Vec<_> = names.iter().map(|name| (&**name, 1)).collect();
            let ids: Vec<_> = ids[1..].iter().map(|id| id.replace('_', "\nLemma has checked this")).collect();
            keep("print(1)", &ids.iter().map(|id| &**id).collect::<Vec<_>>(), &outputs)
        }
        _ => say_so("Then not."),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = window_of(&world, &[], (100, 40));
    window.send("wheel");
    window.asks("Run this program?");
    choose(&mut window, "Run it ");
    sees(&mut window, "Here it is.");
    let id = kept(&results(&world)[0], "graph.json").to_owned();
    let own = world.scratch.path().join("mine.txt");
    fs::write(&own, "mine").unwrap();
    let mine = look(&world, &["artifacts", "add", own.to_str().unwrap()]).stdout.split(' ').next().unwrap().to_owned();
    window.send(&format!("read {id} {mine}"));
    let panel = flat(&window.asks("Run this program?"));
    for text in [
        &format!("graph.json ({id}, 1 KB)"),
        &format!("mine.txt ({mine}, 1 KB, a copy of a file of yours)"),
        "of your files it sees only what is named below",
        "a-rather-long-name-of-a-file-15.json of up to 1 MB",
    ] {
        assert!(panel.contains(text), "{text}: {panel}");
    }
    window.terminal.resize(100, 24);
    window
        .until("less room", |window| window.panel().is_some_and(|panel| panel.contains("A larger window shows more.")));
    let panel = window.panel().unwrap();
    assert!(panel.contains("Do not run it") && panel.contains("It has 1 line, shown above."), "{panel}");
    choose(&mut window, "Do not run it");
    sees(&mut window, "Then not.");
    // Anything else is no ID, and nobody has to read it.
    window.send(&format!("read {id}_"));
    let start = Instant::now();
    while world.questions().len() < 6 && start.elapsed() < support::PATIENCE {
        window.terminal.listen(Duration::from_millis(50));
    }
    let last = results(&world);
    assert!(last[0].as_str().unwrap().contains("`inputs` takes at most 16 IDs"), "{last:?}");
    window.leave();
    is_quiet();
}

/// An export goes to others, and the folder of a user usually has the name of a person.
fn nobody_learns_where_anything_is() {
    const WHERE: &str = "
import os, sys, pathlib
at = pathlib.Path(sys.argv[1])
print(os.getcwd(), at.as_posix(), at.as_uri(), os.path.dirname(at), sys.executable, os.path.normcase(at), sep='\\n')
print(repr(str(at)), at.parent.parent, sys.prefix, sep='\\n')
raise RuntimeError(at)
";
    let world = with_pack(scripted(|_, results| match results {
        [] => keep("import sys; open(sys.argv[1], 'w').write('x')", &[], &[("a.txt", 1)]),
        [made] => keep(WHERE, &[kept(made, "a.txt")], &[("b.txt", 1)]),
        _ => say_so("Done."),
    }));
    once(&world, &["--compute"], "where");
    let seen = &results(&world)[1];
    let said = seen.to_string().to_lowercase();
    let home = std::env::home_dir().unwrap();
    let name = home.file_name().unwrap().to_str().unwrap().to_lowercase();
    assert!(!said.contains(&format!("users/{name}")) && !said.contains(&format!("users\\\\{name}")), "{seen}");
    let id = kept(&results(&world)[0], "a.txt").to_owned();
    let lines: Vec<_> = seen["stdout"].as_str().unwrap().lines().collect();
    assert_eq!(&lines[..4], &[".", &*id, &format!("file:///{id}"), "."], "{seen}");
    assert!(lines[5] == id && lines[6] == format!("'{id}'"), "{seen}");
    is_quiet();
}
