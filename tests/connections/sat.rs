//! Formulas, what a solver says about them, and who has to agree before that counts. The solver, both checkers and the sandbox are
//! real. That needs a package that was built with `-Sat`, see `compute.rs` for the rest.

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use super::artifacts::{check as colors, counted, keep, kept, look, records, wait};
use super::compute::{Next, id_of, is_quiet, once, pack, results, runs, say_so, scripted, sees, with_pack};
use super::panels::{at, open as window_of};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    a_question_becomes_a_formula_and_each_step_is_checked,
    a_wrong_formula_settles_nothing,
    a_right_proof_about_another_formula_says_that_it_is_about_a_formula,
    a_certificate_counts_only_for_its_own_formula,
    a_limit_says_nothing_about_the_formula,
    a_search_can_be_stopped_at_every_step,
    a_question_can_be_changed_and_paused_while_the_solver_works,
    a_lemma_that_dies_does_not_search_again,
    a_solver_that_is_missing_or_another_one_never_runs,
    what_nobody_has_confirmed_is_no_result,
    what_is_on_record_counts_only_for_the_same_bytes,
    a_check_is_only_confirmed_with_the_same_files,
    whoever_asks_for_the_same_again_learns_nothing,
    everything_about_a_formula_can_be_checked_without_lemma,
    a_search_needs_a_yes_only_for_what_it_leaves,
];

/// Only with `LEMMA_LARGE`, because of the time and the room that it takes.
pub const LARGE: &[(&str, fn())] = tests![a_proof_can_be_larger_than_the_memory];

/// Writes a graph and the formula for its colorings, with a table of the variables.
const ENCODE: &str = "
import json, sys
graph, formula, table = sys.argv[1:]
n, edges, k = GRAPH
var = lambda v, c: (v - 1) * k + c
colors = range(1, k + 1)
clauses = [[var(v, c) for c in colors] for v in range(1, n + 1)]
clauses += [[-var(a, c), -var(b, c)] for a, b in edges for c in colors]
json.dump({'vertices': list(range(1, n + 1)), 'edges': edges, 'k': k}, open(graph, 'w'))
with open(formula, 'w', newline='\\n') as out:
    print('c colorings of a graph', file=out)
    print('p cnf', n * k, len(clauses), file=out)
    for clause in clauses: print(*clause, 0, file=out)
json.dump({var(v, c): [v, c] for v in range(1, n + 1) for c in colors}, open(table, 'w'))
";

/// Reads the colors out of a solution.
const DECODE: &str = "
import json, sys
graph, solution, colors = sys.argv[1:]
graph = json.load(open(graph))
true = {int(word) for line in open(solution) if line.startswith('v') for word in line.split()[1:]}
k = graph['k']
json.dump({'colors': [next(c for c in range(1, k + 1) if v * k + c in true) for v in range(len(graph['vertices']))]}, open(colors, 'w'))
";

fn encode(graph: &str) -> Next {
    let outputs = [("graph.json", 1), ("formula.cnf", 1), ("table.json", 1)];
    keep(&ENCODE.replace("GRAPH", graph), &[], &outputs)
}

/// Asks for a solution of a kept formula, or of these clauses.
pub fn solve(formula: &str, clauses: Value, more: Value) -> Next {
    let mut wanted = json!({"formula": formula, "clauses": clauses, "meaning": "(v-1)*k+c: vertex v has the color c.",
        "seconds": 60, "memory_gb": 2, "proof_megabytes": 100, "seed": 0});
    for (name, value) in more.as_object().unwrap() {
        wanted[name] = value.clone();
    }
    Next::Call("solve_sat", wanted)
}

pub fn verify(checker: &str, problem: &str, witness: &str) -> Next {
    Next::Call("verify", json!({"checker": checker, "problem": problem, "witness": witness}))
}

pub fn word<'a>(result: &'a Value, name: &str) -> &'a str {
    result[name].as_str().unwrap_or_else(|| panic!("{name}: {result}"))
}

/// From the graph to an answer about the graph. Each part has a check of its own, and none of them says more than it knows.
fn a_question_becomes_a_formula_and_each_step_is_checked() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("path", []) => encode("(3, [[1, 2], [2, 3]], 2)"),
        ("two", []) => encode("(3, [[1, 2], [2, 3], [1, 3]], 2)"),
        ("three", []) => encode("(3, [[1, 2], [2, 3], [1, 3]], 3)"),
        (_, [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        (_, [made, solved]) => verify("coloring_encoding", kept(made, "graph.json"), word(solved, "formula")),
        ("two", [_, solved, encoded]) => {
            say_so(format!("Two are not enough, see {} and {}.", word(solved, "evidence"), word(encoded, "evidence")))
        }
        (_, [made, solved, _]) => {
            keep(DECODE, &[kept(made, "graph.json"), word(solved, "solution")], &[("colors.json", 1)])
        }
        (_, [made, _, _, read]) => colors(kept(made, "graph.json"), kept(read, "colors.json")),
        (_, [.., checked]) => say_so(format!("They are enough, see {}.", word(checked, "evidence"))),
        _ => unreachable!(),
    }));
    for (question, says, size) in [
        ("path", "satisfiable", "(6 variables, 7 clauses)"),
        ("two", "unsatisfiable", "(6 variables, 9 clauses)"),
        ("three", "satisfiable", "(9 variables, 12 clauses)"),
    ] {
        let done = once(&world, &["--compute"], question);
        let seen = results(&world);
        let (made, solved, encoded) = (&seen[0], &seen[1], &seen[2]);
        assert_eq!((&solved["status"], &encoded["status"]), (&json!(says), &json!("accepted")), "{solved} {encoded}");
        let (graph, formula) = (kept(made, "graph.json"), word(solved, "formula"));
        // What the solver has read is the text of Lemma, and not the file with a comment.
        assert_ne!(formula, kept(made, "formula.cnf"));
        assert!(
            word(solved, "about").ends_with("`formula` is Lemma's own text of the file that was given."),
            "{solved}"
        );
        assert!(word(solved, "claim").contains(size), "{solved}");
        assert!(word(encoded, "claim").contains(&format!("{formula} has a solution exactly if the graph {graph}")));
        assert_eq!(solved["not_checked"][0], "Nobody has checked whether the formula says what the question is about.");
        let answer = flat(&done.stderr);
        assert!(answer.contains("The answer cites an accepted check."), "{answer}");
        // It stays for good, so people see how much it is.
        let left = if says == "satisfiable" { "solution.txt" } else { "proof.lrat" };
        assert!(
            answer.contains(&format!(" · kept formula.cnf, 1 KB · kept {left}, 1 KB lemma: accepted: ")),
            "{answer}"
        );
        if says == "unsatisfiable" {
            assert!(word(solved, "claim").starts_with(&format!("The formula {formula} has no solution (")), "{solved}");
            assert_eq!(answer.matches(&format!("The formula {formula} has no solution")).count(), 2, "{answer}");
            continue;
        }
        // The solution is one of the graph as well, and that is a check of its own.
        assert_eq!(seen[4]["status"], "accepted", "{}", seen[4]);
        let k = if question == "path" { 2 } else { 3 };
        let true_ones: Vec<_> = solved["true_variables"].as_array().unwrap().iter().map(|one| one.as_u64()).collect();
        assert!((1..=3).all(|vertex| true_ones.iter().flatten().any(|one| (one - 1) / k + 1 == vertex)), "{solved}");
    }
    is_quiet();
    // A small one needs no file, and people see what goes on.
    let world = with_pack(scripted(|_, results| match results {
        [] => solve("", json!([[1, 2], [1, -2], [-1, 2, 2], [-1, -2], [3, -3]]), json!({})),
        [solved] => say_so(format!("It has none, see {}.", word(solved, "evidence"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("small");
    sees(&mut window, "accepted: The formula art-");
    sees(&mut window, "has no solution (3 variables, 4 clauses). The proof is art-");
    sees(&mut window, "The answer cites an accepted check.");
    window.send("/artifacts");
    sees(&mut window, "CaDiCaL");
    sees(&mut window, "says unsatisfiable · (v-1)*k+c: vertex v has");
    window.send("/evidence");
    sees(&mut window, "Not checked Nobody has checked whether the formula says what the question is about.");
    window.leave();
    let solved = &results(&world)[0];
    let left = "1 repeated literal and 1 always true clause";
    assert!(word(solved, "about").ends_with(&format!("`formula` leaves out {left}.")), "{solved}");
    let job = text_of(&world, "SELECT id FROM job WHERE kind = 'cadical'");
    let shown = look(&world, &["artifacts", &job]).stdout;
    for text in [
        "a search by CaDiCaL",
        "CaDiCaL 3.0.1 (SHA-256 b8d37ca9",
        "3 variables, 4 clauses",
        "-q --lrat --seed=0 -w solution.txt",
        "60 s, 2 GiB of memory, 100 MB for a proof",
        "Meaning     (v-1)*k+c: vertex v has the color c.",
        "Nobody has checked that the formula means this.",
        &format!("Left out    {left}\n"),
        "proof.lrat",
    ] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    let left_out = text_of(&world, "SELECT json_extract(parameters, '$.left_out') FROM job WHERE kind = 'cadical'");
    assert_eq!(left_out, r#"{"clauses":1,"literals":1}"#);
    is_quiet();
}

/// The formula has no solution, and that is certain. It just is not about the question.
fn a_wrong_formula_settles_nothing() {
    // The ends of an edge would have to differ in every pair of colors.
    let wrong = ENCODE.replace("GRAPH", "(3, [[1, 2], [2, 3], [1, 3]], 3)");
    let wrong = wrong.replace(
        "[-var(a, c), -var(b, c)] for a, b in edges for c in colors",
        "[-var(a, c), -var(b, d)] for a, b in edges for c in colors for d in colors",
    );
    let world = with_pack(scripted(move |_, results| match results {
        [] => keep(&wrong, &[], &[("graph.json", 1), ("formula.cnf", 1), ("table.json", 1)]),
        [made] => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        [made, solved] => verify("coloring_encoding", kept(made, "graph.json"), word(solved, "formula")),
        [_, solved, _] => say_so(format!("Three colors are not enough, see {}.", word(solved, "evidence"))),
        _ => unreachable!(),
    }));
    let done = once(&world, &["--compute"], "three");
    let seen = results(&world);
    assert_eq!((&seen[1]["status"], &seen[2]["status"]), (&json!("unsatisfiable"), &json!("rejected")), "{seen:?}");
    assert!(word(&seen[2], "why").contains("is none of those that it should have"), "{}", seen[2]);
    assert_eq!(seen[2]["evidence"], Value::Null);
    // The answer is wrong, and what stands below it says exactly what was checked.
    let said = flat(&done.stderr);
    let (_, below) = said
        .split_once("Only this was checked, and not whether the answer follows from it: ")
        .unwrap_or_else(|| panic!("{said}"));
    assert!(below.starts_with(&format!("The formula {} has no solution (", word(&seen[1], "formula"))), "{below}");
    assert!(!below.contains("coloring") && said.contains("Not so: "), "{said}");
    is_quiet();
}

/// The cycle with eight vertices has two colors. If two that are three steps apart have to have the same one, there is no way, and the
/// proof of that is right. Whoever only reads what Lemma says about it has to see that it is none about the cycle.
fn a_right_proof_about_another_formula_says_that_it_is_about_a_formula() {
    let forced = ENCODE.replace("GRAPH", "(8, [[v, v % 8 + 1] for v in range(1, 9)], 2)").replace(
        "json.dump({'vertices'",
        "clauses += [[sign * var(1, c), -sign * var(4, c)] for c in colors for sign in (1, -1)]\njson.dump({'vertices'",
    );
    let world = with_pack(scripted(move |question, results| match (question, results) {
        (_, []) => keep(&forced, &[], &[("graph.json", 1), ("formula.cnf", 1), ("table.json", 1)]),
        ("colors", [_]) => keep(
            "import sys; open(sys.argv[1], 'w').write('{\"colors\": [1, 2, 1, 2, 1, 2, 1, 2]}')",
            &[],
            &[("two", 1)],
        ),
        ("colors", [made, two]) => colors(kept(made, "graph.json"), kept(two, "two")),
        ("colors", [.., checked]) => say_so(format!("Two are enough, see {}.", word(checked, "evidence"))),
        (_, [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        (_, [_, solved]) => say_so(format!("C8 is not 2-colorable, see {}.", word(solved, "evidence"))),
        _ => unreachable!(),
    }));
    let below = |question: &str| {
        let said = flat(&once(&world, &["--compute"], question).stderr);
        let (_, below) = said.split_once("follows from it: ").unwrap_or_else(|| panic!("{said}"));
        below.to_owned()
    };
    let said = below("forced");
    let solved = &results(&world)[1];
    let claim = word(solved, "claim");
    assert!(solved["status"] == "unsatisfiable" && said.starts_with(claim), "{solved} {said}");
    assert!(claim.ends_with(" What the formula stands for was not checked with this."), "{claim}");
    let said = below("colors");
    assert!(said.contains(" is a proper coloring of the graph ") && said.contains("at most 2 colors"), "{said}");
    is_quiet();
}

/// Has Lemma keep a file of somebody, and says which ID it has.
fn add(world: &World, name: &str, bytes: impl AsRef<[u8]>) -> String {
    let file = world.scratch.path().join(name);
    fs::write(&file, bytes).unwrap();
    let done = look(world, &["artifacts", "add", file.to_str().unwrap()]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    fs::remove_file(file).unwrap();
    done.stdout.split(' ').next().unwrap().to_owned()
}

/// The first value of the first row.
fn text_of(world: &World, sql: &str) -> String {
    records(world).query_row(sql, [], |row| row.get(0)).unwrap_or_else(|error| panic!("{sql}: {error}"))
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Two variables, and each of the four assignments is ruled out by one clause.
const NONE: &str = "p cnf 2 4\n1 2 0\n1 -2 0\n-1 2 0\n-1 -2 0\n";
const PROOF: &str = "5 1 0 1 2 0\n6 0 5 3 4 0\n";

/// Small files of somebody, some right and most of them wrong. Only the right ones are ever accepted, and only a file that both
/// checkers can read is ever called wrong.
fn a_certificate_counts_only_for_its_own_formula() {
    let binary = |text: &str| {
        let number = |word: &str| {
            let number: i64 = word.parse().unwrap();
            let mut rest = 2 * number.unsigned_abs() + u64::from(number < 0);
            let mut bytes = Vec::new();
            while rest > 127 {
                bytes.push(rest as u8 | 128);
                rest >>= 7;
            }
            bytes.push(rest as u8);
            bytes
        };
        text.lines()
            .flat_map(|line| [vec![b'a'], line.split(' ').flat_map(number).collect()].concat())
            .collect::<Vec<u8>>()
    };
    let world = with_pack(scripted(|_, _| say_so("Nothing.")));
    let (changed, windows) = (NONE.replace("-1 -2 0", "-1 -2 -1 0"), NONE.replace('\n', "\r\n"));
    let (good, short) = (binary(PROOF), binary(PROOF)[..7].to_vec());
    let second = PROOF.replace('6', "4000001").replace('5', "4000000").into_bytes();
    let four = [b"p cnf 2 3\n1 2 0\n1 -2 0\n-1 2 0\n".as_slice(), PROOF.as_bytes()];
    // What it is, the formula, the proof, what `lemma verify` ends with, and what it says.
    type Case<'a> = (&'a str, &'a [u8], &'a [u8], i32, &'a str);
    let cases: &[Case] = &[
        (
            "a proof",
            NONE.as_bytes(),
            PROOF.as_bytes(),
            0,
            "has no solution (2 variables, 4 clauses). The proof is art-",
        ),
        ("the binary form of it", NONE.as_bytes(), &good, 0, "has no solution"),
        ("a formula that says nothing true from the start", b"p cnf 0 1\n0\n", b"", 0, "has no solution"),
        ("a step that does not follow", NONE.as_bytes(), b"5 1 0 1 3 0\n6 0 5 3 4 0\n", 1, "Not so"),
        ("a proof without its end", NONE.as_bytes(), b"5 1 0 1 2 0\n", 1, "Not so"),
        ("a binary one that breaks off", NONE.as_bytes(), &short, 1, "Not so"),
        ("nothing", NONE.as_bytes(), b"", 1, "Not so"),
        ("a solution as a proof", NONE.as_bytes(), b"s SATISFIABLE\nv 1 2 0\n", 1, "Not so"),
        ("a proof in another form, which is right", NONE.as_bytes(), b"1 0\n0\n", 1, "Not so"),
        ("a proof for another formula", four[0], four[1], 1, "Not so"),
        (
            "a formula with one sign changed",
            b"p cnf 2 4\n1 2 0\n1 -2 0\n-1 2 0\n1 -2 0\n",
            PROOF.as_bytes(),
            1,
            "Not so",
        ),
        (
            "a clause of the formula in another place",
            b"p cnf 2 4\n-1 2 0\n1 2 0\n1 -2 0\n-1 -2 0\n",
            PROOF.as_bytes(),
            1,
            "Not so",
        ),
        ("a formula with a comment", &[b"c mine\n", NONE.as_bytes()].concat(), PROOF.as_bytes(), 3, "one form"),
        ("a literal twice", changed.as_bytes(), PROOF.as_bytes(), 3, "one form"),
        (
            "a step that removes what is not there",
            NONE.as_bytes(),
            b"5 1 0 1 2 0\n5 d 99 0\n6 0 5 3 4 0\n",
            3,
            "Lemma's own checker refuses it (the proof removes clause 99, which is not there), and cake_lpr accepts the proof.",
        ),
        (
            "an empty line",
            NONE.as_bytes(),
            b"5 1 0 1 2 0\n\n6 0 5 3 4 0\n",
            3,
            "Lemma's own checker accepts the proof, and cake_lpr refuses it.",
        ),
        // One of them has a place for each number up to this one.
        ("a number that needs a second try", NONE.as_bytes(), &second, 0, "has no solution"),
        (
            "a number that is too large",
            NONE.as_bytes(),
            b"4000000000 1 0 1 2 0\n4000000001 0 4000000000 3 4 0\n",
            3,
            "Lemma's own checker accepts the proof, and cake_lpr has run out of memory.",
        ),
        ("lines as on Windows", windows.as_bytes(), PROOF.as_bytes(), 3, "one form"),
        (
            "a formula with more clauses than it says",
            &[NONE.as_bytes(), b"1 0\n"].concat(),
            PROOF.as_bytes(),
            3,
            "cannot read",
        ),
        ("no formula", b"{}", PROOF.as_bytes(), 3, "cannot read"),
    ];
    for (name, formula, proof, code, says) in cases {
        let ids = [add(&world, "f.cnf", formula), add(&world, "p.lrat", proof)];
        let done = look(&world, &["verify", "refutation", &ids[0], &ids[1]]);
        let said = format!("{name}: {}{}", done.stdout, done.stderr);
        assert!(done.code() == *code && said.contains(says), "{} {said}", done.code());
        // Whoever has found that a proof is wrong has not found that there is a solution.
        let claim = format!("{} is an LRAT proof that the formula {} has no solution", ids[1], ids[0]);
        assert!(*code != 1 || said.contains(&claim), "{said}");
    }
    let tries = "SELECT max(json_array_length(printed, '$.cake_lpr')) || ' ' || min(json_array_length(printed, '$.cake_lpr')) FROM job \
        WHERE kind = 'refutation' AND outcome = 'completed' AND json_type(printed, '$.cake_lpr') = 'array'";
    assert_eq!(text_of(&world, tries), "2 1");
    let some = "c mine\np cnf 4 3\n1 -2 0\n2 3 4 0\n-4 0\n";
    let cases: &[(&str, &str, &str, i32, &str)] = &[
        ("a solution", some, "s SATISFIABLE\nv 1 2 -3 -4 0\n", 0, "satisfies every clause of the formula art-"),
        ("one that leaves out what does not matter", some, "v 1 2\nv -4 0\n", 0, "(4 variables, 3 clauses)"),
        ("one that leaves out what matters", some, "v 1 2 0\n", 1, "does not say what variable 4 is"),
        ("a clause without a true literal", some, "v 1 -2 -3 -4 0\n", 1, "clause 2 has no true literal"),
        ("both of a variable", some, "v 1 2 -2 -4 0\n", 1, "its opposite"),
        // Every clause is true with it, so nobody can say that it does not satisfy them.
        ("a variable too many", some, "v 1 2 -4 5 0\n", 3, "the literal 5"),
        ("a solution for what has none", NONE, "v 1 2 0\n", 1, "clause 4 has no true literal"),
        ("one that breaks off", some, "v 1 2 -3 -4\n", 3, "no 0 at its end"),
        ("a proof as a solution", some, PROOF, 3, "goes on after its 0"),
        ("the word that there is none", some, "s UNSATISFIABLE\n", 3, "cannot read"),
    ];
    for (name, formula, solution, code, says) in cases {
        let ids = [add(&world, "f.cnf", formula), add(&world, "s.txt", solution)];
        let done = look(&world, &["verify", "assignment", &ids[0], &ids[1]]);
        let said = format!("{name}: {}{}", done.stdout, done.stderr);
        assert!(done.code() == *code && said.contains(says), "{} {said}", done.code());
    }
    let graph = r#"{"vertices": ["a", "b"], "edges": [["a", "b"]], "k": 2}"#;
    let exact = "p cnf 4 4\n1 2 0\n4 3 0\n-3 -1 0\n-2 -4 0\n";
    let cases: &[(&str, &str, &str, i32, &str)] = &[
        ("the formula", graph, exact, 0, "at most 2 colors: variable (v-1)*2+c says"),
        (
            "with one color each",
            graph,
            &exact.replace("4 4", "4 6").replace("-3 -1", "-1 -2 0\n-3 -4 0\n-3 -1"),
            0,
            "exactly if",
        ),
        (
            "with one color for one of them",
            graph,
            &exact.replace("4 4", "4 5").replace("-3 -1", "-1 -2 0\n-3 -1"),
            0,
            "exactly if",
        ),
        ("a color too few", graph, &exact.replace("4 3 0", "4 0"), 1, "is the one for proper colorings"),
        ("an edge too few", graph, &exact.replace("-2 -4", "-1 -3"), 1, "the color 2"),
        (
            "something else as well",
            graph,
            &exact.replace("4 4", "4 5").replace("-3 -1", "1 0\n-3 -1"),
            1,
            "clause 3 is none",
        ),
        ("another graph", &graph.replace("\"b\"]]", "\"b\"]], \"x\": 1"), exact, 3, "exactly vertices, edges and k"),
        ("no colors", r#"{"vertices": [1], "edges": [], "k": 0}"#, "p cnf 0 1\n0\n", 0, "exactly if"),
        ("nothing at all", r#"{"vertices": [], "edges": [], "k": 0}"#, "p cnf 0 0\n", 0, "exactly if"),
    ];
    for (name, graph, formula, code, says) in cases {
        let ids = [add(&world, "g.json", graph), add(&world, "f.cnf", formula)];
        let done = look(&world, &["verify", "coloring_encoding", &ids[0], &ids[1]]);
        let said = format!("{name}: {}{}", done.stdout, done.stderr);
        assert!(done.code() == *code && said.contains(says), "{} {said}", done.code());
    }
    let stages =
        counted(&world, "SELECT count(*) FROM verdict WHERE (stage = 'encoding') = (about LIKE '%coloring_encoding%')");
    assert_eq!(stages, counted(&world, "SELECT count(*) FROM verdict"));
    is_quiet();
}

/// More pigeons than holes. The proof for 9 pigeons has 3 MB, that for 10 has 26, and that for 11 takes more than half a minute.
const PIGEONS: &str = "
import sys
pigeons = COUNT
holes = pigeons - 1
sits = lambda p, h: p * holes + h + 1
clauses = [[sits(p, h) for h in range(holes)] for p in range(pigeons)]
clauses += [[-sits(p, h), -sits(q, h)] for h in range(holes) for p in range(pigeons) for q in range(p)]
with open(sys.argv[1], 'w', newline='\\n') as out:
    print('p cnf', pigeons * holes, len(clauses), file=out)
    for clause in clauses: print(*clause, 0, file=out)
";

pub fn pigeons(count: u32) -> Next {
    keep(&PIGEONS.replace("COUNT", &count.to_string()), &[], &[("formula.cnf", 1)])
}

/// Five and a half million short clauses. The solver needs more than one gibibyte for them.
const MANY: &str = "
import sys
n = 2_000_000
with open(sys.argv[1], 'w', newline='\\n') as out:
    print('p cnf', n, 5_500_000, file=out)
    out.writelines(f'{i * 7919 % n + 1} -{(i * 104729 + 13) % n + 1} 0\\n' for i in range(5_500_000))
";

fn a_limit_says_nothing_about_the_formula() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("memory", []) => keep(MANY, &[], &[("formula.cnf", 128)]),
        ("time", []) => pigeons(12),
        (_, []) => pigeons(10),
        ("time", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 2})),
        ("proof", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"proof_megabytes": 5})),
        ("memory", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"memory_gb": 1})),
        ("question", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 3_600})),
        (_, [_, solved]) => say_so(format!("It is {}.", word(solved, "status"))),
        _ => unreachable!(),
    }));
    for (question, reason, says) in [
        ("time", "time_limit", "after 2 seconds without an answer"),
        ("proof", "proof_limit", "larger than the 5 MB"),
        ("memory", "memory_limit", "more than the 1 GiB"),
    ] {
        let done = once(&world, &["--compute"], question);
        // It was ended for it. Nobody has waited until it was done.
        assert_eq!(text_of(&world, "SELECT outcome FROM job WHERE kind = 'cadical' ORDER BY key DESC"), reason);
        // It can take an hour, so somebody who only sees this has to know what goes on. A program takes minutes at most.
        assert!(done.stderr.contains("lemma: Running CaDiCaL. Ctrl+C stops."), "{}", done.stderr);
        assert!(!done.stderr.contains("Running Python"), "{}", done.stderr);
        let seen = results(&world);
        let solved = &seen[1];
        assert_eq!((&solved["status"], &solved["reason"]), (&json!("unknown"), &json!(reason)), "{solved}");
        let about = word(solved, "about");
        assert!(about.contains(says) && about.contains("Nothing follows from this about the formula"), "{solved}");
        assert!(solved["evidence"].is_null() && solved["proof"].is_null(), "{solved}");
        assert!(done.stderr.contains("lemma: CaDiCaL stopped · "), "{}", done.stderr);
        assert!(
            !done.stderr.contains("cites an accepted check") && !done.stderr.contains("accepted"),
            "{}",
            done.stderr
        );
        // Lemma's own text of the formula is there, or the file was that already. A part of a proof is not.
        assert_eq!(word(solved, "formula"), kept(&seen[0], "formula.cnf"));
        assert_eq!(counted(&world, "SELECT count(*) FROM artifact WHERE name IN ('proof.lrat', 'solution.txt')"), 0);
        is_quiet();
    }
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'refutation'"), 0);
    // The question can have less time than the solver.
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(12),
        [made] => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 3_600})),
        _ => unreachable!(),
    }));
    let start = Instant::now();
    let done = once(&world, &["--compute", "--persist", "--time", "5s"], "pigeons");
    assert!(start.elapsed() < Duration::from_secs(15) && done.stderr.contains("time limit"), "{}", done.stderr);
    assert_eq!(text_of(&world, "SELECT outcome FROM job WHERE kind = 'cadical'"), "time_limit");
    is_quiet();
}

/// A proof with very long lines. Lemma's own checker needs seconds for it.
pub const LONG: &str = "
import sys
number = lambda n: bytes([n]) if n < 128 else bytes([n & 127 | 128]) + number(n >> 7)
wide = b'\\x02' + b''.join(number(2 * n) for n in range(4, 1504)) + b'\\0\\x02\\x0a\\x08\\0'
with open(sys.argv[1], 'w', newline='\\n') as out:
    out.write('p cnf 1503 6\\n1 2 0\\n-1 -2 0\\n2 3 0\\n-2 -3 0\\n3 1 0\\n-3 -1 0\\n')
with open(sys.argv[2], 'wb') as out:
    for step in range(7, 200_007):
        out.write(b'a' + number(2 * step) + (wide if step < 200_006 else b'\\x02\\0\\x02\\x0a\\x08\\0'))
        if step > 7: out.write(b'd' + number(2 * step - 2) + b'\\0')
    out.write(b'a' + number(2 * 200_007) + b'\\0' + number(2 * 200_006) + b'\\x04\\x0c\\x06\\0')
";

/// The solver, Lemma's own checker and cake_lpr. What has come of the steps before stays.
fn a_search_can_be_stopped_at_every_step() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("solver", []) => pigeons(12),
        ("own checker", []) => keep(LONG, &[], &[("formula.cnf", 1), ("proof.lrat", 700)]),
        ("own checker", [made]) => verify("refutation", kept(made, "formula.cnf"), kept(made, "proof.lrat")),
        (_, []) => pigeons(10),
        (_, [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"proof_megabytes": 100, "seconds": 600})),
        _ => panic!("{question}: {results:?}"),
    }));
    let mut window = at(&world);
    let known = || records(&world);
    let begun =
        |kind: &str| known().query_row("SELECT count(*) FROM job WHERE kind = ?1", [kind], |row| row.get::<_, i64>(0));
    // Every program in the sandbox has a folder there. Lemma holds the files of all of them before that.
    let works = || {
        let rooms = fs::read_dir(world.home().join("artifacts/stage")).unwrap();
        rooms.flatten().any(|room| room.path().join("work").exists())
    };
    for (at, step) in ["solver", "own checker", "cake_lpr"].into_iter().enumerate() {
        // Two in quick succession would mean that somebody wants to leave.
        window.terminal.listen(Duration::from_millis(1_200));
        window.send(step);
        wait("the second request", || at * 2 + 2 == world.questions().len());
        match step {
            "solver" => {
                wait("the solver", || runs("sat/cadical.exe"));
                window.until("the line about it", |window| window.terminal.text().contains("Running CaDiCaL"));
            }
            "own checker" => {
                wait("the check", || begun("refutation") == Ok(1));
                assert!(!works());
            }
            _ => {
                wait("the check", || begun("refutation") == Ok(2) && works());
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let start = Instant::now();
        window.interrupt();
        window.until("the end", |window| {
            let text = window.terminal.text();
            text.rsplit_once(&format!("› {step}")).is_some_and(|(_, since)| since.contains("Stopped."))
        });
        assert!(start.elapsed() < Duration::from_secs(3), "{step}: {:?}", start.elapsed());
        is_quiet();
    }
    window.leave();
    let searched = "SELECT group_concat(outcome) FROM (SELECT outcome FROM job WHERE kind = 'cadical' ORDER BY key)";
    assert_eq!(text_of(&world, searched), "cancelled,completed");
    let checked =
        "SELECT group_concat(outcome || ' ' || verdict || ' ' || why) FROM job JOIN verdict ON verdict.job = job.key";
    assert_eq!(text_of(&world, checked), "cancelled inconclusive cancelled,cancelled inconclusive cancelled");
    // One of them got as far as cake_lpr, and the other did not.
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'refutation' AND memory > 0"), 1);
    // Whoever wants to know can still have it checked.
    let ids = ["problem", "witness"].map(|role| {
        text_of(
            &world,
            &format!(
                "SELECT artifact.id FROM used JOIN artifact ON artifact.key = used.artifact WHERE used.role = '{role}' ORDER BY used.job DESC"
            ),
        )
    });
    let done = look(&world, &["verify", "refutation", &ids[0], &ids[1]]);
    assert!(done.code() == 0 && done.stdout.contains("(90 variables, 415 clauses)"), "{} {}", done.stdout, done.stderr);
    is_quiet();
}

fn a_question_can_be_changed_and_paused_while_the_solver_works() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("pigeons", []) => pigeons(10),
        ("pigeons", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        ("only for odd n", _) => say_so("Odd ones only."),
        _ => panic!("{question} {results:?}"),
    }));
    let mut window = at(&world);
    window.send("/persist");
    window.send("pigeons");
    wait("the solver", || runs("sat/cadical.exe"));
    window.send("/now only for odd n");
    window.send("/pause");
    // What has begun goes on to its end, with the check, and the result is there afterwards.
    sees(&mut window, "accepted: The formula art-");
    sees(&mut window, "Type /resume to go on");
    window.terminal.listen(Duration::from_millis(300));
    assert_eq!(world.questions().len(), 2);
    is_quiet();
    window.send("/resume");
    sees(&mut window, "Odd ones only.");
    let last = world.questions()[2].json();
    let results = Dialect::Responses.results(&last);
    assert!(results.len() == 2 && results[1].1.contains(r#""status":"unsatisfiable""#), "{results:?}");
    window.leave();
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical'"), 1);
    is_quiet();
}

fn a_lemma_that_dies_does_not_search_again() {
    const PEOPLE: &str =
        "The search with CaDiCaL was interrupted before its result was confirmed. It was not run again.";
    const MODEL: &str = "This search was interrupted before anybody had confirmed a result. It was not run again. A new call with \
        the same arguments goes on with what was kept, or else searches once more.";
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(12),
        [made] => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 600, "proof_megabytes": 800})),
        [_, solved] => say_so(format!("It is {}: {}", word(solved, "status"), word(solved, "about"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("pigeons");
    wait("the solver", || world.questions().len() == 2 && runs("sat/cadical.exe"));
    std::thread::sleep(Duration::from_millis(500));
    // Nothing tells it that it will die.
    drop(window);
    is_quiet();
    let mut window = window_of(&world, &["resume", &id_of(&world)], super::panels::SIZE);
    sees(&mut window, "pigeons");
    window.send("/resume");
    sees(
        &mut window,
        &format!("It is unknown: {MODEL} Nothing follows from this about the formula, in either direction."),
    );
    assert!(flat(&window.terminal.text()).contains(PEOPLE), "{}", window.terminal.text());
    window.leave();
    assert_eq!(world.questions().len(), 3);
    assert_eq!(text_of(&world, "SELECT group_concat(outcome) FROM job WHERE kind = 'cadical'"), "lost");
    // Half of a proof is nowhere.
    assert_eq!(counted(&world, "SELECT count(*) FROM artifact WHERE name = 'proof.lrat'"), 0);
    let own = add(&world, "own.txt", "own");
    assert!(own.starts_with("art-"));
    assert_eq!(super::artifacts::entries(&world, "stage"), 0);
    // The solver is done, and its proof is there. Only the check has not ended.
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(10),
        [made] | [made, _] => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        [_, one, two] => say_so(format!("It was {}, and now it is {}.", word(one, "about"), word(two, "status"))),
        _ => unreachable!(),
    }));
    let mut window = at(&world);
    window.send("pigeons");
    let checks = "SELECT count(*) FROM job WHERE kind = 'refutation'";
    wait("the check", || {
        world.home().join("artifacts/evidence.db").exists()
            && records(&world).query_row(checks, [], |row| row.get::<_, i64>(0)).is_ok_and(|count| count == 1)
    });
    drop(window);
    is_quiet();
    let mut window = window_of(&world, &["resume", &id_of(&world)], (100, 50));
    sees(&mut window, "pigeons");
    window.send("/resume");
    sees(&mut window, "and now it is unsatisfiable.");
    let said = flat(&window.terminal.text());
    assert!(said.contains(PEOPLE) && said.contains(MODEL) && !said.contains("lost"), "{said}");
    window.leave();
    assert_eq!(text_of(&world, "SELECT group_concat(outcome) FROM job WHERE kind = 'cadical'"), "completed");
    is_quiet();
}

/// Somebody has changed a file of the folder, or removed it, or Lemma came without it.
fn a_solver_that_is_missing_or_another_one_never_runs() {
    let clauses = || solve("", json!([[1], [-1]]), json!({}));
    let world = with_pack(scripted(move |_, results| match results {
        [] => clauses(),
        [Value::String(why)] => say_so(why.clone()),
        [solved] => say_so(format!("{}: {}", solved["why"], word(solved, "about"))),
        _ => unreachable!(),
    }));
    let own = pack().unwrap().join("sat");
    let copy = world.scratch.path().join("sat");
    fs::create_dir(&copy).unwrap();
    let again = |name: &str| {
        let _ = fs::remove_file(copy.join(name));
        fs::copy(own.join(name), copy.join(name)).unwrap();
    };
    let names = ["cadical.exe", "cake_lpr.exe", "sat.txt"];
    names.iter().for_each(|name| again(name));
    super::compute::install_solver(&world, Some((&copy, super::compute::sum(&own.join("sat.txt")))));
    let answer = |what: &str, says: &str| {
        let done = once(&world, &["--compute"], what);
        assert!(done.stdout.contains(says), "{what}: {} {}", done.stdout, done.stderr);
    };
    let good = [add(&world, "f.cnf", NONE), add(&world, "p.lrat", PROOF)];
    let check = |says: &str, code: i32| {
        let done = look(&world, &["verify", "refutation", &good[0], &good[1]]);
        assert!(done.code() == code && flat(&(done.stdout + &done.stderr)).contains(says), "{says}");
    };
    // The copy works, so whatever follows is because of what has changed.
    let done = once(&world, &["--compute"], "the copy");
    assert!(done.stderr.contains("accepted: The formula art-"), "{}", done.stderr);
    check("has no solution", 0);
    for name in ["cadical.exe", "cake_lpr.exe"] {
        let mut bytes = fs::read(own.join(name)).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(copy.join(name), bytes).unwrap();
        answer(
            name,
            "\"solver_modified\": Not run. The solver for formulas or the checker for its proofs is not the one",
        );
        check("is not the one that belongs to this Lemma", 3);
        fs::remove_file(copy.join(name)).unwrap();
        answer(name, "\"solver_missing\": Not run. The solver for formulas or the checker for its proofs is missing.");
        check("They belong in the folder `sat` beside this Lemma.", 3);
        again(name);
    }
    // Somebody has changed both, the program and its hash in the list.
    let list = fs::read_to_string(own.join("sat.txt")).unwrap();
    fs::write(copy.join("sat.txt"), list.replace("b8d37ca9", "b8d37ca8")).unwrap();
    answer("the list", "\"solver_modified\"");
    again("sat.txt");
    // Without the folder there is no such tool, and everything else works.
    for (folder, solver, says) in [
        ("gone", true, "They belong in the folder `sat` beside this Lemma."),
        ("none", false, "This Lemma came without the solver for formulas and the checker for its proofs."),
    ] {
        let nowhere = world.scratch.path().join(folder);
        super::compute::install_solver(&world, solver.then_some((&*nowhere, [0; 32])));
        answer(folder, "Not run. This Lemma has no solver for formulas.");
        let asked = world.questions().last().unwrap().json().to_string();
        assert!(!asked.contains("\"name\":\"solve_sat\",\"p") && asked.contains("\"verify\""), "{asked}");
        check(says, 3);
        let solution = add(&world, "s.txt", "v 1 0\n");
        let formula = add(&world, "f.cnf", "p cnf 1 1\n1 0\n");
        assert_eq!(look(&world, &["verify", "assignment", &formula, &solution]).code(), 0);
    }
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical' AND outcome = 'completed'"), 1);
    is_quiet();
}

/// Lemma's own checker finds the proof right, and the other one is a program that knows nothing about proofs. It has its name
/// and is what this Lemma came with.
fn what_nobody_has_confirmed_is_no_result() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("once", [solved]) => say_so(format!("It is {}.", word(solved, "status"))),
        // Each time with a little more time, as if that were something else.
        _ => solve("", json!([[1, 2], [1, -2], [-1, 2], [-1, -2]]), json!({"seconds": 60 + results.len()})),
    }));
    let to = world.scratch.path().join("sat");
    fs::create_dir(&to).unwrap();
    let mut list = String::new();
    for name in ["cadical.exe", "cake_lpr.exe"] {
        let bytes = fs::copy(pack().unwrap().join("sat/cadical.exe"), to.join(name)).unwrap();
        let hash = super::compute::sum(&to.join(name)).map(|byte| format!("{byte:02x}")).concat();
        list += &format!("{hash} {bytes} {name}\n");
    }
    fs::write(to.join("sat.txt"), list).unwrap();
    super::compute::install_solver(&world, Some((&to, super::compute::sum(&to.join("sat.txt")))));
    let done = once(&world, &["--compute"], "once");
    let solved = &results(&world)[0];
    assert_eq!(
        (&solved["status"], &solved["solver_says"]),
        (&json!("unconfirmed"), &json!("unsatisfiable")),
        "{solved}"
    );
    let says = "Lemma's own checker accepts the proof, and cake_lpr has not ended as it should.";
    assert!(word(solved, "about").contains(says) && solved["evidence"].is_null(), "{solved}");
    assert_eq!(done.stdout.trim(), "It is unconfirmed.");
    assert!(done.stderr.contains("the formula is unsatisfiable, and nobody has confirmed that"), "{}", done.stderr);
    assert!(!done.stderr.contains("accepted") && !done.stderr.contains("cites an accepted check"), "{}", done.stderr);
    // Nothing new comes of asking again, so the question ends. In Persist it would go on for as long as somebody pays.
    let done = once(&world, &["--compute", "--persist", "--max-requests", "20"], "again and again");
    assert!(results(&world).iter().all(|one| one["status"] == "unconfirmed"));
    let asked = world.questions().len() - 2;
    assert!(asked <= 12 && done.stderr.contains("without getting any further"), "{asked}: {}", done.stderr);
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical'"), 2);
    is_quiet();
}

/// Whoever asks for the same again gets what is there, but only if it is what it was and about this formula. Otherwise the solver
/// makes it again.
fn what_is_on_record_counts_only_for_the_same_bytes() {
    let said = std::sync::atomic::AtomicU32::new(0);
    let world = with_pack(scripted(move |question, results| match (question, results) {
        ("commented", []) => keep(COMMENTED, &[], &[("mine.cnf", 1)]),
        ("commented", [made]) => solve(kept(made, "mine.cnf"), json!([]), json!({})),
        (id, []) if id.starts_with("art-") => solve(id, json!([]), json!({})),
        ("some", []) => solve("", json!([[1, 2], [1, -2], [-1, 2]]), json!({})),
        ("none", []) => solve("", json!([[1, 2], [1, -2], [-1, 2], [-1, -2]]), json!({})),
        ("three", []) => solve("", json!([[1, 2, 3], [-1], [-2], [-3]]), json!({})),
        (_, [_, ..]) => say_so(format!("This is answer {}.", said.fetch_add(1, std::sync::atomic::Ordering::SeqCst))),
        _ => unreachable!(),
    }));
    const COMMENTED: &str = "
import sys
open(sys.argv[1], 'w', newline='\\n').write('c --quiet=0\\np cnf 2 4\\n1 2 0\\n1 -2 0\\n2 -2 0\\n-1 0\\n')";
    let mut window = window_of(&world, &[], (100, 60));
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
    let mut asked = 0;
    let mut ask = |question: &str| {
        window.send(question);
        sees(&mut window, &format!("This is answer {asked}."));
        asked += 1;
        window.terminal.listen(Duration::from_millis(300));
        (results(&world).pop().unwrap(), counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical'"))
    };
    let is_good = |solved: &Value, says: &str| {
        assert!(solved["status"] == says && solved["evidence"].is_string(), "{says}: {solved}");
    };
    // Lemma's own text is not the file that was given, and it says so.
    let (first, _) = ask("commented");
    is_good(&first, "unsatisfiable");
    assert!(word(&first, "about").contains("without 1 always true clause."), "{first}");
    let (again, searched) = ask("commented");
    is_good(&again, "unsatisfiable");
    assert_eq!((searched, &again["formula"]), (1, &first["formula"]));
    // Somebody has removed the formula. The file that was given is there, but its clauses have other numbers.
    assert_eq!(look(&world, &["artifacts", "remove", word(&first, "formula"), "--anyway"]).code(), 0);
    let given = text_of(&world, "SELECT id FROM artifact WHERE name = 'mine.cnf' ORDER BY key");
    let (again, searched) = ask(&given);
    is_good(&again, "unsatisfiable");
    assert_eq!(searched, 2);
    // Or the proof is not what it was.
    let hash = text_of(&world, &format!("SELECT hash FROM artifact WHERE id = '{}'", word(&again, "proof")));
    let file = world.home().join("artifacts/objects").join(hash).join("content");
    let mut rights = fs::metadata(&file).unwrap().permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "there are no others on Windows")]
    rights.set_readonly(false);
    fs::set_permissions(&file, rights).unwrap();
    fs::write(&file, "4 0 1 2 3 0\n").unwrap();
    let (again, searched) = ask(&given);
    is_good(&again, "unsatisfiable");
    assert_eq!(searched, 3);
    // A record is about another formula than it says.
    let (some, _) = ask("some");
    is_good(&some, "satisfiable");
    for question in ["none", "three"] {
        is_good(&ask(question).0, "unsatisfiable");
    }
    let of = |variables: u8, clauses: u8| {
        format!(
            "kind = 'cadical' AND json_extract(parameters, '$.variables') = {variables} AND json_extract(parameters, '$.clauses') = {clauses}"
        )
    };
    let formula = text_of(&world, &format!("SELECT hash FROM artifact WHERE id = '{}'", word(&some, "formula")));
    let change =
        format!("UPDATE job SET parameters = json_set(parameters, '$.formula', '{formula}') WHERE {}", of(2, 4));
    assert_eq!(records(&world).execute(&change, []).unwrap(), 1);
    is_good(&ask("some").0, "satisfiable");
    // Or its proof is that of another one. Both checkers refuse it, and that is told like any other check that has failed.
    let change = "UPDATE artifact SET (hash, bytes) = (SELECT hash, bytes FROM artifact WHERE name = 'proof.lrat' AND job = (SELECT key \
        FROM job WHERE OTHER)) WHERE name = 'proof.lrat' AND job = (SELECT key FROM job WHERE THIS)";
    let change = change.replace("OTHER", &of(2, 4)).replace("THIS", &of(3, 4));
    assert_eq!(records(&world).execute(&change, []).unwrap(), 1);
    let (refused, _) = ask("three");
    assert_eq!((&refused["status"], &refused["evidence"]), (&json!("unconfirmed"), &Value::Null), "{refused}");
    assert!(word(&refused, "about").contains("The checker has refused its proof: "), "{refused}");
    let said = flat(&window.terminal.text());
    let (_, last) = said.rsplit_once("› three").unwrap();
    assert!(last.contains("rejected: CaDiCaL says that the formula is unsatisfiable. art-"), "{last}");
    assert!(last.contains("Not so: ") && last.contains("Not verified: the check rejected this attempt."), "{last}");
    window.leave();
    is_quiet();
}

/// Somebody has changed the records. The checker looks at what is there now, and that is not what the evidence is about.
fn a_check_is_only_confirmed_with_the_same_files() {
    let world = with_pack(scripted(|_, _| say_so("Nothing.")));
    let formula = add(&world, "f.cnf", NONE);
    // The same proof is right for this one as well. It has one literal less.
    let other = add(&world, "g.cnf", NONE.replace("-1 -2 0", "-1 0"));
    // cake_lpr needs a second try for these numbers.
    let proof = add(&world, "p.lrat", PROOF.replace('6', "4000001").replace('5', "4000000"));
    let done = look(&world, &["verify", "refutation", &formula, &proof]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let evidence = text_of(&world, "SELECT id FROM verdict");
    // Whoever does this without Lemma has to begin with what was enough.
    let to = world.scratch.path().join("export");
    assert_eq!(look(&world, &["export", &evidence, to.to_str().unwrap()]).code(), 0);
    let about = fs::read_to_string(to.join("README.txt")).unwrap();
    assert!(about.contains("cake_lpr --CML_HEAP_SIZE=260 --CML_STACK_SIZE=17 "), "{about}");
    let again = || look(&world, &["verify", &evidence]);
    let done = again();
    let same = format!("That is what {evidence} says.");
    assert!(
        done.code() == 0 && done.stdout.contains(&same) && !done.stdout.contains("another version"),
        "{}",
        done.stdout
    );
    let change = "UPDATE verdict SET about = json_set(about, '$.lemma', '0.0.0') WHERE id = ?1";
    records(&world).execute(change, [&evidence]).unwrap();
    let done = again();
    assert!(done.code() == 0 && done.stdout.contains(&same), "{}", done.stdout);
    assert!(
        done.stdout.contains(&format!("The checker is another version than the one of {evidence}.")),
        "{}",
        done.stdout
    );
    let change = "UPDATE artifact SET (hash, bytes) = (SELECT hash, bytes FROM artifact WHERE id = ?1) WHERE id = ?2";
    records(&world).execute(change, [&other, &formula]).unwrap();
    let done = again();
    assert!(done.code() == 3 && !done.stdout.contains(&same), "{} {}", done.code(), done.stdout);
    let says = format!("These are not the files that {evidence} is about, so nothing was confirmed.");
    assert!(done.stdout.contains(&says) && done.stdout.contains("has no solution"), "{}", done.stdout);
    is_quiet();
}

/// The same question to the solver, or nearly the same. It runs once for each that differs, and the question ends.
fn whoever_asks_for_the_same_again_learns_nothing() {
    type Script = fn(usize) -> Next;
    let scripts: [(&str, Script, i64); 4] = [
        ("the same", |_| solve("", json!([[1, 2], [-1], [-2]]), json!({})), 1),
        ("the same with more time", |at| solve("", json!([[1, 2], [-1], [-2]]), json!({"seconds": 60 + at})), 1),
        (
            "the same with another meaning",
            |at| solve("", json!([[1, 2], [-1], [-2]]), json!({"meaning": format!("Try {at}.")})),
            20,
        ),
        (
            "a formula that is too hard",
            |at| match at {
                0 => pigeons(12),
                _ => unreachable!(),
            },
            20,
        ),
    ];
    for (name, script, most) in scripts {
        let world = with_pack(scripted(move |_, results| match results {
            [made, ..] if made["kept"].is_array() => solve(
                kept(made, "formula.cnf"),
                json!([]),
                json!({"seconds": 1, "meaning": format!("Try {}.", results.len())}),
            ),
            _ => script(results.len()),
        }));
        let done = once(&world, &["--compute", "--persist", "--max-requests", "20"], "try");
        let asked = world.questions().len();
        assert!(asked <= 12, "{name}: {asked} requests: {}", done.stderr);
        let searched = counted(&world, "SELECT count(*) FROM job WHERE kind = 'cadical'");
        assert!((1..=most).contains(&searched), "{name}: {searched}");
        if most == 1 {
            let seen = results(&world);
            assert!(seen.iter().all(|one| one["evidence"] == seen[0]["evidence"]), "{seen:?}");
            let is_again = |one: &Value| word(one, "about").contains("the solver has not run again");
            assert!(!is_again(&seen[0]) && seen[1..].iter().all(is_again), "{seen:?}");
            assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE kind = 'refutation'"), 1);
        }
        is_quiet();
    }
}

/// Runs this in the sandbox, as Lemma does, but without Lemma.
fn boxed(name: &str, words: &[&str], readable: &Path, place: &Path) -> lemma_exec::Outcome {
    let pack = pack().unwrap();
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let place = lemma_exec::place::real(place).unwrap();
    let sat = lemma_exec::place::real(&pack.join("sat")).unwrap();
    let plan = lemma_exec::Plan {
        id: "again".into(),
        program: text(&sat.join(name)),
        arguments: words.iter().map(|word| (*word).to_owned()).collect(),
        readable: vec![text(&sat), text(&lemma_exec::place::real(readable).unwrap())],
        directory: text(&place),
        writable: vec![text(&place)],
        limits: lemma_exec::Limits {
            wall_ms: 60_000,
            cpu_ms: 60_000,
            memory: 2 << 30,
            processes: 1,
            output: 1 << 20,
            disk: 1 << 30,
            files: 100,
        },
    };
    let helper = pack.join("exec/lemma-exec.exe");
    let helper = lemma_exec::supervise::Helper { hash: super::compute::sum(&helper), path: helper };
    lemma_exec::supervise::run(&plan, &helper, lemma_exec::supervise::Desk::new())
}

fn everything_about_a_formula_can_be_checked_without_lemma() {
    // CaDiCaL obeys a comment like this one, and a clause more gives each later one another number.
    let odd = |graph: &str| {
        let code = ENCODE.replace("GRAPH", graph).replace("c colorings of a graph", "c --quiet=0");
        let code = code.replace("clauses = [[", "clauses = [[1, -1, 1]] + [[");
        keep(&code, &[], &[("graph.json", 1), ("formula.cnf", 1), ("table.json", 1)])
    };
    let world = with_pack(scripted(move |question, results| match (question, results) {
        ("two", []) => odd("(5, [[1, 2], [2, 3], [3, 4], [4, 5], [5, 1]], 2)"),
        ("three", []) => odd("(5, [[1, 2], [2, 3], [3, 4], [4, 5], [5, 1]], 3)"),
        (_, [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({"seed": 7})),
        (_, [made, solved]) => verify("coloring_encoding", kept(made, "graph.json"), word(solved, "formula")),
        _ => say_so("That is all."),
    }));
    let mut window = at(&world);
    for question in ["two", "three"] {
        window.send(question);
        window.until(question, |window| {
            let text = window.terminal.text();
            text.rsplit_once(&format!("› {question}")).is_some_and(|(_, since)| since.contains("That is all."))
        });
        window.terminal.listen(Duration::from_millis(300));
    }
    window.leave();
    let id = id_of(&world);
    let to = world.scratch.path().join("for others");
    let done = look(&world, &["export", &id, to.to_str().unwrap()]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let about = fs::read_to_string(to.join("README.txt")).unwrap();
    let record: Value = serde_json::from_slice(&fs::read(to.join("record.json")).unwrap()).unwrap();
    // Each line for Python is true.
    let python = pack().unwrap().join("python/python.exe");
    let commands: Vec<_> = about.lines().filter_map(|line| line.strip_prefix("        python ")).collect();
    assert_eq!(commands.len(), 3, "{about}");
    for words in commands {
        let mut command = std::process::Command::new(&python);
        let done = command.args(["-S", "-B"]).args(words.split(' ')).current_dir(&to).output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        assert!(done.status.code() == Some(40) && said.contains(r#""accepted""#), "{words}: {said}");
    }
    // And the one for the proof, which needs another program. That does not run outside of the sandbox here.
    let words = about.lines().find_map(|line| line.strip_prefix("        cake_lpr ")).unwrap();
    let place = world.scratch.path().join("again");
    fs::create_dir(&place).unwrap();
    let words: Vec<_> =
        words.split(' ').map(|word| word.replace("artifacts/", "..\\for others\\artifacts\\")).collect();
    let words: Vec<_> = words.iter().map(|word| &**word).collect();
    let done = boxed("cake_lpr.exe", &words, &to, &place);
    assert_eq!((done.code, &*done.stdout, &*done.stderr), (Some(0), &b"s VERIFIED UNSAT\n"[..], &b""[..]), "{words:?}");
    // The solver finds the same again, with the formula that the text names. That is not the file that was given.
    assert!(about.contains("the file whose SHA-256 is `parameters.formula` in record.json"), "{about}");
    for job in record["jobs"].as_array().unwrap().iter().filter(|job| job["kind"] == "cadical") {
        let file = |of: &dyn Fn(&&Value) -> bool| record["artifacts"].as_array().unwrap().iter().find(of).unwrap();
        let formula = file(&|one| one["sha256"] == job["parameters"]["formula"]);
        assert_ne!(formula["id"], job["read"][0]["id"]);
        let shown = look(&world, &["artifacts", job["id"].as_str().unwrap()]).stdout;
        assert!(shown.contains("Left out    1 always true clause\n"), "{shown}");
        let formula = format!("..\\for others\\{}", formula["file"].as_str().unwrap().replace('/', "\\"));
        let options = job["parameters"]["options"].as_array().unwrap().iter().map(|one| one.as_str().unwrap());
        let words: Vec<_> = options.chain([&*formula, "proof.lrat"]).collect();
        let done = boxed("cadical.exe", &words, &to, &place);
        let says = job["printed"]["says"].as_str().unwrap();
        assert_eq!((done.code, &*done.stdout), (Some(if says == "satisfiable" { 10 } else { 20 }), &b""[..]));
        let name = if says == "satisfiable" { "solution.txt" } else { "proof.lrat" };
        let made = file(&|one| one["made_by"] == job["id"] && one["name"] == name);
        let sum = super::compute::sum(&place.join(name)).map(|byte| format!("{byte:02x}")).concat();
        assert_eq!(made["sha256"], sum, "{says}");
    }
    // Lemma does it as well, and finds what somebody has done to a file.
    let evidence = record["checks"].as_array().unwrap();
    assert_eq!(evidence.len(), 4);
    for one in evidence {
        let id = one["id"].as_str().unwrap();
        let done = look(&world, &["verify", id]);
        assert!(done.code() == 0 && done.stdout.contains(&format!("That is what {id} says.")), "{}", done.stdout);
        let shown = look(&world, &["artifacts", id]).stdout;
        let is_proof = one["about"]["checker"] == "refutation";
        assert_eq!(shown.contains("and cake_lpr, SHA-256 44d51bab"), is_proof, "{shown}");
        assert_eq!(shown.contains("the one with the list"), !is_proof, "{shown}");
    }
    let proof = record["artifacts"].as_array().unwrap().iter().find(|one| one["name"] == "proof.lrat").unwrap();
    let refuted = evidence.iter().find(|one| one["about"]["checker"] == "refutation").unwrap();
    let (proof, refuted) = (proof["id"].as_str().unwrap(), refuted["id"].as_str().unwrap());
    let done = look(&world, &["artifacts", "remove", proof]);
    assert!(done.code() == 1 && done.stderr.contains(refuted), "{}", done.stderr);
    assert_eq!(look(&world, &["artifacts", "remove", proof, "--anyway"]).code(), 0);
    let done = look(&world, &["verify", refuted]);
    assert!(done.code() == 3 && done.stderr.contains("was removed"), "{}", done.stderr);
    let less = world.scratch.path().join("less");
    assert_eq!(look(&world, &["export", refuted, less.to_str().unwrap()]).code(), 0);
    let about = fs::read_to_string(less.join("README.txt")).unwrap();
    assert!(about.contains("Nobody can check this again from here") && !about.contains("--CML_HEAP_SIZE"), "{about}");
    assert_eq!(look(&world, &["delete", &id]).code(), 1);
    assert_eq!(look(&world, &["delete", &id, "--anyway"]).code(), 0);
    let all = "SELECT (SELECT count(*) FROM job) + (SELECT count(*) FROM artifact) + (SELECT count(*) FROM verdict)";
    assert_eq!((counted(&world, all), super::artifacts::entries(&world, "objects")), (0, 0));
    is_quiet();
}

/// It is Lemma's own program and only reads data. But whatever stays for good can be much.
fn a_search_needs_a_yes_only_for_what_it_leaves() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("little", []) => solve("", json!([[1], [-1]]), json!({})),
        ("much", []) => solve("", json!([[1, 2], [-1]]), json!({"proof_megabytes": 1_024})),
        ("nearly as much", []) | ("a proof before", [_, _]) => {
            solve("", json!([[1, 2], [-1]]), json!({"proof_megabytes": 1_022}))
        }
        ("a proof before", []) => pigeons(9),
        ("a proof before", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        ("long", []) => pigeons(12),
        ("long", [made]) => solve(kept(made, "formula.cnf"), json!([]), json!({})),
        ("a host", []) => say_so("This came from a host."),
        (_, [.., Value::String(why)]) => say_so(why.clone()),
        (_, [.., solved]) => say_so(format!("It is {}: {}", word(solved, "status"), word(solved, "about"))),
        _ => say_so("This came from a host."),
    }));
    let done = once(&world, &["--compute"], "much");
    assert!(done.stdout.contains("more than 1,024 MB for good"), "{} {}", done.stdout, done.stderr);
    // This fits, unless an earlier search has left three megabytes.
    let done = once(&world, &["--compute"], "nearly as much");
    assert!(done.stdout.starts_with("It is satisfiable"), "{} {}", done.stdout, done.stderr);
    let done = once(&world, &["--compute"], "a proof before");
    assert!(done.stdout.contains("more than 1,024 MB for good"), "{} {}", done.stdout, done.stderr);
    let proof = counted(&world, "SELECT max(bytes) FROM artifact WHERE name = 'proof.lrat'");
    assert!(proof > 2 << 20, "{proof}");
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = window_of(&world, &[], (100, 60));
    window.send("little");
    sees(&mut window, "It is unsatisfiable: ");
    window.send("much");
    window.asks("Run this search?");
    super::panels::choose(&mut window, "Do not run");
    sees(&mut window, "Not run. The user has seen this and has said no.");
    window.terminal.listen(Duration::from_millis(300));
    window.send("much");
    let panel = flat(&window.asks("Run this search?"));
    assert!(panel.contains("CaDiCaL came with Lemma") && panel.contains("a proof of up to 1024 MB"), "{panel}");
    let shown = flat(&window.terminal.text().replace('│', ""));
    assert!(shown.contains("(v-1)*k+c: vertex v has the color c. Its clauses: [1,2] [-1]"), "{shown}");
    super::panels::choose(&mut window, "Run it ");
    sees(&mut window, "It is satisfiable: ");
    // Whoever takes the permission back ends what is running, and it does not look as if they had stopped it.
    window.send("/permissions auto");
    window.send("long");
    wait("the solver", || runs("sat/cadical.exe"));
    window.send("/permissions read-only");
    sees(&mut window, "It is unknown: The user has taken back the permission while the solver was running.");
    window.terminal.listen(Duration::from_millis(300));
    window.send("little");
    window.until("the refusal", |window| {
        let text = flat(&window.terminal.text());
        text.rsplit_once("› little").is_some_and(|(_, since)| since.contains("Not run."))
    });
    window.leave();
    let searched = "SELECT group_concat(outcome) FROM (SELECT outcome FROM job WHERE kind = 'cadical' ORDER BY key)";
    assert_eq!(text_of(&world, searched), "completed,completed,completed,completed,permission_withdrawn");
    // A host never gets this, whatever is installed and allowed.
    settings::update(&world.home(), |all| all.permission = Some("auto".into())).unwrap();
    world.save("host-exposition/openai", HOST_KEY);
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
    host.line();
    host.send(&start("s1", Some("api_key")));
    while host.event()["event"] != "finished" {}
    shut_down(host);
    let asked = super::compute::bodies(&world).pop().unwrap();
    assert_eq!(Dialect::Responses.offered(&asked), 0, "{asked}");
    is_quiet();
}

/// Writes a proof with so many steps, each of which has so many literals more than it needs. Each step also removes the one
/// before, so nobody has to remember them.
fn write_steps(file: &Path, steps: u64, more: u64) {
    fn number(value: u64, to: &mut Vec<u8>) {
        let mut rest = 2 * value;
        while rest > 127 {
            to.push(rest as u8 | 128);
            rest >>= 7;
        }
        to.push(rest as u8);
    }
    let mut wide = Vec::new();
    [1].into_iter().chain(4..4 + more).for_each(|literal| number(literal, &mut wide));
    let hints = [0, 2, 10, 8, 0];
    let mut out = std::io::BufWriter::with_capacity(1 << 20, fs::File::create_new(file).unwrap());
    let mut line = Vec::new();
    for step in 7..7 + steps {
        line.clear();
        line.push(b'a');
        number(step, &mut line);
        line.extend(if step + 1 < 7 + steps { &*wide } else { &[2] });
        line.extend(hints);
        if step > 7 {
            line.push(b'd');
            number(step - 1, &mut line);
            line.push(0);
        }
        out.write_all(&line).unwrap();
    }
    line.clear();
    line.push(b'a');
    number(7 + steps, &mut line);
    line.push(0);
    number(6 + steps, &mut line);
    line.extend([4, 12, 6, 0]);
    out.write_all(&line).unwrap();
    out.into_inner().unwrap();
}

/// A proof with many short steps, one with more than a gibibyte, and one that the solver has found. Takes some minutes and up to
/// 4 GB of the disk, which are free again after that.
fn a_proof_can_be_larger_than_the_memory() {
    use std::os::windows::fs::FileExt;
    let world = with_pack(scripted(|_, results| match results {
        [] => pigeons(11),
        [made] => solve(kept(made, "formula.cnf"), json!([]), json!({"seconds": 600, "proof_megabytes": 600})),
        [_, solved] => say_so(format!("It is {}.", word(solved, "status"))),
        _ => unreachable!(),
    }));
    let place = world.scratch.path();
    // This takes longer than any other test waits.
    let run = |words: &[&str]| {
        let done = world.lemma(words).stdin(std::process::Stdio::null()).output().unwrap();
        let [stdout, stderr] = [done.stdout, done.stderr].map(|text| String::from_utf8(text).unwrap());
        support::Finished { status: done.status, stdout, stderr }
    };
    for (steps, more) in [(6_500_000, 0), (1_000_000, 600)] {
        let formula = format!("p cnf {} 6\n1 2 0\n-1 -2 0\n2 3 0\n-2 -3 0\n3 1 0\n-3 -1 0\n", more + 3);
        let formula = add(&world, "f.cnf", formula);
        let file = place.join("proof.lrat");
        write_steps(&file, steps, more);
        let bytes = fs::metadata(&file).unwrap().len();
        assert!(more == 0 || bytes > 1 << 30, "{bytes}");
        let check = |what: &str, code: i32, says: &str| {
            let start = Instant::now();
            let done = run(&["artifacts", "add", file.to_str().unwrap()]);
            assert_eq!(done.code(), 0, "{}", done.stderr);
            let proof = done.stdout.split(' ').next().unwrap().to_owned();
            let copied = start.elapsed();
            let done = run(&["verify", "refutation", &formula, &proof]);
            println!("{bytes} bytes, {what}: copied {copied:.1?}, checked {:.1?}", start.elapsed() - copied);
            assert!(done.code() == code && done.stdout.contains(says), "{what}: {} {}", done.stdout, done.stderr);
            assert_eq!(look(&world, &["artifacts", "remove", &proof, "--anyway"]).code(), 0);
        };
        check("right", 0, "has no solution");
        // Two thirds of it are right.
        let open = fs::OpenOptions::new().read(true).write(true).open(&file).unwrap();
        let mut some = vec![0; 4_096];
        open.seek_read(&mut some, bytes / 3 * 2).unwrap();
        let at = some.windows(4).position(|four| four == [2, 10, 8, 0]).unwrap() as u64;
        open.seek_write(&[12], bytes / 3 * 2 + at + 1).unwrap();
        check("one wrong step", 1, "Not so");
        open.seek_write(&[10], bytes / 3 * 2 + at + 1).unwrap();
        open.set_len(bytes - 8).unwrap();
        check("without its end", 1, "Not so");
        drop(open);
        fs::remove_file(&file).unwrap();
    }
    let start = Instant::now();
    let done = run(&["run", "--auth", "api-key", "--compute", "pigeons"]);
    println!("11 pigeons: {:.1?}", start.elapsed());
    assert_eq!(done.stdout.trim(), "It is unsatisfiable.", "{}", done.stderr);
    let proof = counted(&world, "SELECT max(bytes) FROM artifact WHERE name = 'proof.lrat' AND job IS NOT NULL");
    assert!(proof > 200_000_000, "{proof}");
    is_quiet();
}
