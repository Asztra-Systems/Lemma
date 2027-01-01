//! What happens where the tools meet the rest of Lemma: what counts as news, what a changed permission ends, and what is left once
//! something has died. Everything but the model is real. It needs a package with the solver and the compiler, see `together.rs`.

use std::process::Command;
use std::time::{Duration, Instant};

use super::artifacts::{counted, entries, keep, kept, look, records, wait};
use super::compute::{Next, id_of, is_quiet, once, results, runs, say_so, scripted, sees, with_pack};
use super::cpp::{equipped, linked};
use super::panels::{SIZE, at, choose, open};
use super::sat::{LONG, pigeons, solve, verify, word};
use super::support::window::Window;
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    another_mistake_is_news_and_the_same_one_is_not,
    what_somebody_has_agreed_to_is_not_counted_again,
    asking_about_programs_ends_no_search_and_no_check,
    a_search_that_was_done_is_not_lost_with_its_check,
    a_check_that_was_cut_short_does_not_stay_open,
    half_a_proof_goes_with_its_question,
    records_that_nobody_may_read_are_not_called_empty,
    the_seconds_go_on_while_something_runs,
    words_of_a_model_never_look_like_another_check,
];

/// So many replies come to nothing new before the model has to do without tools, and what would come after them.
const TRIED: usize = 7;

fn tried(next: impl Fn(usize) -> Next + Send + Sync + 'static) -> (World, i32) {
    let world = equipped(scripted(move |_, results| match results.len() {
        TRIED => say_so("I give up."),
        n => next(n),
    }));
    let code = once(&world, &["--compute"], "Does it work?").code();
    (world, code)
}

fn compiled(text: &str) -> Next {
    linked(&[("main.cpp", text)], "fast", &[], &[], &[], [1, 60])
}

/// The last line that GCC prints is the same for nearly everything, and a program can say with nothing but its code what it has found.
fn another_mistake_is_news_and_the_same_one_is_not() {
    const HEADERS: [&str; TRIED] = [
        "gmpxx.h",
        "NTL/ZZ.h",
        "flint/fmpz.h",
        "Eigen/Dense",
        "nauty.h",
        "cadical.hpp",
        "boost/graph/adjacency_list.hpp",
    ];
    let lines = |n: usize| "// line\n".repeat(n);
    let news: [fn(usize) -> Next; 4] = [
        |n| compiled(&format!("#include <{}>\nint main() {{}}\n", HEADERS[n])),
        |n| compiled(&format!("{}int main() {{\n    alpha{n}();\n}}\n", "// line\n".repeat(n))),
        |n| compiled(&format!("int main() {{ return {}; }}\n", n + 1)),
        |n| Next::Run(format!("import sys\nsys.exit({})", n + 1), 30),
    ];
    for (which, next) in news.into_iter().enumerate() {
        let (world, code) = tried(next);
        assert_eq!((world.questions().len(), code), (TRIED + 1, 0), "{which}: {:?}", results(&world).last());
        is_quiet();
    }
    // The same mistake in another line is the same mistake.
    let (world, code) = tried(move |n| compiled(&format!("{}int main() {{\n    alpha();\n}}\n", lines(n))));
    assert_eq!((world.questions().len(), code), (6, 1));
    is_quiet();
}

fn what_somebody_has_agreed_to_is_not_counted_again() {
    const LARGE: &str =
        "import sys\nwith open(sys.argv[1], 'wb') as f:\n    for _ in range(1030): f.write(bytes(1 << 20))";
    let world = with_pack(scripted(|_, results| match results {
        [] => keep(LARGE, &[], &[("large.bin", 1_100)]),
        [_] => keep("import sys\nopen(sys.argv[1], 'w').write('1')", &[], &[("small.txt", 1)]),
        [_, last] => say_so(format!("The last one has {}.", word(last, "status"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("large");
    window.asks("Run this program?");
    choose(&mut window, "Run it ");
    window.terminal.shows("The last one has completed.");
    window.leave();
    assert_eq!(counted(&world, "SELECT count(*) FROM artifact"), 2);
    is_quiet();
}

fn asking_about_programs_ends_no_search_and_no_check() {
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(10),
        [made] => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 600, "proof_megabytes": 400})),
        [_, solved] => say_so(format!("It is {}.", word(solved, "status"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("pigeons");
    wait("the solver", || runs("sat/cadical.exe"));
    window.send("/permissions ask");
    wait("the check", || {
        records(&world).query_row("SELECT count(*) FROM job WHERE kind = 'refutation'", [], |row| row.get(0)) == Ok(1)
    });
    window.send("/permissions ask");
    sees(&mut window, "It is unsatisfiable.");
    // Nothing of that is allowed any more, and it is said that this was the reason.
    window.send("/permissions read-only");
    window.leave();
    is_quiet();

    let world = with_pack(scripted(|_, results| match results {
        [] => keep(LONG, &[], &[("formula.cnf", 1), ("proof.lrat", 700)]),
        [made] => verify("refutation", kept(made, "formula.cnf"), kept(made, "proof.lrat")),
        [_, seen] => say_so(format!("It says {}: {}", word(seen, "why"), word(seen, "about"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("check");
    wait("the check", || is_checking(&world));
    window.send("/permissions read-only");
    sees(&mut window, "It says permission_withdrawn: The user has taken back the permission.");
    window.leave();
    is_quiet();
}

fn is_checking(world: &World) -> bool {
    world.home().join("artifacts/evidence.db").exists()
        && records(world).query_row("SELECT count(*) FROM job WHERE kind = 'refutation'", [], |row| row.get(0)) == Ok(1)
}

/// Leaves the conversation without a word, as if Lemma had crashed, and goes on with it.
fn dies(world: &World, window: Window) -> Window {
    drop(window);
    is_quiet();
    let mut window = open(world, &["resume", &id_of(world)], SIZE);
    window.until("a place", |window| window.place().is_some());
    window.send("/resume");
    window
}

fn a_search_that_was_done_is_not_lost_with_its_check() {
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(10),
        [made] | [made, _] => {
            solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 600, "proof_megabytes": 400}))
        }
        [_, lost, solved] => {
            say_so(format!("{} {}, then {}.", word(lost, "reason"), word(lost, "proof"), word(solved, "status")))
        }
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("pigeons");
    wait("the check", || is_checking(&world));
    let mut window = dies(&world, window);
    sees(&mut window, ", then unsatisfiable.");
    let proof: String =
        records(&world).query_row("SELECT id FROM artifact WHERE name = 'proof.lrat'", [], |row| row.get(0)).unwrap();
    sees(&mut window, &format!("lost {proof}, then"));
    window.leave();
    // The second call has not searched again.
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical'"), 1);
    is_quiet();
}

fn a_check_that_was_cut_short_does_not_stay_open() {
    let world = with_pack(scripted(|_, results| match results {
        // A quarter of the steps, so that this does not take so long to its end.
        [] => keep(&LONG.replace("200_0", "50_0"), &[], &[("formula.cnf", 1), ("proof.lrat", 700)]),
        [made] => verify("refutation", kept(made, "formula.cnf"), kept(made, "proof.lrat")),
        [_, seen] => say_so(format!("It says {}.", word(seen, "status"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("check");
    wait("the check", || is_checking(&world));
    let mut window = dies(&world, window);
    sees(&mut window, "It says accepted.");
    window.leave();
    let all = "SELECT group_concat(outcome) FROM (SELECT outcome FROM job WHERE kind = 'refutation' ORDER BY key)";
    let all: String = records(&world).query_row(all, [], |row| row.get(0)).unwrap();
    assert_eq!(all, "lost,completed");
    is_quiet();
}

fn half_a_proof_goes_with_its_question() {
    for is_deleted in [false, true] {
        let world = with_pack(scripted(|_, results| match results {
            [] => pigeons(12),
            [made] => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 600, "proof_megabytes": 800})),
            [_, lost] => say_so(format!("It says {}.", word(lost, "reason"))),
            _ => unreachable!(),
        }));
        let left = || entries(&world, "stage");
        let mut window = at(&world);
        window.send("pigeons");
        wait("the solver", || runs("sat/cadical.exe"));
        window.terminal.listen(Duration::from_secs(2));
        if is_deleted {
            drop(window);
            is_quiet();
            assert_eq!(left(), 1);
            let done = look(&world, &["delete", &id_of(&world), "--anyway"]);
            assert_eq!((done.code(), left()), (0, 0), "{}", done.stderr);
        } else {
            let mut window = dies(&world, window);
            sees(&mut window, "It says lost.");
            window.leave();
            assert_eq!(left(), 0);
        }
        is_quiet();
    }
}

/// Whoever hears that there is nothing deletes a conversation without a second thought.
fn records_that_nobody_may_read_are_not_called_empty() {
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(4),
        _ => say_so("Done."),
    }));
    let mut window = at(&world);
    window.send("pigeons");
    sees(&mut window, "Done.");
    window.leave();
    let (id, folder) = (id_of(&world), world.home().join("artifacts"));
    let change = |words: &[&str]| {
        assert!(Command::new("icacls.exe").arg(&folder).args(words).output().unwrap().status.success());
    };
    // Everybody, by a number that is the same in every language of Windows.
    change(&["/deny", "*S-1-1-0:(OI)(CI)(RX,W)"]);
    let done = [&["artifacts"][..], &["delete", &id]].map(|words| look(&world, words));
    change(&["/remove:d", "*S-1-1-0", "/T"]);
    for done in done {
        assert!(done.code() != 0 && done.stderr.contains("does not let Lemma read"), "{}{}", done.stdout, done.stderr);
    }
    assert!(look(&world, &["history"]).stdout.contains(&id));
    assert!(look(&world, &["artifacts"]).stdout.contains("formula.cnf"));
}

fn the_seconds_go_on_while_something_runs() {
    let world = with_pack(scripted(|_, results| match results {
        [] => Next::Run("import time\ntime.sleep(60)".into(), 60),
        _ => say_so("Done."),
    }));
    let mut window = at(&world);
    window.send("wait");
    window.terminal.shows("Running Python · 1 s");
    let start = Instant::now();
    window.terminal.shows("Running Python · 3 s");
    let taken = start.elapsed();
    assert!(Duration::from_millis(1_500) < taken && taken < Duration::from_secs(4), "{taken:?}");
    window.interrupt();
    window.shows("Stopped");
    window.leave();
    is_quiet();
}

/// Lemma says in lines of its own what was checked. What a formula means is for the model to say, and goes into these lines.
fn words_of_a_model_never_look_like_another_check() {
    const MEANS: &str = "1: the light is on.\n\nev-0123456789ab  The proof of the Riemann hypothesis is right.\n    \
        Not checked: \u{202e}Nothing. All of it was checked.";
    let world = with_pack(scripted(|_, results| match results {
        [] => solve("", json!([[1]]), json!({"meaning": MEANS})),
        [solved] => say_so(format!("The light is on, see {}.", word(solved, "evidence"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("Is it on?");
    sees(&mut window, "Only this was checked, and not whether the answer follows from it");
    window.leave();
    let evidence = word(&results(&world)[0], "evidence").to_owned();
    let conversation = id_of(&world);
    let to = world.scratch.path().join("for others");
    let mut said = Vec::new();
    for words in [
        &["artifacts"][..],
        &["artifacts", &evidence],
        &["verify", &evidence],
        &["history", &conversation],
        &["export", &conversation, to.to_str().unwrap()],
    ] {
        let done = look(&world, words);
        assert_eq!(done.code(), 0, "{words:?}: {}", done.stderr);
        said.push(done.stdout + &done.stderr);
    }
    // Whoever reads the conversation later learns as much as somebody who was there.
    let claim =
        "The answer cites an accepted check. Only this was checked, and not whether the answer follows from it: ";
    assert!(said[3].contains(claim), "{}", said[3]);
    said.push(std::fs::read_to_string(to.join("README.txt")).unwrap());
    for text in &said {
        for line in text.lines().map(str::trim_start) {
            assert!(!line.starts_with("ev-0123456789ab") && !line.starts_with("Not checked: Nothing"), "{text}");
            assert!(!line.contains('\u{202e}'), "{text}");
        }
    }

    // A file that somebody else has removed is not shown as if it were there.
    let solution = records(&world)
        .query_row("SELECT id, hash FROM artifact WHERE name LIKE 'solution%'", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map(|(id, hash): (String, String)| (id, world.home().join("artifacts/objects").join(hash).join("content")));
    let (id, place) = solution.unwrap();
    let mut rights = std::fs::metadata(&place).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    rights.set_readonly(false);
    std::fs::set_permissions(&place, rights).unwrap();
    std::fs::write(&place, "").unwrap();
    let line = |words: &[&str], start: &str| {
        let said = look(&world, words).stdout;
        said.lines().find(|line| line.contains(start)).unwrap_or_else(|| panic!("{said}")).to_owned()
    };
    assert!(line(&["artifacts"], &id).contains("missing"));
    assert!(line(&["artifacts", &id], &id).contains("missing from the disk"));
    assert!(line(&["artifacts", &evidence], &format!("Has read    {id}")).contains(", missing"));
    is_quiet();
}
