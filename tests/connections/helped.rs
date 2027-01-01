//! What helpers do with programs, solvers and checkers that really run. That needs a package that was built with `-Sat`, see
//! `compute.rs` for the rest.

use std::sync::{Arc, Mutex};

use super::artifacts::{WHEEL, counted, kept, records, wait as until};
use super::compute::{id_of, is_quiet, runs, sees, with_pack};
use super::helpers::{
    LONG, Read, SIZE, Say, Who, asks, delegate, fates, follow_up, from, is_ready, say, sent, wait, world,
};
use super::panels::{choose, open as window_of};
use super::*;
use support::window::Window;

pub const REAL: &[(&str, fn())] = tests![
    a_solver_computes_alone_and_with_nothing_of_anybody_else,
    that_two_agree_settles_nothing_and_a_counterexample_does,
    an_answer_is_not_supported_by_the_check_of_somebody_else,
    a_certificate_for_another_formula_settles_nothing_whoever_brings_it,
    a_reviewer_can_find_a_counterexample_and_can_be_wrong,
    whoever_takes_a_permission_back_takes_it_from_helpers_too,
    somebody_decides_about_the_programs_of_helpers_as_well,
    nothing_runs_on_for_a_helper_that_is_over,
    a_check_that_is_made_again_waits_for_the_program_of_a_helper,
    a_solver_reads_what_the_user_has_brought_and_nothing_around_it,
    a_pause_counts_although_a_helper_has_asked,
    what_is_queued_follows_although_a_helper_has_asked,
    nobody_decides_for_a_helper_that_does_not_go_on,
];

type Call = (&'static str, Value);

fn python(code: &str, inputs: &[&str], outputs: &[&str]) -> Call {
    let outputs: Vec<_> = outputs.iter().map(|name| json!({"name": name, "megabytes": 1})).collect();
    let call = json!({"code": code, "packages": [], "inputs": inputs, "outputs": outputs, "seconds": 60});
    ("run_python", call)
}

fn verify(checker: &str, problem: &str, witness: &str) -> Call {
    ("verify", json!({"checker": checker, "problem": problem, "witness": witness}))
}

fn solve(formula: &str) -> Call {
    let limits = json!({"seconds": 60, "memory_gb": 2, "proof_megabytes": 100, "seed": 0});
    let mut wanted = json!({"formula": formula, "clauses": [], "meaning": "(v-1)*k+c: vertex v has the color c."});
    limits.as_object().unwrap().iter().for_each(|(name, value)| wanted[name] = value.clone());
    ("solve_sat", wanted)
}

/// Says nothing, and calls this.
fn call(one: Call) -> Say {
    Say(String::new(), vec![one])
}

fn alone() -> Call {
    ("delegate", json!({"role": "solver", "task": "", "files": [], "stands_alone": true}))
}

fn text<'a>(result: &'a Value, name: &str) -> &'a str {
    result[name].as_str().unwrap_or_else(|| panic!("{name}: {result}"))
}

/// The kept file with this name that somebody was given.
fn given(read: &Read, name: &str) -> String {
    let words = read.words.join("\n");
    let line = words.lines().find(|line| line.contains(&format!(": {name}, "))).unwrap_or_else(|| panic!("{words}"));
    line.split(':').next().unwrap().to_owned()
}

/// A graph with four corners of which only two are not connected, so three colors are enough and two are not.
const GRAPH: &str = "
import json, sys
json.dump({'vertices': [1, 2, 3, 4], 'edges': [[1, 2], [1, 3], [1, 4], [2, 3], [2, 4]], 'k': 3}, open(sys.argv[1], 'w'))
";

/// Tries every way to color it.
const SEARCH: &str = "
import itertools, json, sys
graph = json.load(open(sys.argv[1]))
fits = lambda colors: all(colors[a - 1] != colors[b - 1] for a, b in graph['edges'])
found = next(filter(fits, itertools.product(range(1, graph['k'] + 1), repeat=len(graph['vertices']))))
json.dump({'colors': found}, open(sys.argv[2], 'w'))
";

/// The formula for the colorings, except that the ends of an edge have to differ in every pair of colors.
const WRONG: &str = "
import json, sys
graph = json.load(open(sys.argv[1]))
n, k = len(graph['vertices']), graph['k']
var = lambda v, c: (v - 1) * k + c
colors = range(1, k + 1)
clauses = [[var(v, c) for c in colors] for v in range(1, n + 1)]
clauses += [[-var(a, c), -var(b, d)] for a, b in graph['edges'] for c in colors for d in colors]
with open(sys.argv[2], 'w', newline='\\n') as out:
    print('p cnf', n * k, len(clauses), file=out)
    for clause in clauses: print(*clause, 0, file=out)
";

const ENDLESS: &str = "
import time
print('begun', flush=True)
while True: time.sleep(0.01)
";

fn a_solver_computes_alone_and_with_nothing_of_anybody_else() {
    let secret = Arc::new(Mutex::new(String::new()));
    let place = secret.clone();
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, []) => {
            let code = "import sys\nprint('SECRET-PRINTED')\nopen(sys.argv[1], 'w').write('SECRET-CONTENT')";
            Say("SECRET-PLAN".into(), vec![python(code, &[], &["SECRET-notes.txt"])])
        }
        (Who::Lead, [made]) => {
            *place.lock().unwrap() = kept(made, "SECRET-notes.txt").to_owned();
            Say(format!("SECRET-IDEA {LONG}"), vec![alone(), wait()])
        }
        // What comes of it can be used, and its files are among that.
        (Who::Lead, [_, _, report]) => {
            assert!(text(report, "about").starts_with("Nobody has checked this."), "{report}");
            call(python("import sys\nprint(open(sys.argv[1]).read())", &[text(&report["kept"][0], "id")], &[]))
        }
        (Who::Lead, [.., last]) => say(format!("ENDED {}", last["stdout"])),
        // Even whoever knows the name of a file cannot read it.
        (Who::Solver, []) => {
            call(python("import sys\nprint(open(sys.argv[1]).read())", &[&*place.lock().unwrap()], &[]))
        }
        (Who::Solver, [_]) => {
            let foreign = place.lock().unwrap();
            call(verify("coloring", &foreign, &foreign))
        }
        (Who::Solver, [_, _]) => {
            let code = "import os, sys\nprint(sorted(os.listdir()))\nopen(sys.argv[1], 'w').write(str([d for d in range(1, 102) if 101 % d == 0]))";
            call(python(code, &[], &["divisors.txt"]))
        }
        (Who::Solver, [_, _, own]) => {
            assert!(!text(own, "stdout").contains("notes"), "{own}");
            say("It is prime: divisors.txt has 1 and 101 only.")
        }
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Is 101 prime?");
    sees(&mut window, "ENDED \"[1, 101]\\n\"");
    let solver = from(&world, Who::Solver);
    assert_eq!(solver.len(), 4);
    for body in &solver {
        assert!(!body.to_string().contains("SECRET"), "{body}");
    }
    let last = Dialect::Responses.results(solver.last().unwrap());
    assert!(last[0].1.contains("Not run") && last[1].1.contains("Not"), "{last:?}");
    // What it has made is on record as its own.
    assert_eq!(counted(&world, "SELECT count(DISTINCT conversation) FROM job"), 2);
    window.leave();
    is_quiet();
}

fn that_two_agree_settles_nothing_and_a_counterexample_does() {
    let foreign = Arc::new(Mutex::new(String::new()));
    let place = foreign.clone();
    let world = with_pack(world("auto", move |read| {
        let is_second = read.words.iter().any(|text| text == "Work it out by a search.");
        match (read.who, &read.results[read.earlier..]) {
            (Who::Lead, []) if !is_second => {
                Say(format!("CLAIM Three colors are not enough. {LONG}"), vec![alone(), wait()])
            }
            (Who::Lead, [_, report]) if !is_second => {
                assert!(text(report, "report").contains("not enough"), "{report}");
                assert!(report["accepted_by_checkers"].is_null(), "{report}");
                say("Two of us agree that three colors are not enough. FIRST-END")
            }
            (Who::Solver, _) => say("Three colors are not enough either way."),
            (Who::Lead, []) => call(python(GRAPH, &[], &["graph.json"])),
            (Who::Lead, [made]) => {
                let graph = kept(made, "graph.json");
                let task = json!({"role": "explorer", "task": "Color it.", "files": [graph], "stands_alone": false});
                Say(String::new(), vec![("delegate", task), wait()])
            }
            (Who::Lead, [_, _, report]) => {
                // Its check says something, and it is not a check of whoever leads.
                assert_eq!(report["accepted_by_checkers"].as_array().unwrap().len(), 1, "{report}");
                assert!(!report["accepted_by_checkers"].to_string().contains("\"ev-"), "{report}");
                *place.lock().unwrap() = text(&report["kept"][0], "id").to_owned();
                let graph = text(&read.results[read.earlier]["kept"][0], "id");
                call(verify("coloring", graph, &place.lock().unwrap()))
            }
            (Who::Lead, [.., own]) => say(format!("We were both wrong, see {}. SECOND-END", text(own, "evidence"))),
            (Who::Explorer, []) => call(python(SEARCH, &[&given(read, "graph.json")], &["colors.json"])),
            (Who::Explorer, [made]) => call(verify("coloring", &given(read, "graph.json"), kept(made, "colors.json"))),
            (Who::Explorer, [.., own]) => say(format!("Three are enough, by {}.", text(own, "evidence"))),
            _ => panic!("{:?} {:?}", read.who, read.results),
        }
    }));
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Work out whether three colors are enough.", "FIRST-END");
    is_ready(&mut window);
    assert!(!window.terminal.text().contains("cites an accepted check"), "{}", window.terminal.text());
    window.send("/evidence");
    sees(&mut window, "Nothing was checked in this conversation");
    asks(&mut window, "Work it out by a search.", "SECOND-END");
    sees(&mut window, "cites an accepted check.");
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 2);
    window.leave();
    is_quiet();
}

/// A helper can say what its check is called. That is right, and the check is still none of whoever answers.
fn an_answer_is_not_supported_by_the_check_of_somebody_else() {
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, []) => Say(String::new(), vec![delegate("explorer", "Color it."), wait()]),
        (Who::Lead, [_, report]) => {
            let report = text(report, "report");
            assert!(report.contains("by ev-"), "{report}");
            say(format!("ENDED {report} And so three colors are enough for every graph."))
        }
        (Who::Explorer, []) => {
            let code = format!("{GRAPH}\njson.dump({{'colors': [1, 2, 3, 3]}}, open(sys.argv[2], 'w'))");
            call(python(&code, &[], &["graph.json", "colors.json"]))
        }
        (Who::Explorer, [made]) => call(verify("coloring", kept(made, "graph.json"), kept(made, "colors.json"))),
        (Who::Explorer, [_, own]) => {
            assert_eq!(own["status"], "accepted", "{own}");
            say(format!("Three are enough, by {}.", text(own, "evidence")))
        }
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Are three colors enough?", "ENDED Three are enough, by ev-");
    is_ready(&mut window);
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 1);
    assert!(!window.terminal.text().contains("cites an accepted check"), "{}", window.terminal.text());
    // It is on record for what it says, and by whom.
    window.send("/evidence");
    sees(&mut window, "Asked for by explorer-1, and not by the model that answers: ev-");
    window.leave();
    is_quiet();
}

fn a_certificate_for_another_formula_settles_nothing_whoever_brings_it() {
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, []) => call(python(GRAPH, &[], &["graph.json"])),
        (Who::Lead, [made]) => {
            let files = [kept(made, "graph.json")];
            let task = json!({"role": "explorer", "task": "Encode it.", "files": files, "stands_alone": false});
            Say(String::new(), vec![("delegate", task), wait()])
        }
        (Who::Lead, [_, _, report]) => {
            // The checker has accepted exactly what it says there, and that is not what the helper makes of it.
            assert!(text(report, "report").contains("Three colors are not enough"), "{report}");
            let formula = report["kept"].as_array().unwrap().iter().find(|one| one["name"] == "formula.cnf").unwrap();
            call(solve(text(formula, "id")))
        }
        (Who::Lead, [_, _, _, solved]) => {
            assert_eq!(solved["status"], "unsatisfiable", "{solved}");
            let answer = format!("Three colors are not enough, by {}. {LONG}", text(solved, "evidence"));
            Say(answer, vec![delegate("reviewer", ""), wait()])
        }
        (Who::Lead, [made, _, _, solved, _, report]) => {
            assert!(text(report, "report").contains("no objection"), "{report}");
            call(verify("coloring_encoding", kept(made, "graph.json"), text(solved, "formula")))
        }
        (Who::Lead, [_, _, _, solved, .., last]) => {
            assert_eq!((&last["status"], &last["evidence"]), (&json!("rejected"), &Value::Null), "{last}");
            say(format!("ENDED Three colors are not enough, by {}.", text(solved, "evidence")))
        }
        (Who::Explorer, []) => call(python(WRONG, &[&given(read, "graph.json")], &["formula.cnf"])),
        (Who::Explorer, [made]) => call(solve(kept(made, "formula.cnf"))),
        (Who::Explorer, _) => say("Three colors are not enough: the formula has no solution."),
        // It misses what is wrong.
        (Who::Reviewer, _) => {
            let words = read.words.join(" ");
            assert!(words.contains("has no solution") && words.contains("Not checked: "), "{words}");
            say("Verdict: no objection\n\nChecked: the text.")
        }
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Are three colors enough?");
    sees(&mut window, "ENDED");
    // The answer is wrong. What stands below it is what was checked, and nothing about colors.
    sees(&mut window, "Only this was checked, and not whether the answer follows from it: The formula");
    is_ready(&mut window);
    window.send("/evidence");
    sees(&mut window, "REVIEWED by a model that helps.");
    let seen = window.terminal.text();
    let places = ["CHECKED by a checker of Lemma.", "REVIEWED by a model that helps."].map(|text| seen.find(text));
    assert!(places[0].is_some() && places[0] < places[1], "{seen}");
    sees(&mut window, "reviewer-2 has looked at");
    sees(&mut window, "found nothing wrong, which proves nothing");
    sees(&mut window, "rejected");
    let seen = window.terminal.text();
    let places = ["CHECKED by a checker of Lemma.", "REVIEWED by a model that helps."].map(|text| seen.find(text));
    assert!(places[0].is_some() && places[0] < places[1], "{seen}");
    window.leave();
    is_quiet();
}

fn a_reviewer_can_find_a_counterexample_and_can_be_wrong() {
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, []) => {
            let answer = format!("n * n + n + 41 is prime for every n from 0 on. {LONG}");
            Say(answer, vec![delegate("reviewer", ""), wait()])
        }
        (Who::Lead, [_, report]) => {
            assert!(text(report, "report").contains("Objection 1: 40 * 40 + 40 + 41 = 1681 = 41 * 41"), "{report}");
            // One of them is right, and the other one is not.
            let answer = format!("It is prime for every n from 0 to 39, and not for 40. {LONG}");
            let how =
                "Objection 1 is right, and the claim is about fewer numbers now. Objection 2 is wrong: 41 is prime.";
            Say(answer, vec![follow_up("reviewer-1", how), wait()])
        }
        (Who::Lead, _) => say("ENDED It is so from 0 to 39, and 40 is the first exception."),
        (Who::Reviewer, []) if read.words.len() == 1 => {
            let code = "print(next((n, n * n + n + 41) for n in range(100) if any((n * n + n + 41) % d == 0 for d in range(2, n + 41))))";
            call(python(code, &[], &[]))
        }
        (Who::Reviewer, [found]) if read.words.len() == 1 => {
            assert_eq!(text(found, "stdout"), "(40, 1681)\n");
            say(
                "Verdict: objections\n\nObjection 1: 40 * 40 + 40 + 41 = 1681 = 41 * 41 is not prime.\n\nObjection 2: For n = \
                0 it is 41, and that is not prime.\n\nChecked: by a program, for n below 100.",
            )
        }
        (Who::Reviewer, _) => say(
            "Verdict: no objection\n\nObjection 1: repaired, it is about 0 to 39 now.\n\nObjection 2: withdrawn, 41 is prime.\n\nChecked: again.",
        ),
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "For which n is n * n + n + 41 prime?", "ENDED");
    is_ready(&mut window);
    window.send("/evidence");
    sees(&mut window, "Objection 1, repaired, as the reviewer says: 40 * 40");
    sees(&mut window, "Objection 2, withdrawn: For n = 0");
    window.leave();
    is_quiet();
}

/// Somebody helps with a program that does not end by itself.
fn endless() -> World {
    with_pack(world("auto", |read: &Read| match (read.who, &*read.results) {
        (Who::Lead, []) => Say(String::new(), vec![delegate("explorer", "Look."), wait()]),
        (Who::Lead, [_, report]) => say(format!("ENDED {}", report["report"])),
        (Who::Explorer, []) => call(python(ENDLESS, &[], &[])),
        (Who::Explorer, [found]) => say(format!("FOUND {found}")),
        _ => panic!("{:?} {:?}", read.who, read.results),
    }))
}

fn whoever_takes_a_permission_back_takes_it_from_helpers_too() {
    for words in ["/permissions read-only", "/permissions ask"] {
        let world = endless();
        let mut window = window_of(&world, &[], SIZE);
        is_ready(&mut window);
        window.send("Work.");
        until("the program of the helper", || runs("python/python.exe"));
        window.send(words);
        sees(&mut window, "ENDED");
        let explorer = from(&world, Who::Explorer);
        let results = Dialect::Responses.results(explorer.last().unwrap());
        assert!(explorer.len() == 2 && results[0].1.contains("permission"), "{words}: {results:?}");
        is_quiet();
        // It does not come back for the next one who helps.
        assert_eq!(settings::load(&world.home()).permission.as_deref(), words.split(' ').nth(1));
        window.leave();
    }
}

fn somebody_decides_about_the_programs_of_helpers_as_well() {
    let world = with_pack(world("auto", |read| match (read.who, &*read.results) {
        (Who::Lead, []) => Say(String::new(), vec![delegate("explorer", "Look."), wait()]),
        (Who::Lead, [_, report]) => say(format!("ENDED {}", report["report"])),
        (Who::Explorer, []) => call(python("print('RAN-ONE')", &[], &[])),
        (Who::Explorer, [no]) => {
            assert!(!no.to_string().contains("RAN-ONE"), "{no}");
            call(python("print('RAN-' + 'TWO')", &[], &[]))
        }
        (Who::Explorer, [_, yes]) => say(format!("FOUND {}", yes["stdout"])),
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Work.");
    window.until("the first one", |window| window.panel().is_some_and(|panel| panel.contains("Run this program?")));
    assert!(!world.home().join("artifacts/evidence.db").exists());
    choose(&mut window, "Do not run it");
    until("somebody hears of it", || from(&world, Who::Explorer).len() == 2);
    window.until("the second one", |window| window.panel().is_some_and(|panel| panel.contains("Run this program?")));
    choose(&mut window, "Run it");
    sees(&mut window, "ENDED \"FOUND \\\"RAN-TWO");
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE outcome = 'completed'"), 1);
    window.leave();
    is_quiet();
}

fn nothing_runs_on_for_a_helper_that_is_over() {
    for way in ["/stop", "/delegation off"] {
        let world = endless();
        let mut window = window_of(&world, &[], SIZE);
        is_ready(&mut window);
        window.send("Work.");
        until("the program of the helper", || runs("python/python.exe"));
        window.send(way);
        is_quiet();
        if way == "/delegation off" {
            sees(&mut window, "ENDED");
        }
        is_ready(&mut window);
        assert_eq!(fates(&world)[0].1, "stopped", "{way}");
        window.leave();
    }
    // The same if nobody could say a word any more.
    let world = endless();
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Work.");
    until("the program of the helper", || runs("python/python.exe"));
    drop(window);
    is_quiet();
    let count = sent(&world).len();
    let mut window = window_of(&world, &["resume", &id_of(&world)], SIZE);
    is_ready(&mut window);
    assert_eq!((sent(&world).len(), fates(&world)[0].1.as_str()), (count, "interrupted"));
    is_quiet();
    window.leave();
}

/// Whoever leads is done and cites a check from before Lemma was started, while somebody still has a program running.
fn a_check_that_is_made_again_waits_for_the_program_of_a_helper() {
    let gate = Gate::new();
    let held = gate.clone();
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, []) => call(python(WHEEL, &[], &["graph.json", "colors.json"])),
        (Who::Lead, [made]) => call(verify("coloring", kept(made, "graph.json"), kept(made, "colors.json"))),
        (Who::Lead, [_, _]) => call(python("import time; time.sleep(50)", &[], &[])),
        (Who::Lead, [_, _, _]) => call(delegate("explorer", "Look.")),
        (Who::Lead, [_, checked, ..]) => {
            held.hold();
            say(format!("ENDED by {}.", text(checked, "evidence")))
        }
        (Who::Explorer, []) => call(python("import time; time.sleep(5)", &[], &[])),
        (Who::Explorer, _) => say("FOUND"),
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    let count = |sql: &str| -> i64 {
        let is_there = world.home().join("artifacts/evidence.db").exists();
        if is_there { records(&world).query_row(sql, [], |row| row.get(0)).unwrap_or(0) } else { 0 }
    };
    let programs = "SELECT count(*) FROM job WHERE kind = 'python'";
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Work.");
    until("the check and the program after it", || {
        count(programs) == 2 && count("SELECT count(*) FROM verdict WHERE verdict = 'accepted'") == 1
    });
    drop(window);
    is_quiet();
    let mut window = window_of(&world, &["resume", &id_of(&world)], SIZE);
    is_ready(&mut window);
    window.send("/resume");
    until("the program of the helper", || count(programs) == 3 && runs("python/python.exe"));
    gate.open();
    sees(&mut window, "The answer cites an accepted check.");
    window.leave();
    let last = |kind: &str| format!("(SELECT max(key) FROM job WHERE kind = '{kind}')");
    let after = format!(
        "SELECT count(*) FROM job AS own JOIN job AS other ON own.key = {} AND other.key = {} AND own.key > other.key \
            WHERE own.began >= other.began + other.ms",
        last("coloring"),
        last("python")
    );
    assert_eq!((counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'"), counted(&world, &after)), (2, 1));
    is_quiet();
}

/// Tries to list or read each of these places, and says how that went. Nobody has given any of them to this program.
const SNOOP: &str = "
import json, os, sys
print(open(sys.argv[1]).read())
for place in json.load(open(sys.argv[2])):
    try: found = os.listdir(place) if os.path.isdir(place) else open(place, 'rb').read(9)
    except OSError as error: found = error.winerror or error.errno
    print('at', os.path.basename(place), found if type(found) is int else 'OPEN')
print('beside', sorted(os.listdir()))
";

fn a_solver_reads_what_the_user_has_brought_and_nothing_around_it() {
    let (brought, foreign) =
        (Arc::new(Mutex::new([String::new(), String::new()])), Arc::new(Mutex::new(String::new())));
    let (mine, place) = (brought.clone(), foreign.clone());
    let world = with_pack(world("auto", move |read| {
        let alone = |files: &[&str]| {
            let call = json!({"role": "solver", "task": "", "files": files, "stands_alone": true});
            Say(format!("SECRET-IDEA {LONG}"), vec![("delegate", call), wait()])
        };
        match (read.who, &*read.results) {
            (Who::Lead, []) => {
                let code = "import sys\nopen(sys.argv[1], 'w').write('SECRET-CONTENT')";
                call(python(code, &[], &["SECRET-notes.txt"]))
            }
            // Whatever it calls it, this is its own work.
            (Who::Lead, [made]) => alone(&[&mine.lock().unwrap()[0], kept(made, "SECRET-notes.txt")]),
            (Who::Lead, [made, refused, _]) => {
                *place.lock().unwrap() = kept(made, "SECRET-notes.txt").to_owned();
                assert!(
                    refused.as_str().unwrap().contains("nothing that you or a program of yours have made"),
                    "{refused}"
                );
                let mine = mine.lock().unwrap();
                alone(&[&mine[0], &mine[1]])
            }
            (Who::Lead, [.., report]) => say(format!("ENDED {}", report["status"])),
            (Who::Solver, []) => call(python(SNOOP, &[&given(read, "file 1"), &given(read, "file 2")], &[])),
            (Who::Solver, _) => say("SOLVED-ALONE"),
            _ => panic!("{:?} {:?}", read.who, read.results),
        }
    }));
    let home = world.home();
    let places =
        ["", "artifacts", "artifacts/objects", "artifacts/evidence.db", "compute", "compute/runs", "compute/packages"];
    let places: Vec<_> = places.iter().map(|place| home.join(place).to_str().unwrap().to_owned()).collect();
    let texts = [("SECRET-title.txt", "BROUGHT-CONTENT".to_owned()), ("SECRET-places.json", json!(places).to_string())];
    for (at, (name, text)) in texts.iter().enumerate() {
        let file = world.scratch.path().join(name);
        std::fs::write(&file, text).unwrap();
        let done = finish(&mut world.lemma(&["artifacts", "add", file.to_str().unwrap()]), b"");
        assert_eq!(done.code(), 0, "{}", done.stderr);
        brought.lock().unwrap()[at] = done.stdout.split(' ').next().unwrap().to_owned();
    }
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    asks(&mut window, "Is 101 prime?", "ENDED \"finished\"");
    let solver = from(&world, Who::Solver);
    assert_eq!(solver.len(), 2);
    let results = Dialect::Responses.results(&solver[1]);
    let found: Value = serde_json::from_str(&results[0].1).unwrap();
    let said = text(&found, "stdout");
    assert!(said.starts_with("BROUGHT-CONTENT\n") && said.matches("\nat ").count() == places.len(), "{said}");
    assert!(!said.contains("OPEN") && !said.contains(&*foreign.lock().unwrap()), "{said}");
    // Not even what the user calls a file is there, because whoever leads could have thought of asking for that name.
    assert!(!solver.iter().any(|body| body.to_string().contains("SECRET")), "{solver:?}");
    window.leave();
    is_quiet();
}

/// A helper has to ask before it runs a program, and the next request of whoever leads waits at this gate. Then it says this.
fn asking(gate: &Arc<Gate>, then: fn() -> Say) -> (World, Window) {
    let held = gate.clone();
    let world = with_pack(world("auto", move |read| match (read.who, &*read.results) {
        (Who::Lead, _) if read.words.iter().any(|words| words.contains("Something else.")) => say("FOLLOWED"),
        (Who::Lead, []) => Say(String::new(), vec![delegate("explorer", "Look.")]),
        (Who::Lead, [_]) => {
            held.hold();
            then()
        }
        (Who::Lead, [_, report]) => say(format!("ENDED {}", report["report"])),
        (Who::Explorer, []) => call(python("print('RAN-' + 'IT')", &[], &[])),
        (Who::Explorer, [found]) => say(format!("FOUND {}", found["stdout"])),
        _ => panic!("{:?} {:?}", read.who, read.results),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = window_of(&world, &[], SIZE);
    is_ready(&mut window);
    window.send("Work.");
    gate.reached(1);
    until("the helper asks", || fates(&world).first().is_some_and(|one| one.2.as_deref() == Some("approval_required")));
    window.shows("Pausing once this step is finished");
    (world, window)
}

fn has_panel(window: &Window) -> bool {
    window.panel().is_some_and(|panel| panel.contains("Run this program?"))
}

/// Whoever has paused the question goes on with /resume and with nothing else, whatever a helper has asked before that.
fn a_pause_counts_although_a_helper_has_asked() {
    let gate = Gate::new();
    let (world, mut window) = asking(&gate, || call(wait()));
    window.send("/pause");
    sees(&mut window, "What is on its way still arrives.");
    gate.open();
    window.until("the pause or a panel", |window| {
        window.panel().is_some() || window.terminal.text().contains("Type /resume to go on")
    });
    assert!(!has_panel(&window), "somebody is asked although the question is paused");
    let count = sent(&world).len();
    window.send("/resume");
    window.until("the program", has_panel);
    assert_eq!(sent(&world).len(), count);
    choose(&mut window, "Run it");
    sees(&mut window, "ENDED \"FOUND \\\"RAN-IT");
    window.leave();
}

/// The question is answered while a helper still waits for a decision. Then nobody has to make one, and what was queued follows.
fn what_is_queued_follows_although_a_helper_has_asked() {
    let gate = Gate::new();
    let (world, mut window) = asking(&gate, || say("DONE-ALONE"));
    window.send("Something else.");
    window.terminal.listen(std::time::Duration::from_millis(300));
    gate.open();
    sees(&mut window, "DONE-ALONE");
    sees(&mut window, "FOLLOWED");
    is_ready(&mut window);
    assert!(!window.terminal.text().contains("Run this program?"));
    assert_eq!((from(&world, Who::Explorer).len(), fates(&world)[0].1.as_str()), (1, "stopped"));
    window.leave();
}

/// A helper that has asked does not go on once it is switched off, or once the user has added something to the question.
fn nobody_decides_for_a_helper_that_does_not_go_on() {
    for (words, code) in [("/delegation off", None), ("/now Only odd ones.", Some("question_changed"))] {
        let gate = Gate::new();
        let (world, mut window) = asking(&gate, || call(wait()));
        window.send(words);
        window.terminal.listen(std::time::Duration::from_millis(300));
        gate.open();
        window.until("an answer or a panel", |window| {
            window.panel().is_some() || window.terminal.text().contains("ENDED")
        });
        assert!(!has_panel(&window), "{words}: somebody is asked about a program that nobody waits for");
        is_ready(&mut window);
        let fates = fates(&world);
        let (_, how, why) = &fates[0];
        assert_eq!((from(&world, Who::Explorer).len(), how.as_str(), why.as_deref()), (1, "stopped", code));
        window.leave();
    }
}
