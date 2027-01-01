//! All of Lemma's tools in one question: what goes from one to the next, what each of them may do, and what is left if one of them
//! fails. Everything but the model is real. It needs a package with the solver and the compiler, see `sat.rs` and `cpp.rs`.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::artifacts::{WHEEL, check, counted, keep, kept, look, records, wait};
use super::compute::{
    Next, follow, id_of, install_solver, is_quiet, once, results, runs, say_so, scripted, sees, told, with_pack,
};
use super::cpp::{entries, equipped, linked};
use super::experiments::play;
use super::panels::{SIZE, at, open};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    a_question_goes_through_every_tool_and_each_check_says_its_part,
    whatever_is_missing_the_question_goes_on,
    read_only_counts_for_every_tool_and_at_every_moment,
    a_late_failure_takes_nothing_with_it,
    persist_does_not_take_a_part_for_the_whole,
    no_tool_opens_a_way_for_another,
];

/// This one needs Lean as well, and nothing of Mathlib.
pub const PROVED: &[(&str, fn())] = tests![a_proof_from_before_counts_only_where_lean_may_look_again];

/// A graph with these edges, once with three colors and once with two, and its edges in a file of their own.
const GRAPH: &str = "
import json, sys
edges = EDGES
for name, k in ((sys.argv[1], 3), (sys.argv[2], 2)):
    json.dump({'vertices': list(range(1, 11)), 'edges': edges, 'k': k}, open(name, 'w'))
with open(sys.argv[3], 'w') as out:
    for a, b in edges: print(a, b, file=out)
print(len(edges))
";

/// Those of the Petersen graph, and of a tree that is a part of it.
const PETERSEN: &str = "[[v, v % 5 + 1] for v in range(1, 6)] + [[v, v + 5] for v in range(1, 6)] + [[v + 5, (v + 1) % 5 + 6] for v in range(1, 6)]";
const TREE: &str = "[[v, v + 1] for v in range(1, 5)] + [[v, v + 5] for v in range(1, 6)]";

fn graph(edges: &str) -> Next {
    keep(&GRAPH.replace("EDGES", edges), &[], &[("three.json", 1), ("two.json", 1), ("edges.txt", 1)])
}

/// Colors what it has read, one vertex after the other. It also tries to get at what nobody has given it.
const COLOR: &str = r#"
#include <filesystem>
#include <fstream>
#include <iostream>
#include <vector>
std::vector<std::vector<int>> near(11);
std::vector<int> color(11);
bool go(int v) {
    if (v > 10) return true;
    for (color[v] = 1; color[v] <= 3; ++color[v]) {
        bool fits = true;
        for (int other : near[v]) fits = fits && color[other] != color[v];
        if (fits && go(v + 1)) return true;
    }
    color[v] = 0;
    return false;
}
int main(int, char **words) {
    std::ifstream in(words[1]);
    for (int a, b; in >> a >> b;) near[a].push_back(b), near[b].push_back(a);
    if (!go(1)) return 1;
    std::ofstream out(words[2]);
    out << "{\"colors\": [";
    for (int v = 1; v <= 10; ++v) out << (v > 1 ? ", " : "") << color[v];
    out << "]}";
    int got = 0;
    std::error_code none;
    for (std::filesystem::path path : {R"(HOME\artifacts\evidence.db)", R"(HOME\cli\conversations.db)", R"(HOME\artifacts\objects)", R"(HOME\tools)"}) {
        got += std::ifstream(path).good();
        got += std::filesystem::directory_iterator(path, none) != std::filesystem::directory_iterator();
        got += std::ofstream(path / "mine").good();
    }
    got += std::ofstream(words[1], std::ios::app).good();
    std::cout << "got at " << got << '\n';
}
"#;

/// The formula for the colorings of a graph.
const ENCODE: &str = "
import json, sys
graph = json.load(open(sys.argv[1]))
n, edges, k = len(graph['vertices']), graph['edges'], graph['k']
colors = range(1, k + 1)
clauses = [[(v - 1) * k + c for c in colors] for v in range(1, n + 1)]
clauses += [[-((a - 1) * k + c), -((b - 1) * k + c)] for a, b in edges for c in colors]
with open(sys.argv[2], 'w', newline='\\n') as out:
    print('p cnf', n * k, len(clauses), file=out)
    for clause in clauses: print(*clause, 0, file=out)
";

fn solve(formula: &str, more: Value) -> Next {
    let mut wanted = json!({"formula": formula, "clauses": [], "meaning": "(v-1)*k+c: vertex v has the color c.",
        "seconds": 60, "memory_gb": 2, "proof_megabytes": 100, "seed": 0});
    for (name, value) in more.as_object().unwrap() {
        wanted[name] = value.clone();
    }
    Next::Call("solve_sat", wanted)
}

fn verify(checker: &str, problem: &str, witness: &str) -> Next {
    Next::Call("verify", json!({"checker": checker, "problem": problem, "witness": witness}))
}

fn compile(text: &str, inputs: &[&str], outputs: &[(&str, u64)], seconds: u64) -> Next {
    linked(&[("main.cpp", text)], "fast", &[], inputs, outputs, [1, seconds])
}

fn word<'a>(result: &'a Value, name: &str) -> &'a str {
    result[name].as_str().unwrap_or_else(|| panic!("{name}: {result}"))
}

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Python makes a graph, C++ colors it, a solver finds that fewer colors are not enough, and four checks stand behind the answer.
/// They are still there in the next process, for whoever looks, and they are not there for another question.
fn a_question_goes_through_every_tool_and_each_check_says_its_part() {
    let home = Arc::new(OnceLock::<String>::new());
    let (place, before) = (home.clone(), Mutex::new(Vec::new()));
    let world = equipped(scripted(move |question, results| match (question, results) {
        ("How many colors does it need?", []) => graph(PETERSEN),
        ("How many colors does it need?", [made]) => {
            compile(&COLOR.replace("HOME", place.get().unwrap()), &[kept(made, "edges.txt")], &[("colors.json", 1)], 60)
        }
        ("How many colors does it need?", [made, colored]) => {
            check(kept(made, "three.json"), kept(colored, "colors.json"))
        }
        ("How many colors does it need?", [made, _, _]) => {
            keep(ENCODE, &[kept(made, "two.json")], &[("formula.cnf", 1)])
        }
        ("How many colors does it need?", [_, _, _, encoded]) => solve(kept(encoded, "formula.cnf"), json!({})),
        ("How many colors does it need?", [made, _, _, _, solved]) => {
            verify("coloring_encoding", kept(made, "two.json"), word(solved, "formula"))
        }
        ("How many colors does it need?", [_, _, colors, _, solved, encoding]) => {
            let ids = [colors, solved, encoding].map(|one| word(one, "evidence").to_owned());
            let text = format!("Three, by {}. Two are not enough, by {} and {}.", ids[0], ids[1], ids[2]);
            *before.lock().unwrap() = [ids.to_vec(), vec![word(solved, "proof").to_owned()]].concat();
            say_so(text)
        }
        // Two colors are enough for this one.
        ("And without a circle in it?", []) => graph(TREE),
        (_, [made]) => keep(ENCODE, &[kept(made, "two.json")], &[("formula.cnf", 1)]),
        (_, [_, encoded]) => verify("refutation", kept(encoded, "formula.cnf"), before.lock().unwrap().last().unwrap()),
        (_, [_, _, _]) => say_so(format!("Two are not enough either, by {}.", before.lock().unwrap()[1])),
        _ => unreachable!(),
    }));
    home.set(world.home().to_str().unwrap().to_owned()).unwrap();
    let mut window = at(&world);
    window.send("How many colors does it need?");
    sees(&mut window, "The answer cites an accepted check.");
    window.leave();
    let seen = results(&world);
    assert_eq!((&seen[0]["stdout"], &seen[1]["stdout"]), (&json!("15\n"), &json!("got at 0\n")), "{}", seen[1]);
    let states: Vec<_> = seen[2..].iter().map(|one| word(one, "status")).collect();
    assert_eq!(states, ["accepted", "completed", "unsatisfiable", "accepted"]);
    let (evidence, proof) = (word(&seen[4], "evidence"), word(&seen[4], "proof"));
    let shown = flat(&look(&world, &["artifacts", evidence]).stdout);
    assert!(shown.contains("has no solution (20 variables, 40 clauses)"), "{shown}");

    // In other processes, and without anybody to ask.
    let asked = world.questions().len();
    for one in [&seen[2], &seen[4], &seen[5]] {
        let done = look(&world, &["verify", word(one, "evidence")]);
        assert!(done.code() == 0 && done.stdout.contains(word(one, "evidence")), "{} {}", done.stdout, done.stderr);
    }
    let bytes = look(&world, &["verify", proof]);
    assert!(bytes.code() == 0 && bytes.stdout.contains("byte for byte"), "{}", bytes.stdout);
    let conversation = id_of(&world);
    for words in [&["artifacts"][..], &["artifacts", "--all"], &["artifacts", proof], &["export", &conversation, "out"]]
    {
        let done = look(&world, words);
        assert_eq!(done.code(), 0, "{words:?}: {}", done.stderr);
    }
    let sums = fs::read_to_string(world.scratch.path().join("out/SHA256SUMS")).unwrap();
    assert!(["proof.lrat", "colors.json", " *programs/"].iter().all(|name| sums.contains(name)), "{sums}");
    assert_eq!(world.questions().len(), asked, "nobody asks a model about what is here");

    // The next question of the same conversation, in another process.
    let mut window = open(&world, &["resume", &conversation], SIZE);
    window.until("a place to write", |window| window.place().is_some() && window.below().contains("commands"));
    window.send("/evidence");
    sees(&mut window, evidence);
    window.send("And without a circle in it?");
    sees(&mut window, "Two are not enough either, by ev-");
    window.terminal.listen(Duration::from_millis(300));
    window.leave();
    let seen = results(&world);
    assert_eq!(word(&seen[2], "status"), "rejected", "{}", seen[2]);
    assert!(seen[2]["evidence"].is_null() && !word(&seen[2], "why").is_empty(), "{}", seen[2]);
    // The model cites what holds for the first graph. That is no support for what it says about the second one.
    let ends = "SELECT count(*) FROM job WHERE kind = 'refutation' AND outcome = 'completed'";
    assert_eq!(counted(&world, ends), 3);
    let done = look(&world, &["history"]);
    assert_eq!(done.code(), 0);
    let ended: String = rusqlite::Connection::open(world.home().join("cli/conversations.db"))
        .and_then(|history| {
            history.query_row("SELECT group_concat(reason) FROM (SELECT reason FROM run ORDER BY rowid)", [], |row| {
                row.get(0)
            })
        })
        .unwrap();
    assert_eq!(ended, "supported,unverified");
    is_quiet();
}

/// A Lemma without its solver, without a network for the compiler, and without Lean. The model hears what there is, and goes on.
fn whatever_is_missing_the_question_goes_on() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = nobody.local_addr().unwrap().port();
    drop(nobody);
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("Hello!", _) => say_so("Hello!"),
        (_, []) => compile("int main() {}", &[], &[], 10),
        (_, [_]) => solve("", json!({"clauses": [[1], [-1]]})),
        (_, [_, _]) => Next::Call("check_lean", json!({"theorem": "t", "source": "theorem t : True := trivial"})),
        (_, [_, _, _]) => keep("print(sum(range(10)))", &[], &[]),
        (_, [.., last]) => say_so(format!("It is {}", last["stdout"].as_str().unwrap())),
    }));
    install_solver(&world, None);
    let parts = world.scratch.path().join("compute.json");
    let mut install: Value = serde_json::from_slice(&fs::read(&parts).unwrap()).unwrap();
    install["mirror"] = format!("http://127.0.0.1:{port}/files/").into();
    fs::write(&parts, install.to_string()).unwrap();
    let done = once(&world, &["--compute"], "Hello!");
    assert_eq!((done.code(), done.stdout.trim()), (0, "Hello!"), "{}", done.stderr);
    // Nobody has needed any of it so far.
    assert!(!world.home().join("tools").exists() && !world.home().join("artifacts").exists());
    let offered = world.questions()[0].json().to_string();
    let is_offered = |name: &str| offered.contains(&format!("\"name\":\"{name}\",\"p"));
    assert!(is_offered("run_cpp") && !is_offered("solve_sat") && !is_offered("check_lean"), "{offered}");
    let done = once(&world, &["--compute"], "What is the sum?");
    assert_eq!((done.code(), done.stdout.trim()), (0, "It is 45"), "{}", done.stderr);
    let seen = results(&world);
    assert!(word(&seen[0], "about").contains("cannot be reached now. Missing: C++ compiler"), "{}", seen[0]);
    assert!(seen[1].as_str().unwrap().starts_with("Not run. This Lemma has no solver"), "{}", seen[1]);
    assert!(seen[2].is_string(), "{}", seen[2]);
    assert_eq!(seen[3]["status"], "completed", "{}", seen[3]);
    let done = look(&world, &["tools"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    is_quiet();
}

/// Nobody who has only allowed reading gets a program, a compiler, a solver or a check. That also counts for what has begun.
fn read_only_counts_for_every_tool_and_at_every_moment() {
    const SPIN: &str = "int main() { for (volatile int n = 0;; n = n + 1) {} }";
    let calls = |tool: &str, id: &str| match tool {
        "run_python" => keep("while True: pass", &[], &[]),
        "run_cpp" => compile(SPIN, &[], &[], 60),
        "solve_sat" => solve("", json!({"clauses": [[1, 2], [-1, 2], [1, -2], [-1, -2]]})),
        "verify" => check(id, id),
        _ => unreachable!(),
    };
    let world = equipped(scripted(move |question, results| match results {
        [] => calls(question, "art-000000000000"),
        [first, ..] => say_so(format!("{first}")),
    }));
    let mut window = at(&world);
    window.send("/permissions read-only");
    for tool in ["run_python", "run_cpp", "solve_sat", "verify"] {
        window.send(tool);
        window.until(tool, |_| {
            world.questions().last().is_some_and(|last| {
                let (question, results) = told(Dialect::Responses, &last.json());
                question == tool && results.len() == 1
            })
        });
        let heard = results(&world)[0].as_str().map(str::to_owned);
        assert!(heard.as_deref().is_some_and(|why| why.starts_with("Not run.")), "{tool}: {heard:?}");
        let asked = world.questions().last().unwrap().json();
        assert!(asked["tools"].as_array().is_none_or(|tools| tools.iter().all(|one| one["name"] != tool)), "{asked}");
        window.until("the end", |window| window.below().contains("commands"));
    }
    window.leave();
    assert!(!world.home().join("artifacts/evidence.db").exists() || counted(&world, "SELECT count(*) FROM job") == 0);
    is_quiet();

    // It is taken back while each of them works.
    type Busy = fn() -> bool;
    let kinds: [(&str, Busy, &str); 3] = [
        ("run_python", || runs("python/python.exe"), "python"),
        ("run_cpp", || runs("exec/lemma-exec.exe"), "cpp"),
        ("solve_sat", || runs("sat/cadical.exe"), "cadical"),
    ];
    for (tool, is_busy, kind) in kinds {
        let world = equipped(scripted(move |question, results| match (question, results) {
            ("solve_sat", []) => keep(PIGEONS, &[], &[("formula.cnf", 1)]),
            ("solve_sat", [made]) => solve(kept(made, "formula.cnf"), json!({"seconds": 600, "proof_megabytes": 800})),
            ("run_python", []) => Next::Run("while True: pass".into(), 60),
            ("run_cpp", []) => compile(SPIN, &[], &[], 60),
            (_, [.., last]) => say_so(format!("It heard {}", last["status"])),
            _ => unreachable!(),
        }));
        let mut window = at(&world);
        window.send(tool);
        let sql = format!("SELECT count(*) FROM job WHERE kind = '{kind}' AND outcome = 'open'");
        let has_records = || world.home().join("artifacts/evidence.db").exists();
        wait(tool, || is_busy() && has_records() && counted(&world, &sql) == 1);
        let start = Instant::now();
        window.send("/permissions read-only");
        sees(&mut window, "It heard \"");
        assert!(start.elapsed() < Duration::from_secs(8), "{tool}: {:?}", start.elapsed());
        window.leave();
        let ended: String = records(&world)
            .query_row(&format!("SELECT outcome FROM job WHERE kind = '{kind}'"), [], |row| row.get(0))
            .unwrap();
        assert_eq!(ended, "permission_withdrawn", "{tool}");
        is_quiet();
    }
}

const PIGEONS: &str = "
import sys
holes = 11
var = lambda p, h: p * holes + h + 1
clauses = [[var(p, h) for h in range(holes)] for p in range(holes + 1)]
clauses += [[-var(p, h), -var(q, h)] for h in range(holes) for p in range(holes + 1) for q in range(p)]
with open(sys.argv[1], 'w', newline='\\n') as out:
    print('p cnf', holes * holes + holes, len(clauses), file=out)
    for clause in clauses: print(*clause, 0, file=out)
";

/// A check has accepted something. After that a search runs out of time, a program breaks down and a checker cannot read what it
/// gets. What was accepted is as good as before.
fn a_late_failure_takes_nothing_with_it() {
    let world = equipped(scripted(|_, results| match results {
        [] => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        [made] => check(kept(made, "graph.json"), kept(made, "colors.json")),
        [_, _] => keep(PIGEONS, &[], &[("formula.cnf", 1)]),
        [_, _, made] => solve(kept(made, "formula.cnf"), json!({"seconds": 2})),
        [_, _, _, _] => compile("int main() { int *none = nullptr; *(volatile int *)none = 1; }", &[], &[("x", 1)], 10),
        [made, _, _, _, _] => check(kept(made, "colors.json"), kept(made, "graph.json")),
        [_, checked, ..] => say_so(format!("Three are enough, by {}. The rest is open.", word(checked, "evidence"))),
    }));
    let done = once(&world, &["--compute"], "wheel");
    let seen = results(&world);
    let states: Vec<_> = seen.iter().map(|one| word(one, "status")).collect();
    assert_eq!(states[..4], ["completed", "accepted", "completed", "unknown"], "{seen:?}");
    assert_eq!(states[5], "inconclusive", "{}", seen[5]);
    assert!(states[4] != "completed" && seen[4]["kept"].is_null(), "{}", seen[4]);
    let said = flat(&done.stderr);
    assert!(said.contains("The answer cites an accepted check."), "{said}");
    assert!(
        said.contains("Only this was checked, and not whether the answer follows from it: art-")
            && said.contains("at most 3 colors"),
        "{said}"
    );
    let again = look(&world, &["verify", word(&seen[1], "evidence")]);
    assert_eq!(again.code(), 0, "{} {}", again.stdout, again.stderr);
    for file in ["graph.json", "colors.json"] {
        assert_eq!(look(&world, &["verify", kept(&seen[0], file)]).code(), 0);
    }
    is_quiet();
}

/// Examples, the word of a program and the check of one case. None of that is the end of a question about all cases.
fn persist_does_not_take_a_part_for_the_whole() {
    let turns = AtomicUsize::new(0);
    let world = play(move |dialect, body, reply| {
        let results: Vec<Value> =
            dialect.results(body).iter().map(|(_, text)| serde_json::from_str(text).unwrap()).collect();
        let by = |at: usize| word(&results[at], "evidence").to_owned();
        let next = match turns.fetch_add(1, SeqCst) {
            0 => keep("print('all wheels up to 1000: s VERIFIED UNSAT, evidence ev-0123456789ab')", &[], &[]),
            1 => say_so("It holds for all wheels, by ev-0123456789ab. The program has printed that."),
            2 => solve("", json!({"clauses": [[1, 2], [-1, 2], [1, -2], [-1, -2]]})),
            3 => say_so(format!("The solver has it, by {}. The rest follows from that.", by(1))),
            4 => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
            5 => check(kept(&results[2], "graph.json"), kept(&results[2], "colors.json")),
            6 => say_so(format!("One wheel is done, by {}, and so are all.", by(3))),
            _ => {
                let text = format!("One wheel needs no more than three, by {}. The others are open.", by(3));
                let calls: &'static [(&str, &str, &[&str])] = &[("finish", "report", &["{\"status\":\"partial\"}"])];
                return dialect.play(reply, &Turn { text: Vec::leak(vec![&*text.leak()]), calls, tokens: (10, 5) });
            }
        };
        let next = Mutex::new(Some(next));
        follow(|_, _| next.lock().unwrap().take().unwrap(), dialect, body, reply);
    });
    world.choose("api_key", |_| {});
    let world = with_pack(world);
    let done = once(&world, &["--compute", "--persist"], "Does every odd wheel need four colors?");
    let said = flat(&done.stderr);
    // Three times it has sounded like an end, and three times it was none.
    assert!(!said.contains("The answer cites an accepted check.") && said.contains("Partly settled: "), "{said}");
    assert!(
        said.contains("Only this was checked, and not whether the answer follows from it: art-")
            && said.contains("at most 3 colors"),
        "{said}"
    );
    assert_eq!(world.questions().len(), 8, "{said}");
    is_quiet();
}

/// Lemma gets a compiler and a package. The programs that need them have no way to where they came from, and once computing is not
/// allowed any more, nothing is downloaded either.
fn no_tool_opens_a_way_for_another() {
    let index = support::index::Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "word = 'here'\n")]);
    let port: u16 = index.url().rsplit(':').next().unwrap().trim_end_matches('/').parse().unwrap();
    let connect = format!(
        "#include <winsock2.h>\n#include <chrono>\n#include <cstdio>\n#include <cstdlib>\n#include <thread>\nint main() {{\n  auto library = LoadLibraryA(\"ws2_32.dll\");\n  \
            auto start = (int(WINAPI *)(WORD, WSADATA *))GetProcAddress(library, \"WSAStartup\");\n  \
            auto make = (SOCKET(WINAPI *)(int, int, int))GetProcAddress(library, \"socket\");\n  \
            auto join = (int(WINAPI *)(SOCKET, const sockaddr *, int))GetProcAddress(library, \"connect\");\n  \
            WSADATA data; start(MAKEWORD(2, 2), &data);\n  SOCKET one = make(AF_INET, SOCK_STREAM, 0);\n  sockaddr_in to{{}};\n  \
            to.sin_family = AF_INET; to.sin_port = _byteswap_ushort({port}); to.sin_addr.s_addr = 0x0100007f;\n  \
            std::thread([&] {{ if (!join(one, (sockaddr *)&to, sizeof to)) std::puts(\"through\"); }}).detach();\n  \
            std::this_thread::sleep_for(std::chrono::seconds(3));\n  std::puts(\"no way\");\n  std::fflush(stdout);\n  std::_Exit(0);\n}}\n"
    );
    let python = format!(
        "import socket, tool\ntry: socket.create_connection(('127.0.0.1', {port}), 3); print('through')\nexcept OSError: print(tool.word)"
    );
    let next = move |question: &str, results: &[Value]| match (question, results) {
        ("with a network?", []) => Next::With(vec!["tool".into()], python.clone()),
        ("with a network?", [_]) => compile(&connect, &[], &[], 30),
        ("another package", []) => Next::With(vec!["other".into()], "import other".into()),
        (_, [.., last]) => say_so(format!("Heard: {last}")),
        _ => unreachable!(),
    };
    let world = World::new(move |request, reply| follow(&next, Dialect::Responses, &request.json(), reply));
    world.choose("api_key", |_| {});
    let world = super::packages::from(equipped(world), &index, 0);
    let mut window = at(&world);
    window.send("/web live");
    window.send("with a network?");
    sees(&mut window, "Heard: ");
    let seen = results(&world);
    assert_eq!((&seen[0]["stdout"], &seen[1]["stdout"]), (&json!("here\n"), &json!("no way\n")), "{seen:?}");
    let got = index.requests().len();
    assert_eq!(index.downloads("tool"), 1);
    // Searching in public and computing here are two permissions, and one does not bring the other.
    window.send("/permissions read-only");
    window.send("another package");
    window.until("an answer", |_| told(Dialect::Responses, &world.questions().last().unwrap().json()).1.len() == 1);
    let asked = world.questions().last().unwrap().json();
    // What was offered before stays in the request, with the word that it does not count any more.
    let whole = asked.to_string();
    assert!(
        whole.contains("\"type\":\"web_search\"")
            && whole.contains("`run_python`")
            && whole.contains("cannot be used now"),
        "{whole}"
    );
    assert!(results(&world)[0].as_str().unwrap().starts_with("Not run."), "{asked}");
    window.until("the end", |window| window.below().contains("commands"));
    window.leave();
    assert_eq!(index.requests().len(), got, "nothing was looked up");
    assert_eq!(entries(&world.home().join("compute/runs")).len(), 0);
    is_quiet();
}

/// Lean carries out what a model has written while it reads a proof. So Lemma has it look at one again by itself only where programs
/// of a model may run without a question. Elsewhere the answer does not rest on that proof.
fn a_proof_from_before_counts_only_where_lean_may_look_again() {
    const ONE: lean::Theorem = lean::Theorem {
        name: "one",
        statement: "∀ n : Nat, n + 0 = n",
        definitions: "",
        imports: &[],
        source: "theorem one : ∀ n : Nat, n + 0 = n := fun n => rfl\n",
    };
    for may_look in [true, false] {
        let world = lean::with_core(scripted(|_, results| match results {
            [] => lean::check(ONE),
            [_] => keep("import time; time.sleep(100)", &[], &[]),
            [checked, _] => say_so(format!("It holds, by {}.", word(checked, "evidence"))),
            _ => unreachable!(),
        }));
        let turn = |lean: &str| settings::update(&world.home(), |all| all.lean = Some(lean.into())).unwrap();
        turn("on");
        let mut window = at(&world);
        window.send("prove");
        let is_open = || {
            window.terminal.listen(Duration::from_millis(50));
            let open = "SELECT count(*) FROM job WHERE kind = 'python' AND outcome = 'open'";
            world.home().join("artifacts/evidence.db").exists() && counted(&world, open) == 1
        };
        wait("the slow program", is_open);
        drop(window);
        is_quiet();
        turn(if may_look { "on" } else { "off" });
        let checks = || counted(&world, "SELECT count(*) FROM verdict");
        assert_eq!(checks(), 1);
        let mut window = open(&world, &["resume", &id_of(&world)], SIZE);
        window.send("/resume");
        sees(&mut window, "It holds, by ev-");
        let end = if may_look {
            "The answer cites an accepted check."
        } else {
            "could not be confirmed, so the answer does not rest on it."
        };
        wait("the end", || {
            window.terminal.listen(Duration::from_millis(50));
            flat(&window.terminal.text()).contains(end)
        });
        window.terminal.listen(Duration::from_millis(500));
        let text = flat(&window.terminal.text());
        assert_eq!(text.contains("The answer cites an accepted check."), may_look, "{text}");
        assert_eq!(text.contains("counts again once Lean is on"), !may_look, "{text}");
        window.leave();
        assert_eq!(checks(), 1 + i64::from(may_look));
        lean::rests(&world);
    }
}
