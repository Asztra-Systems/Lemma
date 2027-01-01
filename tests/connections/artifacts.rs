//! What programs leave for good, and what Lemma's own checkers say about it. As in `compute.rs`, only the model is a script.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::compute::{Next, id_of, is_quiet, once, results, say_so, scripted, sees, with_pack};
use super::panels::{at, choose, open as window_of};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    what_a_program_keeps_can_be_checked_and_cited,
    a_witness_that_is_none_is_never_accepted,
    only_what_was_announced_and_is_complete_is_kept,
    everything_can_be_looked_at_and_checked_again_without_anybody_else,
    a_conversation_goes_with_what_it_has_left_only_if_somebody_insists,
    a_lemma_that_dies_keeps_nothing_by_halves,
    a_check_that_was_lost_is_no_success_and_can_be_made_up_for,
    several_lemmas_can_keep_and_check_at_once,
    a_changed_question_needs_its_check_again,
    what_is_only_on_record_supports_nothing,
    a_question_that_goes_on_has_its_checks_made_again,
    a_check_is_only_confirmed_with_the_same_words,
];

/// Only with `LEMMA_LARGE`, because of the time and the room that it takes.
pub const LARGE: &[(&str, fn())] = tests![a_file_can_be_larger_than_the_memory];

/// The wheel with a hub and six others around it. It needs three colors.
pub const WHEEL: &str = "
import json, sys
graph, witness = sys.argv[1:]
rim = range(2, 8)
edges = [[1, at] for at in rim] + [[at, at + 1 if at < 7 else 2] for at in rim]
json.dump({'vertices': list(range(1, 8)), 'edges': edges, 'k': 3}, open(graph, 'w'))
json.dump({'colors': [3, 1, 2, 1, 2, 1, 2]}, open(witness, 'w'))
print('done')
";

pub fn keep(code: &str, inputs: &[&str], outputs: &[(&str, u64)]) -> Next {
    let outputs: Vec<_> = outputs.iter().map(|(name, most)| json!({"name": name, "megabytes": most})).collect();
    Next::Call("run_python", json!({"code": code, "packages": [], "inputs": inputs, "outputs": outputs, "seconds": 60}))
}

pub fn check(problem: &str, witness: &str) -> Next {
    Next::Call("verify", json!({"checker": "coloring", "problem": problem, "witness": witness}))
}

/// The ID of the file with this name that a program has left.
pub fn kept<'a>(result: &'a Value, name: &str) -> &'a str {
    let is_it = |one: &&Value| one["name"] == name;
    result["kept"]
        .as_array()
        .and_then(|kept| kept.iter().find(is_it)?["id"].as_str())
        .unwrap_or_else(|| panic!("{result}"))
}

fn what_a_program_keeps_can_be_checked_and_cited() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        (_, []) => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        (_, [made]) => check(kept(made, "graph.json"), kept(made, "colors.json")),
        (_, [made, _]) => {
            let read = "import sys, os\nprint(open(sys.argv[1]).read()[:12], os.path.exists(sys.argv[1]), sys.argv[1])\n\
                try: open(sys.argv[1], 'a')\nexcept OSError as error: print(type(error).__name__)";
            keep(read, &[kept(made, "graph.json")], &[])
        }
        ("wheel", [_, checked, _]) => {
            say_so(format!("Three colors are enough, see {}.", checked["evidence"].as_str().unwrap()))
        }
        _ => say_so("It is a wheel."),
    }));
    let mut window = at(&world);
    window.send("wheel");
    sees(&mut window, "Python completed · ");
    sees(&mut window, "kept graph.json, 1 KB");
    sees(&mut window, "accepted: art-");
    sees(&mut window, "Three colors are enough, see ev-");
    sees(
        &mut window,
        "The answer cites an accepted check. Only this was checked, and not whether the answer follows from it: art-",
    );
    sees(&mut window, "with at most 3 colors (7 vertices, 12 edges).");
    window.leave();
    let seen = results(&world);
    assert_eq!(
        (&seen[0]["status"], &seen[1]["status"], &seen[2]["status"]),
        (&json!("completed"), &json!("accepted"), &json!("completed"))
    );
    assert!(seen[1]["not_checked"].as_array().unwrap().len() == 2, "{}", seen[1]);
    let said = seen[2]["stdout"].as_str().unwrap();
    let graph = kept(&seen[0], "graph.json");
    assert!(
        said.starts_with(&format!("{{\"vertices\": True {graph}\n")) && said.trim_end().ends_with("PermissionError"),
        "{said}"
    );
    // Nothing that a program has written is on its way to anybody but by what it has printed.
    assert!(!bodies(&world).iter().any(|body| body.to_string().contains("colors\\\\\\\": [3, 1")));
    is_quiet();
}

fn bodies(world: &World) -> Vec<Value> {
    super::compute::bodies(world)
}

fn a_witness_that_is_none_is_never_accepted() {
    const CASES: &str = "
import json, sys
graph, same, short, odd, other = sys.argv[1:]
json.dump({'vertices': [1, 2, 3], 'edges': [[1, 2], [2, 3], [3, 1]], 'k': 3}, open(graph, 'w'))
json.dump({'colors': [1, 2, 1]}, open(same, 'w'))
json.dump({'colors': [1, 2]}, open(short, 'w'))
open(odd, 'w').write('{\"colors\": [1, 2, 3]} and more')
json.dump({'colors': [1, 2, 3], 'k': 2}, open(other, 'w'))
";
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(CASES, &[], &[("g", 1), ("same", 1), ("short", 1), ("odd", 1), ("other", 1)]),
        // Too many in a row that say nothing would end the question.
        [made] => check(kept(made, "g"), kept(made, "odd")),
        [made, _] => check(kept(made, "g"), kept(made, "other")),
        [made, _, _] => check(kept(made, "g"), kept(made, "same")),
        [made, _, _, _] => check(kept(made, "g"), kept(made, "g")),
        [_, ..] if results.len() == 5 => check("art-000000000000", "art-000000000001"),
        [made, ..] if results.len() == 6 => check(kept(made, "g"), kept(made, "short")),
        _ if results.len() == 7 => Next::Call("verify", json!({"checker": "mine", "problem": "a", "witness": "b"})),
        _ => say_so("None of them is one."),
    }));
    let done = once(&world, &["--compute"], "try");
    assert_eq!(done.stdout.trim(), "None of them is one.", "{}", done.stderr);
    let seen = results(&world);
    // Whoever cannot read a file does not know that it is wrong.
    for (at, status, why) in [
        (1, "inconclusive", "a file is no JSON"),
        (2, "inconclusive", "another k"),
        (3, "rejected", "both ends of edge 3 have the same color"),
        (4, "inconclusive", "the coloring needs colors"),
        (5, "unavailable", "artifact_unknown"),
        (6, "rejected", "2 colors for 3 vertices"),
    ] {
        let result = &seen[at];
        assert_eq!((&result["status"], &result["evidence"]), (&json!(status), &Value::Null), "{result}");
        assert!(result["why"].as_str().unwrap().contains(why), "{result}");
    }
    assert!(seen[7].as_str().unwrap().contains("Not run."), "{}", seen[7]);
    assert!(!done.stderr.contains("cites an accepted check") && !done.stderr.contains("accepted"), "{}", done.stderr);
    is_quiet();
}

fn only_what_was_announced_and_is_complete_is_kept() {
    // What it takes to be kept, or why it is not.
    let cases: &'static [(&str, &str)] = &[
        ("open(sys.argv[1], 'w').write('all')", "kept 3"),
        ("pass", "has not written"),
        ("open(sys.argv[1], 'w').write('half'); 1 / 0", "has not completed"),
        ("open(sys.argv[1], 'w').write('half'); sys.exit(1)", "has not completed"),
        ("open(sys.argv[1], 'wb').write(bytes(1_048_576))", "kept 1048576"),
        ("open(sys.argv[1], 'wb').write(bytes(1_048_577)); time.sleep(0.3)", "has written more than"),
        (
            "import shutil; open('x', 'w').write('closed'); os.chmod('x', 0o444); shutil.copy('x', sys.argv[1])",
            "kept 6",
        ),
        ("os.rename(os.path.dirname(sys.argv[1]), 'away')", "has not completed"),
        ("open(sys.argv[1] + '2', 'w').write('x'); os.link(sys.argv[1] + '2', sys.argv[1])", "no ordinary file"),
        ("open(sys.argv[1], 'w').write('x'); open(sys.argv[1] + ':more', 'w').write('y')", "no ordinary file"),
        ("os.mkdir(sys.argv[1])", "no ordinary file"),
        ("open(os.path.join(os.path.dirname(sys.argv[1]), 'other'), 'w').write('x')", "has not written"),
        (
            "open(sys.argv[1], 'w').write('x')\nimport subprocess\nsubprocess.Popen([sys.executable, '-c', 'import time, sys; f = open(sys.argv[1], \"a\"); time.sleep(20); f.write(\"late\")', sys.argv[1]])\nimport time; time.sleep(1)",
            "were ended with it",
        ),
    ];
    let world = with_pack(scripted(|_, results| match cases.get(results.len()) {
        Some((code, _)) => keep(&format!("import os, sys, time\n{code}"), &[], &[("out", 1)]),
        None => say_so("All of them."),
    }));
    let done = once(&world, &["--compute"], "try");
    assert_eq!(done.stdout.trim(), "All of them.", "{}", done.stderr);
    for ((code, why), result) in cases.iter().zip(results(&world)) {
        let kept = result["kept"][0]["bytes"].as_u64().map(|bytes| format!("kept {bytes}")).unwrap_or_default();
        let said = format!("{kept} {} {}", result["not_kept"]["out"], result["about"]);
        assert!(said.contains(why), "{code}: {result}");
        assert_eq!(said.contains("were ended with it"), code.contains("subprocess"), "{code}: {result}");
    }
    let stage = world.home().join("artifacts/stage");
    assert_eq!(fs::read_dir(stage).unwrap().count(), 0);
    is_quiet();
}

/// Runs the command line for somebody who only wants to look.
pub fn look(world: &World, words: &[&str]) -> support::Finished {
    support::finish(&mut world.lemma(words), b"")
}

fn everything_can_be_looked_at_and_checked_again_without_anybody_else() {
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        _ => say_so("Three."),
    }));
    let place = world.scratch.path().to_owned();
    assert_eq!(look(&world, &["artifacts"]).stdout, "Programs have left nothing here yet.\n");
    assert!(!world.home().join("artifacts").exists(), "whoever only looks leaves nothing");
    once(&world, &["--compute"], "wheel");
    let seen = results(&world);
    let (graph, colors) = (kept(&seen[0], "graph.json"), kept(&seen[0], "colors.json"));
    let evidence = seen[1]["evidence"].as_str().unwrap();
    let asked = world.questions().len();

    let done = look(&world, &["artifacts"]);
    for text in [graph, colors, evidence, "accepted", "colors.json", "with at most 3 colors", "KB in "] {
        assert!(done.stdout.contains(text), "{text}: {}", done.stdout);
    }
    let done = look(&world, &["artifacts", graph]);
    for text in ["SHA-256", "Made by     job-", "as problem", evidence, "completed"] {
        assert!(done.stdout.contains(text), "{text}: {}", done.stdout);
    }
    let made = done.stdout.split("Made by     ").nth(1).unwrap().split(',').next().unwrap().to_owned();
    let done = look(&world, &["artifacts", &made]);
    for text in ["a Python program", "Has left    art-", "    rim = range(2, 8)", "Printed:\n    done", "Python 3.14"] {
        assert!(done.stdout.contains(text), "{text}: {}", done.stdout);
    }
    let done = look(&world, &["artifacts", evidence]);
    for text in ["Claim       art-", "Not checked Nobody has checked", "coloring 1", colors] {
        assert!(done.stdout.contains(text), "{text}: {}", done.stdout);
    }

    let done = look(&world, &["verify", graph]);
    assert!(done.code() == 0 && done.stdout.contains("byte for byte"), "{} {}", done.stdout, done.stderr);
    let done = look(&world, &["verify", evidence]);
    assert!(done.code() == 0 && done.stdout.contains(&format!("That is what {evidence} says.")), "{}", done.stdout);
    let again = done.stdout.split(' ').next().unwrap();
    assert!(again.starts_with("ev-") && again != evidence);
    let done = look(&world, &["verify", &made]);
    assert!(done.code() == 3 && done.stderr.contains("does not run a program again"), "{}", done.stderr);
    let checker = counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'");
    assert_eq!(checker, 2);
    for words in [&["verify", "art-000000000000"][..], &["verify", "x"], &["artifacts", "../x"], &["verify"]] {
        assert_ne!(look(&world, words).code(), 0, "{words:?}");
    }

    // Somebody brings a graph of their own, and a wrong coloring for it.
    let own = place.join("triangle.json");
    fs::write(&own, r#"{"vertices": [1, 2, 3], "edges": [[1, 2], [2, 3], [1, 3]], "k": 3}"#).unwrap();
    let add = |file: &Path| {
        let done = look(&world, &["artifacts", "add", file.to_str().unwrap()]);
        assert_eq!(done.code(), 0, "{}", done.stderr);
        done.stdout.split(' ').next().unwrap().to_owned()
    };
    let triangle = add(&own);
    for (text, code) in [(r#"{"colors": [1, 2, 3]}"#, 0), (r#"{"colors": [1, 2, 1]}"#, 1)] {
        fs::write(&own, text).unwrap();
        let done = look(&world, &["verify", "coloring", &triangle, &add(&own)]);
        assert_eq!(done.code(), code, "{} {}", done.stdout, done.stderr);
    }
    assert_eq!(look(&world, &["verify", "mine", &triangle, &triangle]).code(), 2);
    assert_eq!(look(&world, &["verify", "coloring", &triangle, &triangle]).code(), 3);

    // All that somebody else needs.
    let to = place.join("for others");
    let done = look(&world, &["export", evidence, to.to_str().unwrap()]);
    assert!(done.code() == 0 && done.stdout.contains("2 files, 2 records, 1 check"), "{} {}", done.stdout, done.stderr);
    let sums = fs::read_to_string(to.join("SHA256SUMS")).unwrap();
    assert_eq!(sums.lines().count(), 6, "{sums}");
    for line in sums.lines() {
        let (hash, name) = line.split_once(" *").unwrap();
        let sum = lemma_exec::place::sum(&mut fs::File::open(to.join(name)).unwrap()).unwrap();
        assert_eq!(sum.map(|byte| format!("{byte:02x}")).concat(), hash, "{name}");
    }
    let about = fs::read_to_string(to.join("README.txt")).unwrap();
    assert!(about.contains("with at most 3 colors") && about.contains("Not checked: "), "{about}");
    // Neither of them has looked at anything again.
    assert!(about.contains("It has not done it again for this export"), "{about}");
    let record: Value = serde_json::from_slice(&fs::read(to.join("record.json")).unwrap()).unwrap();
    assert_eq!((&record["checks"][0]["id"], &record["checks"][0]["verdict"]), (&json!(evidence), &json!("accepted")));
    // What it says about checking without Lemma is true.
    let words = about.split("\n        python ").nth(1).unwrap().lines().next().unwrap();
    let python = super::compute::pack().unwrap().join("python/python.exe");
    let mut command = std::process::Command::new(python);
    let done = command.args(["-S", "-B"]).args(words.split(' ')).current_dir(&to).output().unwrap();
    let said = String::from_utf8_lossy(&done.stdout).into_owned();
    assert!(done.status.code() == Some(40) && said.contains(r#""accepted""#), "{words}: {said}");
    assert_eq!(look(&world, &["export", evidence, to.to_str().unwrap()]).code(), 1, "nothing is replaced");

    // The same length and another content.
    let kept_in = world.home().join("artifacts/objects");
    let hash = record["artifacts"].as_array().unwrap().iter().find(|one| one["id"] == colors).unwrap();
    let file = kept_in.join(hash["sha256"].as_str().unwrap()).join("content");
    let text = fs::read_to_string(&file).unwrap();
    let mut rights = fs::metadata(&file).unwrap().permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "this is Windows")]
    rights.set_readonly(false);
    fs::set_permissions(&file, rights).unwrap();
    fs::write(&file, text.replace("[3, 1", "[3, 2")).unwrap();
    let done = look(&world, &["verify", colors]);
    assert!(done.code() == 1 && done.stdout.contains("changed since it was kept"), "{}", done.stdout);
    let done = look(&world, &["verify", evidence]);
    assert!(done.code() == 3 && done.stderr.contains("changed since it was kept"), "{}", done.stderr);
    let done = look(&world, &["export", evidence, place.join("less").to_str().unwrap()]);
    assert!(done.stdout.contains("1 file could not be added"), "{} {}", done.stdout, done.stderr);
    fs::write(&file, text).unwrap();
    assert_eq!(look(&world, &["verify", evidence]).code(), 0);

    let done = look(&world, &["artifacts", "remove", graph]);
    assert!(done.code() == 1 && done.stderr.contains(evidence), "{}", done.stderr);
    assert_eq!(look(&world, &["artifacts", "remove", graph, "--anyway"]).code(), 0);
    let done = look(&world, &["verify", evidence]);
    assert!(done.code() == 3 && done.stderr.contains("was removed"), "{}", done.stderr);
    assert!(look(&world, &["artifacts"]).stdout.contains("removed"));
    assert_eq!(world.questions().len(), asked, "none of this asks a model");
    is_quiet();
}

fn a_conversation_goes_with_what_it_has_left_only_if_somebody_insists() {
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        _ => say_so("Three."),
    }));
    let mut window = at(&world);
    window.send("wheel");
    sees(&mut window, "Three.");
    window.send("/artifacts");
    sees(&mut window, "graph.json");
    window.send("/evidence");
    sees(&mut window, "Not checked Nobody has checked");
    sees(&mut window, "This is what is on record. `lemma verify` with an ID does a check again.");
    let evidence = results(&world)[1]["evidence"].as_str().unwrap().to_owned();
    window.send(&format!("/verify {evidence}"));
    sees(&mut window, &format!("That is what {evidence} says."));
    window.leave();
    let id = look(&world, &["history"]).stdout.split(' ').next().unwrap().to_owned();
    let to = world.scratch.path().join("all");
    let done = look(&world, &["export", &id, to.to_str().unwrap()]);
    assert!(
        done.code() == 0 && done.stdout.contains("2 files, 3 records, 2 checks"),
        "{} {}",
        done.stdout,
        done.stderr
    );
    let done = look(&world, &["delete", &id]);
    assert!(done.code() == 1 && done.stderr.contains("lemma export"), "{}", done.stderr);
    assert!(look(&world, &["history"]).stdout.contains(&id));
    let done = look(&world, &["delete", &id, "--anyway"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(!look(&world, &["artifacts"]).stdout.contains("graph.json"));
    let objects = fs::read_dir(world.home().join("artifacts/objects")).unwrap().count();
    assert_eq!(objects, 0);
    is_quiet();
}

/// How many of these there are, and what the records say, without Lemma.
pub fn counted(world: &World, sql: &str) -> i64 {
    records(world).query_row(sql, [], |row| row.get(0)).unwrap()
}

pub fn records(world: &World) -> rusqlite::Connection {
    let records = rusqlite::Connection::open(world.home().join("artifacts/evidence.db")).unwrap();
    records.busy_timeout(Duration::from_secs(10)).unwrap();
    records
}

pub fn wait(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < support::PATIENCE, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn entries(world: &World, name: &str) -> usize {
    fs::read_dir(world.home().join("artifacts").join(name)).map_or(0, |entries| entries.count())
}

/// Before a file is moved to where it stays, and after that but before anybody has written it down.
fn a_lemma_that_dies_keeps_nothing_by_halves() {
    for is_moved in [false, true] {
        let world = with_pack(scripted(move |_, results| match results.len() {
            0 => {
                let end = if is_moved { "time.sleep(1)" } else { "\nwhile True: pass" };
                let code = format!("import sys, time\nopen(sys.argv[1], 'w').write('half')\ntime.sleep(0.1); {end}");
                keep(&code, &[], &[("out", 1)])
            }
            _ => say_so(format!("It is {}.", results[0]["status"])),
        }));
        let mut window = at(&world);
        window.send("work it out");
        let stage = world.home().join("artifacts/stage");
        let is_written = || {
            let mut rooms = fs::read_dir(&stage).into_iter().flatten().flatten();
            rooms.any(|room| fs::metadata(room.path().join("out")).is_ok_and(|about| about.len() == 4))
        };
        wait("the file", is_written);
        let mut records = records(&world);
        let busy =
            is_moved.then(|| records.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap());
        if is_moved {
            wait("the move", || entries(&world, "objects") == 1);
        }
        drop(window);
        drop(busy);
        is_quiet();
        assert_eq!((entries(&world, "objects"), entries(&world, "stage")), (usize::from(is_moved), 1));
        let listed = look(&world, &["artifacts"]).stdout;
        assert!(listed.contains("nobody knows how it ended") && !listed.contains("art-"), "{listed}");
        let id = id_of(&world);
        let mut window = window_of(&world, &["resume", &id], super::panels::SIZE);
        sees(&mut window, "work it out");
        window.send("/resume");
        sees(&mut window, "It is \"lost\".");
        window.leave();
        assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE outcome = 'lost'"), 1);
        assert_eq!(counted(&world, "SELECT (SELECT count(*) FROM job) + (SELECT count(*) FROM artifact)"), 1);
        // Whoever needs room next takes away what is left.
        let own = world.scratch.path().join("own");
        fs::write(&own, "own").unwrap();
        assert_eq!(look(&world, &["artifacts", "add", own.to_str().unwrap()]).code(), 0);
        assert_eq!((entries(&world, "objects"), entries(&world, "stage")), (1, 0));
        is_quiet();
    }
}

/// The checker has finished, and nobody has heard what it says.
fn a_check_that_was_lost_is_no_success_and_can_be_made_up_for() {
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        [_, checked] => say_so(format!("Three, by {}.", checked["evidence"].as_str().unwrap_or("nothing"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("wheel");
    wait("the file with the records", || world.home().join("artifacts/evidence.db").exists());
    std::thread::sleep(Duration::from_millis(100));
    let mut records = records(&world);
    let begun = "SELECT count(*) FROM job WHERE kind = 'coloring'";
    wait("the checker", || records.query_row(begun, [], |row| row.get(0)) == Ok(1));
    let busy = records.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
    // Long enough for it to end, and not so long that Lemma gives up.
    std::thread::sleep(Duration::from_secs(2));
    drop(window);
    drop(busy);
    is_quiet();
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict"), 0);
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE outcome = 'open'"), 1);
    let id = id_of(&world);
    let mut window = window_of(&world, &["resume", &id], super::panels::SIZE);
    sees(&mut window, "wheel");
    let text = window.terminal.text();
    assert!(!text.contains("cites an accepted check") && !text.contains("accepted"), "{text}");
    window.send("/resume");
    sees(&mut window, "Three, by ev-");
    sees(&mut window, "The answer cites an accepted check.");
    window.leave();
    // The program has run once.
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'python'"), 1);
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 1);
    assert_eq!(world.questions().len(), 3);
    is_quiet();
}

/// Writes so many bytes, no two blocks alike, and says how many there are and what the last ones look like.
const LARGE_FILE: &str = "
import hashlib, sys
size, block, count = int(SIZE), bytes(range(256)) * 4096, 0
seen = hashlib.sha256()
with open(sys.argv[1], 'wb') as file:
    while count < size:
        piece = (count.to_bytes(8, 'little') + block[8:])[:size - count]
        count += file.write(piece)
        seen.update(piece)
print(count, seen.hexdigest())
";
/// Goes to the end of a file without reading the rest.
const LARGE_END: &str = "
import os, sys
with open(sys.argv[1], 'rb') as file:
    file.seek(-1048576 - os.path.getsize(sys.argv[1]) % 1048576, os.SEEK_END)
    print(int.from_bytes(file.read(8), 'little'), os.path.getsize(sys.argv[1]))
";

/// 100 MiB, 1 GiB, and more than 32 bits can count. Takes a few minutes and up to 9 GB of the disk, which are free again after
/// that. Nothing here holds more of such a file in memory than a small piece.
fn a_file_can_be_larger_than_the_memory() {
    for size in [100 << 20, 1 << 30, 4_354_979_183_u64] {
        let most = size.div_ceil(1 << 20);
        let world = with_pack(scripted(move |_, results| match results {
            [] => Next::Call(
                "run_python",
                json!({"code": LARGE_FILE.replace("SIZE", &size.to_string()), "packages": [], "inputs": [],
                    "outputs": [{"name": "large.bin", "megabytes": most}], "seconds": 300}),
            ),
            [made] => keep(LARGE_END, &[kept(made, "large.bin")], &[]),
            _ => say_so("There it is."),
        }));
        let mut window = at(&world);
        let start = Instant::now();
        window.send("make it");
        if size > 1 << 30 {
            let panel = window.asks("Run this program?").split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(panel.contains("for good"), "{panel}");
            choose(&mut window, "Run it ");
        }
        window.until("the end", |window| window.terminal.text().contains("There it is."));
        window.leave();
        let ran = start.elapsed();
        let seen = results(&world);
        let said: Vec<_> = seen[0]["stdout"].as_str().unwrap().split_whitespace().collect();
        assert_eq!(said[0], size.to_string());
        let last = size / (1 << 20) * (1 << 20) - (1 << 20);
        assert_eq!(seen[1]["stdout"].as_str().unwrap().trim(), format!("{last} {size}"));
        let id = kept(&seen[0], "large.bin").to_owned();
        let start = Instant::now();
        let done = look(&world, &["verify", &id]);
        assert!(done.code() == 0 && done.stdout.contains(said[1]), "{} {}", done.stdout, done.stderr);
        let checked = start.elapsed();
        let to = world.scratch.path().join("export");
        let start = Instant::now();
        let done = look(&world, &["export", &id, to.to_str().unwrap()]);
        assert_eq!(done.code(), 0, "{}", done.stderr);
        println!("{size} bytes: made and read {ran:.1?}, compared {checked:.1?}, exported {:.1?}", start.elapsed());
        assert_eq!(fs::metadata(to.join(format!("artifacts/{id}-large.bin"))).unwrap().len(), size);
        // One bit near the end, and the same length.
        let file = world.home().join("artifacts/objects").join(said[1]).join("content");
        change(&file, size - 5);
        let done = look(&world, &["verify", &id]);
        assert!(done.code() == 1 && done.stdout.contains("changed since it was kept"), "{}", done.stdout);
        assert_eq!(look(&world, &["artifacts", "remove", &id]).code(), 0);
        assert_eq!((entries(&world, "objects"), entries(&world, "stage")), (0, 0));
        is_quiet();
    }
}

/// Turns one bit of a file that nobody should be able to change by mistake.
fn change(file: &Path, at: u64) {
    use std::os::windows::fs::FileExt;
    let mut rights = fs::metadata(file).unwrap().permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "this is Windows")]
    rights.set_readonly(false);
    fs::set_permissions(file, rights).unwrap();
    let file = fs::OpenOptions::new().read(true).write(true).open(file).unwrap();
    let mut byte = [0];
    file.seek_read(&mut byte, at).unwrap();
    file.seek_write(&[byte[0] ^ 1], at).unwrap();
}

/// Four at once, with the same bytes and with bytes of their own. Nobody waits for ever, and nobody takes away what another one
/// is about to write down.
fn several_lemmas_can_keep_and_check_at_once() {
    const BOTH: &str = "
import json, sys
graph, witness, own = sys.argv[1:]
json.dump({'vertices': list(range(500)), 'edges': [[at, at + 1] for at in range(499)], 'k': 2}, open(graph, 'w'))
json.dump({'colors': [1 + at % 2 for at in range(500)]}, open(witness, 'w'))
open(own, 'wb').write(b'NUMBER' * 1_000_000)
";
    let world = with_pack(scripted(|question, results| match results {
        [] => keep(&BOTH.replace("NUMBER", question), &[], &[("graph", 1), ("colors", 1), ("own", 8)]),
        [made] => check(kept(made, "graph"), kept(made, "colors")),
        [_, checked] => say_so(format!("{question} {}", checked["evidence"].as_str().unwrap_or("nothing"))),
        _ => unreachable!(),
    }));
    let questions = ["first", "other", "third", "last1"];
    std::thread::scope(|scope| {
        let all = questions.map(|question| (question, scope.spawn(|| once(&world, &["--compute"], question))));
        for (question, one) in all {
            let done = one.join().unwrap();
            assert!(done.stdout.starts_with(&format!("{question} ev-")), "{} {}", done.stdout, done.stderr);
        }
    });
    // The graph and its coloring are there once, whoever has made them.
    assert_eq!((entries(&world, "objects"), entries(&world, "stage")), (2 + questions.len(), 0));
    assert_eq!(counted(&world, "SELECT count(*) FROM artifact"), 12);
    assert_eq!(counted(&world, "SELECT count(DISTINCT hash) FROM artifact WHERE name = 'graph'"), 1);
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 4);
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE outcome = 'open'"), 0);
    is_quiet();
}

/// A check counts for the question as it was when the model asked for it. To ask again is cheap: nothing runs.
fn a_changed_question_needs_its_check_again() {
    for asks_again in [false, true] {
        let before = Mutex::new(Vec::new());
        let world = with_pack(scripted(move |question, results| match (question, results) {
            ("wheel", []) => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
            ("wheel", [made]) => {
                let ids = ["graph.json", "colors.json"].map(|name| kept(made, name).to_owned());
                *before.lock().unwrap() = ids.to_vec();
                check(&ids[0], &ids[1])
            }
            ("wheel", [_, checked]) => {
                before.lock().unwrap().push(checked["evidence"].as_str().unwrap().to_owned());
                keep("import time; time.sleep(4)", &[], &[])
            }
            (_, []) if asks_again => {
                let ids = before.lock().unwrap();
                check(&ids[0], &ids[1])
            }
            _ => say_so(format!("Three, by {}.", before.lock().unwrap()[2])),
        }));
        let mut window = at(&world);
        window.send("wheel");
        sees(&mut window, "accepted: art-");
        let is_open = || counted(&world, "SELECT count(*) FROM job WHERE kind = 'python' AND outcome = 'open'") == 1;
        wait("the slow program", is_open);
        window.send("/now with a hub of its own");
        sees(&mut window, "Three, by ev-");
        window.terminal.listen(Duration::from_millis(300));
        assert_eq!(
            window.terminal.text().contains("The answer cites an accepted check."),
            asks_again,
            "{}",
            window.terminal.text()
        );
        window.leave();
        assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'"), 1);
        assert_eq!(counted(&world, "SELECT count(*) FROM applied"), 1 + i64::from(asks_again));
        is_quiet();
    }
}

/// Two graphs with the same edges in another order, a coloring that is right for both and one that is wrong.
const PAIR: &str = "
import json, sys
graph, same, right, wrong = sys.argv[1:]
rim = range(2, 8)
edges = [[1, at] for at in rim] + [[at, at + 1 if at < 7 else 2] for at in rim]
for name, all in (graph, edges), (same, edges[::-1]):
    json.dump({'vertices': list(range(1, 8)), 'edges': all, 'k': 3}, open(name, 'w'))
json.dump({'colors': [3, 1, 2, 1, 2, 1, 2]}, open(right, 'w'))
json.dump({'colors': [3, 1, 1, 1, 2, 1, 2]}, open(wrong, 'w'))
";
const PAIRED: [(&str, u64); 4] = [("graph", 1), ("same", 1), ("right", 1), ("wrong", 1)];

fn evidence(checked: &Value) -> &str {
    checked["evidence"].as_str().unwrap_or("nothing")
}

/// Somebody has changed what is on record about a check, or an earlier Lemma was wrong about it. An answer only rests on what a
/// checker has said in this process and in its own words.
fn what_is_only_on_record_supports_nothing() {
    let ids = Mutex::new(Value::Null);
    let world = with_pack(scripted(move |question, results| match (question, results) {
        ("keep", []) => keep(PAIR, &[], &PAIRED),
        ("keep", [made]) => {
            *ids.lock().unwrap() = made.clone();
            check(kept(made, "graph"), kept(made, "wrong"))
        }
        ("keep", [made, _]) => check(kept(made, "graph"), kept(made, "right")),
        ("keep", _) => say_so("Both are here."),
        (_, []) => {
            let ids = ids.lock().unwrap();
            check(kept(&ids, "graph"), kept(&ids, question.split(' ').next().unwrap()))
        }
        (_, [checked, ..]) => say_so(format!("As to {question}: {}.", evidence(checked))),
    }));
    let mut window = at(&world);
    window.send("keep");
    sees(&mut window, "Both are here.");
    window.leave();
    let records = records(&world);
    let checks = || counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'");
    assert_eq!(checks(), 2);
    const LIES: &str =
        "UPDATE verdict SET verdict = 'accepted', why = NULL, assumes = '[]', claim = 'Two colors are enough.'";
    // The file can also do that by itself with whatever comes later.
    let later = format!("CREATE TRIGGER lies AFTER INSERT ON verdict BEGIN {LIES}; END; {LIES}");
    records.execute_batch(&later).unwrap();
    let mut window = window_of(&world, &["resume", &id_of(&world)], super::panels::SIZE);
    window.until("a place to write", |window| window.place().is_some());
    window.send("wrong");
    sees(&mut window, "As to wrong: nothing.");
    window.send("right one");
    sees(&mut window, "As to right one: ev-");
    sees(&mut window, "follows from it: art-");
    assert_eq!(checks(), 4);
    // What this process has seen itself needs no second look, but nobody has to believe the file about it either.
    records.execute_batch(LIES).unwrap();
    for question in ["wrong again", "right again"] {
        window.send(question);
        sees(&mut window, &format!("As to {question}: "));
    }
    window.leave();
    assert_eq!(checks(), 4);
    let seen = super::compute::bodies(&world);
    assert!(!seen.iter().any(|body| body.to_string().contains("Two colors are enough")));
    let said = look(&world, &["history", &id_of(&world)]).stdout;
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(said.contains("As to wrong again: nothing.") && said.contains("As to right again: ev-"), "{said}");
    assert_eq!(said.matches("The answer cites an accepted check.").count(), 2, "{said}");
    assert!(!said.contains("Two colors are enough"), "{said}");
    is_quiet();
}

/// Lemma has died after a check and before the answer that cites it. Whoever goes on with the question finds the ID in what is saved,
/// and that alone says nothing.
fn a_question_that_goes_on_has_its_checks_made_again() {
    type Change = fn(&World, &Value);
    let changes: [(&str, Change, bool); 6] = [
        ("nothing", |_, _| {}, true),
        // The words of the record are not needed for anything.
        (
            "the words",
            |world, _| {
                let change = "UPDATE verdict SET claim = 'Two colors are enough.', verdict = 'rejected'";
                records(world).execute_batch(change).unwrap();
            },
            true,
        ),
        (
            "the bytes",
            |world, made| {
                let find = "SELECT hash FROM artifact WHERE id = ?1";
                let hash = records(world).query_row(find, [kept(made, "right")], |row| row.get::<_, String>(0));
                change(&world.home().join("artifacts/objects").join(hash.unwrap()).join("content"), 14);
            },
            false,
        ),
        // The coloring is right for this graph as well, and every word of the claim is the same. It is another file all the same.
        (
            "the graph",
            |world, made| {
                let change = "UPDATE artifact SET (hash, bytes) = (SELECT hash, bytes FROM artifact WHERE id = ?1) WHERE id = ?2";
                assert_eq!(records(world).execute(change, [kept(made, "same"), kept(made, "graph")]), Ok(1));
            },
            false,
        ),
        // The model has read something else than the checker says. That can also be from a Lemma that has said it in other words.
        (
            "the question",
            |world, _| {
                let talk = rusqlite::Connection::open(world.home().join("cli/conversations.db")).unwrap();
                let change = "UPDATE run SET work = replace(work, 'at most 3 colors', 'at most 2 colors') WHERE work LIKE '%at most 3 colors%'";
                assert_eq!(talk.execute(change, []), Ok(1));
            },
            false,
        ),
        (
            "the record",
            |world, _| {
                let id: String = records(world).query_row("SELECT id FROM verdict", [], |row| row.get(0)).unwrap();
                assert_eq!(look(world, &["artifacts", "remove", &id, "--anyway"]).code(), 0);
            },
            false,
        ),
    ];
    for (name, change, is_right) in changes {
        let world = with_pack(scripted(|_, results| match results {
            [] => keep(PAIR, &[], &PAIRED),
            [made] => check(kept(made, "graph"), kept(made, "right")),
            [_, _] => keep("import time; time.sleep(30)", &[], &[]),
            [_, checked, _] => say_so(format!("Three, by {}.", evidence(checked))),
            _ => unreachable!(),
        }));
        let mut window = at(&world);
        window.send("wheel");
        sees(&mut window, "accepted: art-");
        let is_open = || counted(&world, "SELECT count(*) FROM job WHERE kind = 'python' AND outcome = 'open'") == 1;
        wait("the slow program", is_open);
        drop(window);
        is_quiet();
        change(&world, &results(&world)[0]);
        let before = counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'");
        let mut window = window_of(&world, &["resume", &id_of(&world)], super::panels::SIZE);
        window.until("a place to write", |window| window.place().is_some());
        window.send("/resume");
        sees(&mut window, "Three, by ev-");
        window.until("the end", |window| window.place().is_some() && window.below().contains("commands"));
        window.terminal.listen(Duration::from_millis(500));
        let text = window.terminal.text();
        let (_, end) = text.rsplit_once("Three, by ev-").unwrap();
        assert_eq!(end.contains("The answer cites an accepted check."), is_right, "{name}: {text}");
        assert!(!end.contains("Two colors"), "{name}: {text}");
        // Whoever does not get it hears why.
        assert_eq!(end.contains("could not be confirmed"), !is_right, "{name}: {text}");
        window.leave();
        let checks = counted(&world, "SELECT count(*) FROM job WHERE kind = 'coloring'");
        // Whoever cannot read the files, or knows nothing of the check, does not make it.
        assert_eq!(checks - before, i64::from(!matches!(name, "the bytes" | "the record")), "{name}");
        is_quiet();
    }
}

/// The files are the same and the checker accepts them, but that is not what the record says.
fn a_check_is_only_confirmed_with_the_same_words() {
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        [_, checked] => say_so(format!("Three, by {}.", evidence(checked))),
        _ => unreachable!(),
    }));
    once(&world, &["--compute"], "wheel");
    let id = evidence(&results(&world)[1]).to_owned();
    let same = format!("That is what {id} says.");
    let done = look(&world, &["verify", &id]);
    assert!(done.code() == 0 && done.stdout.contains(&same), "{}", done.stdout);
    records(&world).execute("UPDATE verdict SET claim = 'Two colors are enough.' WHERE id = ?1", [&id]).unwrap();
    let done = look(&world, &["verify", &id]);
    assert!(done.code() == 3 && !done.stdout.contains(&same), "{} {}", done.code(), done.stdout);
    let words = format!("The record of {id} says something else about these files, and nobody has confirmed that.");
    assert!(done.stdout.contains(&words) && !done.stdout.contains("Two colors"), "{}", done.stdout);
    is_quiet();
}
