//! What a check that is made again at the end of a question may not do: run where nothing may run, outlast a permission that somebody
//! takes back, or cost an answer that is there already.

use std::time::{Duration, Instant};

use super::artifacts::{WHEEL, check, counted, keep, kept, records};
use super::compute::{id_of, is_quiet, results, say_so, scripted, with_pack};
use super::lean;
use super::panels::{SIZE, at, open};
use super::*;
use support::window::{Window, enter};

pub const REAL: &[(&str, fn())] =
    tests![nothing_is_checked_again_where_nothing_may_run, whoever_dies_while_a_check_is_made_again_has_the_answer];

pub const LEAN: &[(&str, fn())] = tests![a_permission_that_is_taken_back_ends_a_check_that_is_made_again];

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn wait(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(240), "waiting for {what}");
    }
}

/// The file can be there before its tables are.
fn soft(world: &World, sql: &str) -> i64 {
    let file = world.home().join("artifacts/evidence.db");
    if file.exists() { records(world).query_row(sql, [], |row| row.get(0)).unwrap_or(-1) } else { -1 }
}

/// A path with very many vertices, so that the checker needs some seconds.
const LONG: &str = "
import sys
n = 2000000
with open(sys.argv[1], 'w') as out:
    out.write('{\"vertices\": [' + ','.join(map(str, range(n))) + '], \"edges\": [' + ','.join(f'[{v},{v+1}]' for v in range(n - 1)) + '], \"k\": 2}')
with open(sys.argv[2], 'w') as out:
    out.write('{\"colors\": [' + ','.join('12'[v % 2] for v in range(n)) + ']}')
";

/// Lemma dies after an accepted check, and before the answer that cites it.
fn left_by(world: World) -> World {
    let mut window = at(&world);
    window.send("question");
    wait("the slow program", || {
        window.terminal.listen(Duration::from_millis(20));
        soft(&world, "SELECT count(*) FROM job WHERE kind = 'python' AND outcome = 'open'") == 1
            && soft(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'") == 1
    });
    drop(window);
    is_quiet();
    world
}

fn colored(code: &'static str) -> World {
    left_by(with_pack(scripted(move |_, results| match results {
        [] => keep(code, &[], &[("graph.json", 60), ("colors.json", 60)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        [_, _] => keep("import time; time.sleep(50)", &[], &[]),
        [_, checked, _] => say_so(format!("Enough, by {}.", checked["evidence"].as_str().unwrap())),
        _ => unreachable!(),
    })))
}

fn back(world: &World) -> Window {
    let mut window = open(world, &["resume", &id_of(world)], SIZE);
    window.until("a place to write", |window| window.place().is_some());
    window.send("/resume");
    window
}

fn end_of(window: &mut Window) -> String {
    wait("the end", || {
        window.terminal.listen(Duration::from_millis(50));
        let is_said = flat(&window.terminal.text()).contains("Enough, by ev-");
        is_said && window.place().is_some() && window.below().contains("commands")
    });
    window.terminal.listen(Duration::from_millis(500));
    flat(&window.terminal.text()).rsplit_once("Enough, by ev-").unwrap().1.to_owned()
}

const CHECKS: &str = "SELECT count(*) FROM job WHERE kind = 'coloring'";

fn nothing_is_checked_again_where_nothing_may_run() {
    let world = colored(WHEEL);
    settings::update(&world.home(), |all| all.permission = Some("read-only".into())).unwrap();
    let mut window = back(&world);
    let end = end_of(&mut window);
    assert!(end.contains("could not be confirmed") && !end.contains("cites an accepted check"), "{end}");
    window.leave();
    assert_eq!(counted(&world, CHECKS), 1);
    is_quiet();
}

fn whoever_dies_while_a_check_is_made_again_has_the_answer() {
    let world = colored(LONG);
    let mut window = back(&world);
    let is_open = "SELECT count(*) FROM job WHERE kind = 'coloring' AND outcome = 'open'";
    wait("the check", || {
        window.terminal.listen(Duration::from_millis(5));
        counted(&world, is_open) == 1
    });
    drop(window);
    is_quiet();
    let asked = world.questions().len();
    let mut window = back(&world);
    wait("the end", || {
        window.terminal.listen(Duration::from_millis(50));
        let text = flat(&window.terminal.text());
        text.contains("cites an accepted check") || text.contains("There is nothing to go on with")
    });
    let text = flat(&window.terminal.text());
    assert!(
        text.contains("cites an accepted check") && !text.contains("Nobody knows whether it was answered"),
        "{text}"
    );
    window.leave();
    // Nobody has to pay for the same answer once more.
    assert_eq!(world.questions().len(), asked);
    is_quiet();
}

fn a_permission_that_is_taken_back_ends_a_check_that_is_made_again() {
    const STEADY: lean::Theorem = lean::Theorem {
        name: "one",
        statement: "∀ n : Nat, n + 0 = n",
        definitions: "",
        imports: &[],
        source: "#eval (IO.sleep 8000 : IO Unit)\ntheorem one (n : Nat) : n + 0 = n := rfl\n",
    };
    for words in ["/permissions read-only", "/permissions ask"] {
        let world = lean::equipped(scripted(|_, results| match results {
            [] => lean::check(STEADY),
            [_] => keep("import time; time.sleep(50)", &[], &[]),
            [checked, _] => say_so(format!("Enough, by {}.", checked["evidence"].as_str().unwrap())),
            _ => unreachable!(),
        }));
        settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
        let world = left_by(world);
        let mut window = back(&world);
        wait("the check", || {
            window.terminal.listen(Duration::from_millis(20));
            counted(&world, "SELECT count(*) FROM job WHERE kind = 'lean-check' AND outcome = 'open'") == 1
        });
        window.terminal.listen(Duration::from_secs(2));
        let start = Instant::now();
        window.write(words);
        window.terminal.press(&enter());
        let end = end_of(&mut window);
        // The source alone sleeps for longer.
        assert!(start.elapsed() < Duration::from_secs(6), "{words}: {:?}", start.elapsed());
        assert!(end.contains("could not be confirmed") && !end.contains("cites an accepted check"), "{words}: {end}");
        window.leave();
        assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 1);
        assert_eq!(results(&world).len(), 2);
        is_quiet();
    }
}
