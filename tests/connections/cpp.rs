//! C++ and C: how the compiler gets here, what it makes of what a model writes, and that neither of them can do more than it
//! should. The compiler, the linker and the sandbox are real. The archive with them comes from a server on this computer, out of
//! the folder that `LEMMA_TOOLS` names.

use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use support::index::Index;
use support::window::Window;

use super::artifacts::counted;
use super::compute::{Next, bodies, id_of, is_quiet, once, results, say_so, scripted, sees, with_pack};
use super::panels::{at, choose};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    a_compiler_comes_once_and_only_when_a_program_needs_it,
    a_compiler_that_is_something_else_is_never_used,
    a_compiler_works_whatever_the_user_is_called,
    programs_do_what_they_should,
    what_does_not_compile_says_why_and_can_be_corrected,
    whatever_ends_a_program_is_told,
    a_checked_program_says_where_something_is_undefined,
    numbers_are_the_same_as_elsewhere,
    what_gives_other_numbers_than_on_linux_is_told,
    every_standard_header_can_be_checked,
    variables_that_are_too_large_together_are_told_apart_from_everything_else,
    a_program_gets_no_more_memory_than_the_user_allows,
    the_first_thread_that_ends_a_program_finishes_what_it_says,
    nothing_that_a_source_says_reaches_what_is_not_its_own,
    kept_files_go_in_and_out,
    a_program_is_compiled_once_for_its_question,
    a_program_that_somebody_has_changed_is_compiled_again,
    what_the_compiler_says_never_tells_where_it_was,
    whoever_stops_or_pauses_does_not_wait_for_the_compiler,
    somebody_is_asked_and_sees_all_of_it,
    python_and_cpp_find_the_same,
    a_lemma_that_dies_while_compiling_leaves_nothing_that_anybody_uses,
];

const ARCHIVE: &str = "w64devkit-x64-2.12.1.7z.exe";

pub fn real_tools() -> Option<PathBuf> {
    std::env::var_os("LEMMA_TOOLS").map(PathBuf::from)
}

pub fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Has the children of this world get their tools from here.
pub fn from(world: World, index: &Index) -> World {
    let path = world.scratch.path().join("compute.json");
    let mut parts: Value = serde_json::from_slice(&read(&path)).unwrap();
    parts["mirror"] = format!("{}/files/", index.url()).into();
    fs::write(path, parts.to_string()).unwrap();
    world
}

/// A server that has the compiler.
fn server() -> &'static Index {
    static SERVER: OnceLock<Index> = OnceLock::new();
    SERVER.get_or_init(|| {
        let index = Index::start();
        // The compiler, and what MSYS2 has.
        for entry in fs::read_dir(real_tools().unwrap()).unwrap().flatten().filter(|entry| entry.path().is_file()) {
            index.put(entry.file_name().to_str().unwrap(), read(entry.path()));
        }
        index
    })
}

/// A world with the compiler in it, which stays between runs of these tests.
pub fn equipped(world: World) -> World {
    let world = from(with_pack(world), server());
    let kept = real_tools().unwrap().join("kept");
    fs::create_dir_all(&kept).unwrap();
    fs::create_dir_all(world.home()).unwrap();
    lead(&world.home().join("tools"), &kept);
    world
}

/// Makes a folder that is another one.
fn lead(from: &Path, to: &Path) {
    let mut words = std::process::Command::new("cmd.exe");
    assert!(words.args(["/d", "/c", "mklink", "/J"]).arg(from).arg(to).output().unwrap().status.success());
}

/// A program of these files.
fn program(files: &[(&str, &str)], build: &str, inputs: &[&str], outputs: &[(&str, u64)], seconds: u64) -> Next {
    linked(files, build, &[], inputs, outputs, [1, seconds])
}

/// The same with public source code.
pub fn sourced(text: &str, build: &str, libraries: &[&str], sources: Value) -> Next {
    match linked(&[("main.cpp", text)], build, libraries, &[], &[], [1, 60]) {
        Next::Call(name, mut wanted) => {
            wanted["sources"] = sources;
            Next::Call(name, wanted)
        }
        other => other,
    }
}

/// The same with these libraries, so much memory in GiB and so many seconds.
pub fn linked(
    files: &[(&str, &str)],
    build: &str,
    libraries: &[&str],
    inputs: &[&str],
    outputs: &[(&str, u64)],
    [memory, seconds]: [u64; 2],
) -> Next {
    let files: Vec<_> = files.iter().map(|(name, text)| json!({"name": name, "text": text})).collect();
    let outputs: Vec<_> = outputs.iter().map(|(name, most)| json!({"name": name, "megabytes": most})).collect();
    Next::Call(
        "run_cpp",
        json!({"files": files, "standard": "c++20", "build": build, "libraries": libraries, "inputs": inputs,
            "outputs": outputs, "memory_gb": memory, "seconds": seconds}),
    )
}

fn main_of(text: &str) -> Next {
    program(&[("main.cpp", text)], "fast", &[], &[], 60)
}

const HELLO: &str = "#include <iostream>\nint main() { std::cout << 6 * 7 << \"\\n\"; }\n";

pub fn entries(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// Runs each of these after the other in one question, and returns what the model hears of them.
pub fn all_of(programs: Vec<Next>) -> (Vec<Value>, String, World) {
    let count = programs.len();
    let programs = Mutex::new(programs.into_iter().map(Some).collect::<Vec<_>>());
    let world = equipped(scripted(move |_, results| match programs.lock().unwrap().get_mut(results.len()) {
        Some(next) => next.take().expect("each of them once"),
        None => say_so("That is all."),
    }));
    let done = once(&world, &["--compute"], "try");
    assert_eq!(done.stdout.trim(), "That is all.", "{}", done.stderr);
    let seen = results(&world);
    assert_eq!(seen.len(), count);
    (seen, done.stderr, world)
}

fn a_compiler_comes_once_and_only_when_a_program_needs_it() {
    let index = Index::start();
    index.put(ARCHIVE, read(real_tools().unwrap().join(ARCHIVE)));
    let world = from(
        with_pack(scripted(|question, results| match (question, results) {
            ("without", _) => say_so("No program."),
            ("python", []) => Next::Run("print(1)".into(), 30),
            (_, []) => main_of(HELLO),
            (_, [one, ..]) => say_so(one["stdout"].as_str().unwrap_or("nothing")),
        })),
        &index,
    );
    let tools = |words: &[&str]| finish(&mut world.lemma(&[&["tools"], words].concat()), b"");
    let done = tools(&[]);
    assert!(done.stdout.contains("Not here  cpp ") && done.stdout.contains("69 MB from github.com"), "{}", done.stdout);
    for question in ["without", "python"] {
        assert_eq!(once(&world, &["--compute"], question).code(), 0);
    }
    assert!(index.requests().is_empty() && !world.home().join("tools/parts").exists(), "nobody has asked for C++");
    let done = once(&world, &["--compute"], "six times seven");
    assert_eq!(done.stdout.trim(), "42", "{}", done.stderr);
    assert!(done.stderr.contains("Downloading C++ compiler (GCC 16.2.0 of w64devkit 2.12.1) from github.com, 69 MB"));
    assert!(done.stderr.contains("C++ completed · ") && done.stderr.contains("compiled in "), "{}", done.stderr);
    assert_eq!(index.requests().len(), 1);
    // From here on it works without a network, and in every other question.
    index.vanish();
    let done = once(&world, &["--compute"], "again");
    assert!(done.stdout.trim() == "42" && !done.stderr.contains("Downloading"), "{}", done.stderr);
    assert!(entries(&world.home().join("tools/new")).is_empty());
    let done = tools(&[]);
    assert!(done.stdout.contains("cpp ") && !done.stdout.contains("Not here  cpp"), "{}", done.stdout);
    // Whoever has changed a file of it gets another one, or none.
    let part = world.home().join("tools/parts").join(&entries(&world.home().join("tools/parts"))[0]);
    let changed = part.join("files/w64devkit/include/stdio.h");
    let whole = read(&changed);
    fs::write(&changed, [&*whole, b"\n#error changed\n"].concat()).unwrap();
    let done = once(&world, &["--compute"], "now?");
    assert_eq!(done.stdout.trim(), "nothing", "{}", done.stderr);
    assert!(
        done.stderr.contains("C++ did not run. It needs something that is not on this computer"),
        "{}",
        done.stderr
    );
    fs::write(&changed, whole).unwrap();
    assert_eq!(once(&world, &["--compute"], "and now?").stdout.trim(), "42");
    let done = tools(&["remove", "cpp"]);
    assert!(done.code() == 0 && done.stdout.contains("Not here  cpp"), "{} {}", done.stdout, done.stderr);
    assert!(!part.exists());
    assert_eq!(tools(&["remove", "cpp"]).code(), 1);
    let done = tools(&["add", "cpp"]);
    assert!(done.code() == 1 && done.stderr.contains("cannot be reached now"), "{}", done.stderr);
    // What is no tool can only be a library, and nobody can ask for one now.
    assert_eq!(tools(&["add", "fortran"]).code(), 1);
    assert_eq!(tools(&["add", "for/tran"]).code(), 2);
    is_quiet();
}

fn a_compiler_that_is_something_else_is_never_used() {
    let whole = read(real_tools().unwrap().join(ARCHIVE));
    let mut other = whole.clone();
    let middle = other.len() / 2;
    other[middle] ^= 1;
    for (what, bytes, tries) in
        [("one bit is different", other, 3), ("half of it", whole[..middle].to_vec(), 3), ("a page", b"no".to_vec(), 3)]
    {
        let index = Index::start();
        index.put(ARCHIVE, bytes);
        let world = from(
            with_pack(scripted(|_, results| match results {
                [] => main_of(HELLO),
                [one, ..] => say_so(one["why"].as_str().unwrap()),
            })),
            &index,
        );
        let done = once(&world, &["--compute"], "six times seven");
        assert_eq!(done.stdout.trim(), "tool_damaged", "{what}: {}", done.stderr);
        assert_eq!(index.requests().len(), tries, "{what}");
        assert!(entries(&world.home().join("tools/parts")).is_empty(), "{what}");
        assert!(entries(&world.home().join("tools/new")).is_empty(), "{what}");
    }
    is_quiet();
}

/// The home of most people is below a folder with their name.
fn a_compiler_works_whatever_the_user_is_called() {
    let world = from(
        with_pack(scripted(|_, results| match results.len() {
            0 => main_of(HELLO),
            1 => program(&[("main.cpp", HELLO)], "checked", &[], &[], 60),
            2 => main_of("int other();\nint main() { return other(); }\n"),
            3 => main_of(
                "#include <algorithm>\n#include <list>\nint main() { std::list<int> l; std::sort(l.begin(), l.end()); }\n",
            ),
            _ => say_so("Done."),
        })),
        server(),
    );
    let home = world.scratch.path().join("Zoë d'Łuk 数 #1");
    fs::rename(world.home(), &home).unwrap();
    lead(&world.home(), &home);
    let done = once(&world, &["--compute"], "six times seven");
    let seen = results(&world);
    for one in &seen[..2] {
        assert_eq!((&one["stdout"], &one["warnings"]), (&json!("42\n"), &Value::Null), "{one} {}", done.stderr);
    }
    for (one, what) in seen[2..].iter().zip(["undefined reference to `other()'", "gcc/lib/gcc/"]) {
        let said = one["stderr"].as_str().unwrap();
        assert!(said.contains(what) && !said.contains(":\\") && !said.contains(":/"), "{said}");
    }
    is_quiet();
}

fn programs_do_what_they_should() {
    let features = [
        ("main.cpp", include_str!("cpp/features.cpp")),
        ("graph.hpp", include_str!("cpp/graph.hpp")),
        ("twice.c", "unsigned long long twice(unsigned long long n) { typeof(n) m = n; return m + n; }\n"),
    ];
    let builds = ["fast", "native", "checked"];
    let (seen, said, world) = all_of(builds.map(|build| program(&features, build, &[], &[], 60)).into());
    for (result, build) in seen.iter().zip(builds) {
        assert_eq!(result["status"], "completed", "{build}: {result}");
        assert!(result["warnings"].is_null(), "{build}: {result}");
        let lines: Vec<_> = result["stdout"].as_str().unwrap().lines().collect();
        let expected = [
            "30! = 265252859812191058636308480000000",
            "petersen 15 0 12",
            "sums 4999950000 4999950000 processors 2",
            "p(100) = 190569292 popcount 8 C 42",
            "mt 9981545732273789042 regex 1 zeta 1.64493",
            // Nothing of the program before is there.
            "arguments 1 files 0",
            "bytes 4",
        ];
        assert_eq!(lines, expected, "{build}");
    }
    let (third, _, _) = all_of(vec![program(&[("third.c", THIRD)], "fast", &[], &[], 60)]);
    assert_eq!(third[0]["stdout"], "0.333333333333333 1.41421356237\n", "{}", third[0]);
    let own = world.scratch.path().file_name().unwrap().to_str().unwrap();
    assert!(!said.contains(own) && !seen.iter().any(|one| one.to_string().contains(own)), "{seen:?}");
    is_quiet();
}

/// Two C libraries know two kinds of `long double`, and whoever prints one with the wrong one gets any number at all.
pub const THIRD: &str =
    "#include <stdio.h>\n#include <math.h>\nint main(void) { printf(\"%.15Lf %.12Lg\\n\", 1.0L / 3, sqrtl(2.0L)); }\n";

fn what_does_not_compile_says_why_and_can_be_corrected() {
    let long =
        "#include <algorithm>\n#include <list>\nint main() { std::list<int> l; std::sort(l.begin(), l.end()); }\n";
    let (seen, said, _) = all_of(vec![
        main_of("#include <iostream>\nint main() { std::cout << six * 7; }\n"),
        main_of(HELLO),
        main_of(long),
        main_of("int other();\nint main() { return other(); }\n"),
        main_of("#include <boost/integer.hpp>\nint main() {}\n"),
        program(&[("only.hpp", "int a;")], "fast", &[], &[], 60),
        main_of("int main() { int unused = 1; }\n"),
        // What a source says about where it is stands in there, and what it says to a terminal is text.
        main_of("#line 7 \"C:\\\\secret.cpp\"\n#error \x1b[31mred\nint main() {}\n"),
    ]);
    let status: Vec<_> = seen.iter().map(|one| one["status"].as_str().unwrap_or("none")).collect();
    let expected = ["not_compiled", "completed", "not_compiled", "not_compiled", "not_compiled", "none", "completed"];
    assert_eq!(status[..7], expected);
    let stderr = |at: usize| seen[at]["stderr"].as_str().unwrap();
    assert!(stderr(0).contains("main.cpp:2:27: error: 'six' was not declared in this scope"), "{}", stderr(0));
    assert_eq!(seen[1]["stdout"], "42\n");
    assert!((500..24_800).contains(&stderr(2).len()) && stderr(2).contains("error: "), "{}", stderr(2).len());
    assert!(stderr(3).contains("undefined reference to `other()'"), "{}", stderr(3));
    assert!(stderr(4).contains("boost/integer.hpp: No such file or directory"), "{}", stderr(4));
    assert!(seen[5].as_str().unwrap().contains("at least one of them no header"), "{}", seen[5]);
    assert!(!seen[6].to_string().contains("32 bits"), "{}", seen[6]);
    assert!(seen[6]["warnings"].as_str().unwrap().contains("unused variable 'unused'"), "{}", seen[6]);
    assert!(seen[7]["status"] == "not_compiled" && !said.contains('\x1b'), "{}", seen[7]);
    // Where all this is on the disk is nobody's business.
    for one in &seen {
        let one = one.to_string().replace("C:\\\\\\\\secret", "").replace("C:\\\\secret", "");
        assert!(!one.contains(":\\\\") && !one.contains(":/") && !one.contains("w64devkit"), "{one}");
    }
    assert!(said.contains("C++ did not compile · "), "{said}");
    is_quiet();
}

fn whatever_ends_a_program_is_told() {
    let head = "#include <cstdio>\n#include <cstdlib>\n#include <stdexcept>\n#include <vector>\n";
    let with =
        |body: &str| main_of(&format!("{head}int main(int c, char **) {{ std::printf(\"before\\n\"); {body} }}"));
    let deep = format!(
        "{head}int deep(int n) {{ volatile int a[100]; a[n % 100] = n; return n ? deep(n + 1) + a[n % 100] : 0; }}\n\
            int main() {{ return deep(1); }}"
    );
    let forever = "for (volatile int i = 0;; i = i + 1) if (i == 0) std::fflush(stdout);";
    let (seen, said, _) = all_of(vec![
        with("throw std::runtime_error(\"no such graph\");"),
        with("throw c;"),
        with("std::fflush(stdout); volatile int *p = nullptr; return *p;"),
        main_of(&deep),
        with("volatile int zero = c - 1; std::fflush(stdout); return 100 / zero;"),
        with("std::abort();"),
        with("return 7;"),
        with("std::vector<char> all; for (;;) { all.resize(all.size() + (64 << 20), 1); }"),
        program(
            &[("main.cpp", &format!("{head}int main() {{ std::printf(\"before\\n\"); {forever} }}"))],
            "fast",
            &[],
            &[],
            2,
        ),
        with("for (;;) std::puts(\"again and again and again and again\");"),
        with(
            "FILE *f = std::fopen(\"big\", \"w\"); std::vector<char> a(1 << 20); for (;;) std::fwrite(a.data(), 1, a.size(), f);",
        ),
        // The C library ends other threads in another way than the first one.
        main_of(
            "#include <cstdio>\n#include <stdexcept>\n#include <thread>\nint main() {\n  std::printf(\"before\\n\");\n  \
                std::thread([] { throw std::out_of_range(\"in a thread\"); }).join();\n}\n",
        ),
        // Windows would not start this, and nobody would know why.
        main_of("static char all[1100u << 20];\nint main(int c, char **) { all[c] = 1; return all[2 * c]; }\n"),
    ]);
    let of = |at: usize, name: &str| seen[at][name].as_str().unwrap_or_default().to_owned();
    let expected = [
        (
            0,
            "nonzero_exit",
            "ended by an exception that nobody has caught: std::runtime_error\nwhat(): no such graph\n",
        ),
        (1, "nonzero_exit", "ended by an exception that nobody has caught: int\n"),
        (2, "nonzero_exit", "crashed: access violation\n"),
        (3, "nonzero_exit", "crashed: stack overflow\n"),
        (4, "nonzero_exit", "crashed: integer division by zero\n"),
        (5, "nonzero_exit", "ended by abort()\n"),
        (7, "nonzero_exit", "ended by an exception that nobody has caught: std::bad_alloc\nwhat(): std::bad_alloc\n"),
        (11, "nonzero_exit", "ended by an exception that nobody has caught: std::out_of_range\nwhat(): in a thread\n"),
    ];
    for (at, status, stderr) in expected {
        assert_eq!((&*of(at, "status"), &*of(at, "stderr")), (status, stderr), "{}", seen[at]);
    }
    for at in [0, 1, 2, 4, 5, 7, 8, 11] {
        assert_eq!(of(at, "stdout"), "before\n", "{}", seen[at]);
    }
    let codes: Vec<_> = seen[..7].iter().map(|one| one["exit_code"].to_string().replace('"', "")).collect();
    assert_eq!(codes, ["3", "3", "0xc0000005", "0xc00000fd", "0xc0000094", "3", "7"]);
    assert_eq!([8, 9, 10].map(|at| of(at, "status")), ["time_limit", "output_limit", "disk_limit"]);
    // Whoever has not flushed something hears that it can be missing, and nobody else does.
    let is_told = |at: usize| of(at, "about").contains("What it had printed and not flushed by then is lost.");
    assert_eq!([2, 3, 4, 8, 10].map(is_told), [true; 5]);
    assert_eq!([0, 1, 5, 6, 7, 11].map(is_told), [false; 6]);
    assert_eq!(of(12, "status"), "memory_limit", "{}", seen[12]);
    assert!(of(12, "about").contains("Its global and static variables alone take 1100 MiB"), "{}", seen[12]);
    assert!(said.contains("C++ stopped · time limit reached"), "{said}");
    is_quiet();
}

fn a_checked_program_says_where_something_is_undefined() {
    let head = "#include <climits>\n#include <memory>\n#include <numeric>\n#include <optional>\n#include <string>\n\
        #include <vector>\nint main(int c, char **) {\n";
    let cases = [
        (
            "int x = 1; for (int i = 0; i < 40; ++i) x *= 3; return x;",
            "main.cpp:8:43: signed integer overflow in a multiplication",
        ),
        (
            "long long f = 1; for (int i = 1; i <= 25; ++i) f *= i; return f > 0;",
            "signed integer overflow in a multiplication",
        ),
        ("static int a[4]; return a[c + 3];", "index outside of an array"),
        ("return 1 << (c + 31);", "shift by too much"),
        ("return 7 / (c - 1);", "division by zero"),
        ("double d = 1e20 * c; return int(d);", "does not fit the integer type"),
        ("std::vector<int> v(3); return v[c + 5];", "out-of-bounds"),
        ("return __builtin_clz(c - 1);", "count of leading or trailing zeros"),
        ("int *p = c > 9 ? &c : nullptr; return *p;", "null pointer"),
        ("static char a[9]; return *reinterpret_cast<int *>(a + c);", "not aligned"),
        ("std::string s = \"abc\"; return s[c + 5];", "basic_string"),
        ("std::optional<int> none; return *none;", "gcc/"),
        // Here a header of the library does what nobody may, and the compiler writes down where that is.
        ("std::vector<int> v{INT_MAX, c}; return std::accumulate(v.begin(), v.end(), 0);", "gcc/lib/gcc/"),
        ("std::unique_ptr<int> none; return *none;", "the C++ library was used in a way that it does not allow"),
    ];
    let programs =
        cases.iter().map(|(body, _)| program(&[("main.cpp", &format!("{head}{body}\n}}\n"))], "checked", &[], &[], 60));
    let (seen, _, _) = all_of(programs.collect());
    for (result, (body, why)) in seen.iter().zip(cases) {
        assert_eq!((&result["status"], &result["exit_code"]), (&json!("nonzero_exit"), &json!(3)), "{body}: {result}");
        assert!(result["stderr"].as_str().unwrap().contains(why), "{body}: {result}");
        let text = result.to_string();
        assert!(!text.contains(":\\\\") && !text.contains(":/") && !text.contains("~/"), "{result}");
    }
    is_quiet();
}

/// Both compilers, for programs with libraries and without.
const KITS: [&[&str]; 2] = [&[], &["gmp"]];

fn numbers_are_the_same_as_elsewhere() {
    let text = include_str!("cpp/numbers.cpp");
    for libraries in KITS {
        let one = |build| linked(&[("main.cpp", text)], build, libraries, &[], &[], [1, 60]);
        let (seen, _, _) = all_of(["fast", "native", "checked"].map(one).into());
        for result in seen {
            // The numbers in the first two lines are what Python prints for these.
            let right = "1 1.9316265431711902e-310\n1.7533805082422143e-12 -0.85220084976718879 2.6881038582144647e+43\n6.7508120017926952e+29\nerrors 1 1 and 0\nwrong 0 in C\n";
            assert_eq!(result["stdout"], right, "{libraries:?}: {result}");
        }
    }
    // Whoever writes such a function has it, and gets the others from where everybody has them.
    let own = "#include <math.h>\n#include <stdio.h>\ndouble sin(double x) { return x + 41; }\n\
        int main(void) { volatile double x = 1, y = 1e22; printf(\"%g %.6f\\n\", sin(x), cos(y)); }\n";
    let own = |libraries| linked(&[("own.c", own)], "fast", libraries, &[], &[], [1, 60]);
    let (seen, _, _) = all_of(KITS.map(own).into());
    assert!(seen.iter().all(|one| one["stdout"] == "42 0.523215\n"), "{seen:?}");
    let own = |libraries| linked(&[("own.c", OWN)], "fast", libraries, &[], &[], [1, 60]);
    let (seen, _, _) = all_of(KITS.map(own).into());
    for one in seen {
        let right = "0.5 1 7 8 9 (10,0) mine\n0.479426 0.877583 1.12838 0.4795 (0.481212,0)\nmine\n";
        assert_eq!((&one["stdout"], &one["exit_code"]), (&json!(right), &json!(4)), "{one}");
    }
    is_quiet();
}

/// Has functions of its own with the names of some that Lemma puts in place of others, and calls their relatives.
const OWN: &str = "#include <complex.h>\n#include <math.h>\n#include <stdio.h>\n#include <stdlib.h>\n\
    void sincos(double x, double *s, double *c) { *s = x; *c = 2 * x; }\n\
    double lgamma(double x) { return x + 7; }\ndouble acosh(double x) { return x + 8; }\nlong double erfl(long double x) { return x + 9; }\n\
    double complex casin(double complex z) { return z + 10; }\nchar *setlocale(int a, const char *b) { return a ? \"\" : (char *)b; }\n\
    void abort(void) { puts(\"mine\"); exit(4); }\n\
    int main(void) {\n  volatile double none = 0;\n  volatile float half = 0.5f;\n  double s, c;\n  float x = half;\n  sincos(x, &s, &c);\n  \
    double complex a = casin(none), b = casinh(half);\n  \
    printf(\"%g %g %g %g %Lg (%g,%g) %s\\n\", s, c, lgamma(none), acosh(none), erfl(none), creal(a), cimag(a), setlocale(0, \"mine\"));\n  \
    printf(\"%g %g %g %Lg (%g,%g)\\n\", sinf(x), cosf(x), tgamma(half) - 0.644074, erfcl(half), creal(b), cimag(b));\n  abort();\n}\n";

fn what_gives_other_numbers_than_on_linux_is_told() {
    let head = "#include <algorithm>\n#include <cmath>\n#include <cstdio>\n#include <cstdlib>\n#include <random>\n";
    let with = |body: &str| main_of(&format!("{head}int main() {{ {body} }}\n"));
    let (seen, _, _) = all_of(vec![
        with("volatile unsigned a = 100000; unsigned long long p = 1UL * a * a; std::printf(\"%llu\\n\", p);"),
        with("volatile double x = 5e9; auto n = std::lround(x); std::printf(\"%lld\\n\", (long long)n);"),
        with(
            "int most = 0; for (int i = 0; i < 1000000; ++i) most = std::max(most, std::rand()); std::printf(\"%d\\n\", most);",
        ),
        with("volatile double x = 5e9; std::printf(\"%lld\\n\", std::llround(x) + 1ULL);"),
        with("std::mt19937 g(7); long long x = g() % 9 - 100; std::printf(\"%d\\n\", x < 0);"),
        with("std::mt19937 g(7); std::uniform_int_distribution<int> d(-100, -92); std::printf(\"%d\\n\", d(g) < 0);"),
    ]);
    let said = |at: usize| seen[at]["warnings"].as_str().unwrap_or_default();
    // That these are wrong is what somebody has to hear.
    assert_eq!([0, 2].map(|at| &seen[at]["stdout"]), ["1410065408\n", "32767\n"], "{seen:?}");
    let rest = "which has 32 bits here and 64 on Linux. long long and std::int64_t have 64.\n";
    assert_eq!(said(0), format!("Note of Lemma: this uses `long` (1UL), {rest}"));
    assert_eq!(said(1), format!("Note of Lemma: this uses `long` (lround), {rest}"));
    assert!(
        said(2).starts_with("Note of Lemma: rand() gives at most 32767 here, and 2147483647 on Linux."),
        "{}",
        said(2)
    );
    assert_eq!((&seen[3]["stdout"], said(3)), (&json!("5000000001\n"), ""));
    assert_eq!(seen[4]["stdout"], "0\n", "{}", seen[4]);
    assert!(
        said(4).starts_with("Note of Lemma: what std::mt19937 gives has the type unsigned int here"),
        "{}",
        said(4)
    );
    assert_eq!((&seen[5]["stdout"], said(5)), (&json!("1\n"), ""));
    is_quiet();
}

fn every_standard_header_can_be_checked() {
    let one = |(standard, libraries): (&str, &'static [&str])| {
        let files = [("main.cpp", include_str!("cpp/headers.cpp"))];
        let Next::Call(name, mut wanted) = linked(&files, "checked", libraries, &[], &[], [1, 60]) else {
            unreachable!()
        };
        wanted["standard"] = standard.into();
        Next::Call(name, wanted)
    };
    let cases = [("c++17", KITS[0]), ("c++20", KITS[0]), ("c++23", KITS[0]), ("c++23", KITS[1])];
    let (seen, _, _) = all_of(cases.map(one).into());
    let printed: Vec<_> = seen.iter().map(|one| one["stdout"].as_str().unwrap_or("nothing")).collect();
    assert_eq!(printed, ["2017\n", "2020\n", "2023\n", "2023\n"], "{seen:?}");
    is_quiet();
}

fn variables_that_are_too_large_together_are_told_apart_from_everything_else() {
    let one = |megabytes: u64| {
        format!(
            "#include <cstdio>\nstatic char a[{megabytes}ull << 20];\nint main(int c, char **) {{\n  \
                for (size_t i = 0; i < sizeof a; i += 4096) a[i] = c;\n  std::printf(\"%d\\n\", a[4096]);\n}}\n"
        )
    };
    // The file of a program says its size with 32 bits, so the last two of these look like small ones there.
    let three = "#include <cstdio>\nchar a[1500u << 20], b[1500u << 20], c[1500u << 20];\n\
        int main(int n, char **) { a[n] = b[n] = c[n] = 1; std::printf(\"%d\\n\", a[1]); }\n";
    let cases = [(one(1800), 2), (one(1950), 4), (one(2047), 4), (one(3000), 4), (three.into(), 4), (one(5000), 4)];
    for (text, memory) in cases {
        let (seen, _, _) = all_of(vec![linked(&[("main.cpp", &text)], "fast", &[], &[], &[], [memory, 60])]);
        if memory == 2 {
            assert_eq!((&seen[0]["stdout"], &seen[0]["warnings"]), (&json!("1\n"), &Value::Null), "{}", seen[0]);
            continue;
        }
        let about = seen[0]["about"].as_str().unwrap();
        assert_eq!(seen[0]["status"], "memory_limit", "{text} {}", seen[0]);
        assert!(about.contains("take more than about 1.9 GiB") && about.contains("std::vector"), "{text} {about}");
    }
    is_quiet();
}

/// It asks for 5 GiB at once and touches little of that.
fn a_program_gets_no_more_memory_than_the_user_allows() {
    const LARGE: &str = "#include <cstdio>\n#include <cstdlib>\nint main() {\n  char *volatile a = (char *) std::malloc(5ull << 30);\n  \
        if (a) a[4ull << 30] = 1;\n  std::puts(a ? \"got it\" : \"nothing\");\n}\n";
    const STATIC: &str = "#include <cstdio>\nstatic volatile char a[1200u << 20];\nint main(int n, char **) { a[n] = 1; std::puts(\"ran\"); }\n";
    let run = |memory_gb: Option<u64>, text: &'static str, asked: u64| {
        let world = equipped(scripted(move |_, results| match results {
            [] => linked(&[("main.cpp", text)], "fast", &[], &[], &[], [asked, 7_000]),
            _ => say_so("That is all."),
        }));
        let ceiling = lemma::compute::Ceiling { seconds: 7_200, memory_gb };
        settings::update(&world.home(), |all| all.compute = Some(ceiling)).unwrap();
        let done = once(&world, &["--compute"], "try");
        assert_eq!(done.code(), 0, "{}", done.stderr);
        results(&world).remove(0)
    };
    for (allowed, asked, printed) in [(Some(8), 8, "got it\n"), (Some(8), 2, "nothing\n"), (None, 8, "nothing\n")] {
        let seen = run(allowed, LARGE, asked);
        assert_eq!(seen["stdout"], printed, "{allowed:?} {asked} {seen}");
    }
    let about = run(Some(1), STATIC, 3)["about"].as_str().unwrap().to_owned();
    assert!(about.contains("it may use 1 GiB. Make them smaller."), "{about}");
    let about = run(Some(2), STATIC, 1)["about"].as_str().unwrap().to_owned();
    assert!(about.contains("Set `memory_gb` higher, up to 2, or"), "{about}");
    is_quiet();
}

fn the_first_thread_that_ends_a_program_finishes_what_it_says() {
    let text = |end: &str| {
        format!(
            "#include <atomic>\n#include <cassert>\n#include <cstdio>\n#include <cstdlib>\n#include <stdexcept>\n#include <thread>\nstd::atomic<int> here{{0}};\n\
                void end() {{ ++here; while (here < 2) {{}} {end} }}\n\
                int main() {{\n  for (int i = 1; i <= 100000; ++i) std::printf(\"%d\\n\", i);\n  \
                std::thread one(end), other(end);\n  one.join(), other.join();\n}}\n"
        )
    };
    let thrown = text("throw std::runtime_error(\"no such graph\");");
    let failed = text("assert(here < 0);");
    let given_up = text("std::abort();");
    let overflow = text("volatile int a = 2147483647; a = a + here;");
    for libraries in KITS {
        for (text, build, why) in [
            (
                &thrown,
                "fast",
                "ended by an exception that nobody has caught: std::runtime_error\nwhat(): no such graph\n",
            ),
            (&failed, "fast", "Assertion failed: here < 0, file main.cpp, line 8\n"),
            (&given_up, "fast", "ended by abort()\n"),
            (&overflow, "checked", "signed integer overflow in an addition\n"),
        ] {
            let (seen, _, _) = all_of(vec![linked(&[("main.cpp", text)], build, libraries, &[], &[], [1, 60])]);
            assert_eq!(seen[0]["exit_code"], 3, "{}", seen[0]);
            assert!(seen[0]["stdout"].as_str().unwrap().ends_with("\n99999\n100000\n"), "{}", seen[0]);
            assert!(seen[0]["stderr"].as_str().unwrap().contains(why), "{}", seen[0]["stderr"]);
        }
        // The first one waits for something that the other one holds, so neither of them would ever end.
        let held = "#include <atomic>\n#include <chrono>\n#include <cstdio>\n#include <cstdlib>\n#include <thread>\nstd::atomic<bool> has = false;\n\
            int main() {\n  std::puts(\"lost\");\n  std::thread one([] {\n    _lock_file(stdout);\n    has = true;\n    \
            std::this_thread::sleep_for(std::chrono::milliseconds(500));\n    std::abort();\n  });\n  \
            while (!has) {}\n  std::abort();\n}\n";
        let (seen, _, _) = all_of(vec![linked(&[("main.cpp", held)], "fast", libraries, &[], &[], [1, 30])]);
        assert_eq!(seen[0]["exit_code"], 3, "{}", seen[0]);
        assert!(seen[0]["stderr"].as_str().unwrap().contains("ended by two threads at once"), "{}", seen[0]);
    }
    is_quiet();
}

fn nothing_that_a_source_says_reaches_what_is_not_its_own() {
    let outside = Scratch::new();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "\"SYNTHETIC-MARKER-7431\"\n").unwrap();
    let path = secret.to_str().unwrap().replace('\\', "/");
    let twice = path.replace('/', "\\\\");
    let gone = outside.path().join("made.txt").to_str().unwrap().replace('\\', "/");
    let (seen, _, world) = all_of(vec![
        main_of(&format!(
            "#include <cstdio>\nconst char *s =\n#include \"{path}\"\n;\nint main() {{ std::puts(s); }}\n"
        )),
        main_of(&format!(
            "#include <cstdio>\nconst char s[] = {{\n#embed \"{path}\"\n,0}};\nint main() {{ std::puts(s); }}\n"
        )),
        main_of(&format!(
            "#include <cstdio>\nasm(\".data\\ns: .incbin \\\"{path}\\\"\\n.byte 0\\n.text\");\nextern \"C\" char s[] asm(\"s\");\nint main() {{ std::puts(s); }}\n"
        )),
        main_of(&format!(
            "#include <cstdio>\n#if __has_include(\"{path}\")\n#error found\n#endif\nint main() {{ std::puts(\"nothing\"); }}\n"
        )),
        main_of(&format!(
            "#include <cstdio>\n#include <cstdlib>\n#include <windows.h>\nint main() {{\n  FILE *f = std::fopen(\"{path}\", \"r\");\n  \
                std::printf(\"read %d\\n\", f != nullptr);\n  std::printf(\"write %d\\n\", std::fopen(\"{gone}\", \"w\") != nullptr);\n  \
                std::printf(\"system %d\\n\", std::system(\"whoami > {twice}2\"));\n  \
                std::printf(\"delete %d\\n\", (int)DeleteFileA(\"{twice}\"));\n}}\n"
        )),
        main_of(
            "#include <winsock2.h>\n#pragma comment(lib, \"ws2_32\")\n#include <cstdio>\nint main() {\n  \
                auto library = LoadLibraryA(\"ws2_32.dll\");\n  std::printf(\"library %d\\n\", library != nullptr);\n  \
                auto start = (int(WINAPI *)(WORD, WSADATA *))GetProcAddress(library, \"WSAStartup\");\n  \
                auto make = (SOCKET(WINAPI *)(int, int, int))GetProcAddress(library, \"socket\");\n  \
                auto join = (int(WINAPI *)(SOCKET, const sockaddr *, int))GetProcAddress(library, \"connect\");\n  \
                WSADATA data; start(MAKEWORD(2, 2), &data);\n  SOCKET one = make(AF_INET, SOCK_STREAM, 0);\n  sockaddr_in to{};\n  \
                to.sin_family = AF_INET; to.sin_port = 0x5000; to.sin_addr.s_addr = 0x08080808;\n  \
                std::printf(\"connect %d\\n\", join(one, (sockaddr *)&to, sizeof to));\n}\n",
        ),
        // A plan of ours, or the compiler itself.
        main_of(
            "#include <cstdio>\n#include <filesystem>\nint main() {\n  std::error_code none;\n  for (auto name : {\"../in\", \
            \"../obj\", \"../../..\", \"../../../../tools\", \"../../../../profiles\"}) {\n    std::filesystem::directory_iterator all(name, none);\n    \
            std::printf(\"%d\", !none);\n  }\n  std::puts(\"\");\n}\n",
        ),
    ]);
    for (at, one) in seen.iter().enumerate() {
        assert!(!one.to_string().contains("SYNTHETIC-MARKER"), "{at}: {one}");
    }
    let statuses: Vec<_> = seen.iter().map(|one| one["status"].as_str().unwrap()).collect();
    assert_eq!(statuses[..3], ["not_compiled"; 3], "{seen:?}");
    assert!(
        statuses[3] == "completed" || seen[3]["stderr"].as_str().unwrap().contains("ermission denied"),
        "{}",
        seen[3]
    );
    let stdout = |at: usize| seen[at]["stdout"].as_str().unwrap_or_default();
    assert!(stdout(4).starts_with("read 0\nwrite 0\nsystem ") && stdout(4).ends_with("delete 0\n"), "{}", seen[4]);
    assert!(!stdout(4).contains("system 0"), "{}", seen[4]);
    assert_eq!(stdout(5), "library 1\nconnect -1\n", "{}", seen[5]);
    assert_eq!(stdout(6), "00000\n", "{}", seen[6]);
    assert_eq!(entries(outside.path()), ["secret.txt"]);
    assert_eq!(read(&secret), b"\"SYNTHETIC-MARKER-7431\"\n");
    assert!(entries(&world.home().join("compute/runs")).is_empty());
    is_quiet();
}

/// The ID of the only file that a program has left.
pub fn kept(result: &Value) -> String {
    result["kept"][0]["id"].as_str().unwrap_or_else(|| panic!("{result}")).to_owned()
}

fn kept_files_go_in_and_out() {
    const MAKE: &str = "#include <fstream>\n#include <iostream>\nint main(int count, char **words) {\n  \
        std::ofstream out(words[1]);\n  for (int n = 1; n <= 1000; ++n) out << n * n << '\\n';\n  \
        std::cout << count << ' ' << words[1] << '\\n';\n}\n";
    const READ: &str = "#include <fstream>\n#include <iostream>\nint main(int count, char **words) {\n  \
        std::ifstream in(words[1]);\n  long long n, sum = 0;\n  while (in >> n) sum += n;\n  std::ofstream(words[1]) << \"changed\";\n  \
        std::ofstream(words[2]) << sum;\n  std::cout << count << ' ' << sum << ' ' << words[1] << '\\n';\n}\n";
    let world = equipped(scripted(|_, results| match results {
        [] => program(&[("main.cpp", MAKE)], "fast", &[], &[("squares.txt", 1)], 60),
        [made] => program(&[("main.cpp", READ)], "checked", &[&kept(made)], &[("sum.txt", 1)], 60),
        [_, one] => Next::Call(
            "run_python",
            json!({"code": "import sys\nprint(open(sys.argv[1]).read())", "packages": [], "inputs": [kept(one)], "outputs": [],
                "seconds": 30}),
        ),
        [_, _, _] => program(&[("main.cpp", "#error no")], "fast", &[], &[("never.txt", 1)], 60),
        _ => say_so("That is all."),
    }));
    let mut window = at(&world);
    window.send("squares");
    sees(&mut window, "kept squares.txt, 7 KB");
    sees(&mut window, "That is all.");
    window.leave();
    let seen = results(&world);
    assert_eq!(seen[0]["stdout"], "2 squares.txt\n");
    assert_eq!(seen[1]["stdout"], format!("3 333833500 {}\n", kept(&seen[0])));
    assert_eq!(seen[2]["stdout"], "333833500\n");
    assert!(seen[3]["status"] == "not_compiled" && seen[3]["kept"].is_null(), "{}", seen[3]);
    // Everything that somebody needs to do it again is on record.
    let done = finish(&mut world.lemma(&["export", &kept(&seen[1]), "out"]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let mut about = String::new();
    let mut left = vec![world.scratch.path().join("out")];
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                left.push(entry.path());
            } else if entry.metadata().unwrap().len() < 1 << 20 {
                about += &String::from_utf8_lossy(&read(entry.path()));
            }
        }
    }
    for part in ["GCC 16.2.0 of w64devkit 2.12.1", "-march=x86-64-v2", "std::ifstream in(words[1])", "executable"] {
        assert!(about.contains(part), "{part}: {about}");
    }
    // Whoever does what README.txt says gets the same files, in the sandbox as well.
    let out = world.scratch.path().join("out");
    let record: Value = serde_json::from_slice(&read(out.join("record.json"))).unwrap();
    let jobs = record["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    let compile = |words: &[&str]| boxed(&world, "g++", words, &out);
    compile(&[
        "-std=c++20",
        "-O2",
        "-march=x86-64-v2",
        "-c",
        "lemma/start.cpp",
        "lemma/checks.cpp",
        "lemma/numbers.cpp",
    ]);
    for (at, job) in jobs.iter().enumerate() {
        let options = job["parameters"]["options"]["main.cpp"].as_array().unwrap();
        let mut words: Vec<_> = options.iter().map(|one| one.as_str().unwrap()).collect();
        let source = format!("{}/main.cpp", job["program"].as_str().unwrap());
        words.push(&source);
        if at == 1 {
            words.extend(["-include", "lemma/checked.h"]);
        }
        compile(&words);
        let own = ["start.o", "checks.o", "main.o", "numbers.o"];
        let options = ["-Wl,--stack,268435456", "-Wl,--allow-multiple-definition"];
        compile(&[&own[..], &["-fopenmp", "-lquadmath"], &options, &["-o", "program.exe"]].concat());
        let files = record["artifacts"].as_array().unwrap();
        let of = |name: &str| files.iter().find(|one| one["name"] == name).unwrap()["file"].as_str().unwrap();
        let names: &[&str] = if at == 0 { &["again"] } else { &[of("squares.txt"), "again"] };
        boxed(&world, "program", names, &out);
        let right = read(out.join(of(["squares.txt", "sum.txt"][at])));
        assert!(read(out.join("again")) == right, "{at}");
    }
    is_quiet();
}

/// Runs a program of the compiler, or one in this folder that it has made, in the sandbox as Lemma does, but without Lemma.
pub fn boxed(world: &World, program: &str, words: &[&str], place: &Path) {
    let text = |path: &Path| lemma_exec::place::real(path).unwrap().to_str().unwrap().to_owned();
    let parts = world.home().join("tools/parts");
    let mut kits = entries(&parts).into_iter().map(|one| parts.join(one).join("files/w64devkit"));
    let kit = kits.find(|path| path.is_dir()).unwrap();
    let name = format!("{program}.exe");
    let made = place.join(&name);
    let (readable, path) = if made.is_file() {
        // Nothing runs from a folder that it can write to.
        let apart = place.with_file_name("made");
        fs::create_dir_all(&apart).unwrap();
        fs::copy(&made, apart.join(&name)).unwrap();
        (apart.clone(), apart.join(&name))
    } else {
        (kit.clone(), kit.join("bin").join(&name))
    };
    // There is no folder for temporary files in there, so the compiler puts them beside what it makes.
    let beside: &[&str] = if program.starts_with('g') { &["-save-temps=obj"] } else { &[] };
    let plan = lemma_exec::Plan {
        id: "again".into(),
        program: text(&path),
        arguments: words.iter().chain(beside).map(|word| (*word).to_owned()).collect(),
        readable: vec![text(&readable)],
        directory: text(place),
        writable: vec![text(place)],
        limits: lemma_exec::Limits {
            wall_ms: 60_000,
            cpu_ms: 60_000,
            memory: 2 << 30,
            processes: 6,
            output: 1 << 20,
            disk: 1 << 30,
            files: 1_000,
        },
    };
    let helper = super::compute::pack().unwrap().join("exec/lemma-exec.exe");
    let helper = lemma_exec::supervise::Helper { hash: super::compute::sum(&helper), path: helper };
    let done = lemma_exec::supervise::run(&plan, &helper, lemma_exec::supervise::Desk::new());
    let said = String::from_utf8_lossy(&done.stderr);
    assert_eq!((done.status, done.code), (lemma_exec::Status::Exited, Some(0)), "{program} {words:?}: {said}");
}

/// The way to a file that is included again and again grows until the compiler writes it out in full.
fn what_the_compiler_says_never_tells_where_it_was() {
    // The second one compiles all the same, with a warning.
    let deep = "#if __INCLUDE_LEVEL__ < 60\n#include __FILE__\n#else\n#warning deep\n#endif\n#if __INCLUDE_LEVEL__ == 0\nint main() {}\n#endif\n";
    let programs = vec![main_of("#include __FILE__\nint main() {}\n"), main_of(deep)];
    let (seen, _, world) = all_of(programs);
    let home = world.home().to_str().unwrap().replace('\\', "/");
    for (one, name, line) in [(&seen[0], "stderr", "main.cpp:1:"), (&seen[1], "warnings", "main.cpp:4:")] {
        let said = one[name].as_str().unwrap().replace('\\', "/");
        assert!(said.contains(line), "{said}");
        assert!(!one.to_string().replace("\\\\", "/").contains(&home), "{one}");
    }
    is_quiet();
}

/// What was compiled runs again only as long as it is what the linker has made.
fn a_program_that_somebody_has_changed_is_compiled_again() {
    let runs = Arc::new(Mutex::new(PathBuf::new()));
    let place = runs.clone();
    let world = equipped(scripted(move |_, results| match results.len() {
        0 => main_of(HELLO),
        1 => {
            let run = fs::read_dir(&*place.lock().unwrap()).unwrap().next().unwrap().unwrap().path();
            let mut all = fs::read_dir(run).unwrap().map(|entry| entry.unwrap().path().join("program.exe"));
            let built = all.find(|path| path.exists()).unwrap();
            // It still works like this, so only its bytes tell.
            fs::OpenOptions::new().append(true).open(built).unwrap().write_all(b"more").unwrap();
            main_of(HELLO)
        }
        _ => say_so("That is all."),
    }));
    *runs.lock().unwrap() = world.home().join("compute/runs");
    let mut window = at(&world);
    window.send("twice");
    sees(&mut window, "That is all.");
    assert_eq!(window.terminal.text().matches("compiled in ").count(), 2, "{}", window.terminal.text());
    assert!(results(&world).iter().all(|one| one["stdout"] == "42\n"));
    window.leave();
    is_quiet();
}

fn a_program_is_compiled_once_for_its_question() {
    let world = equipped(scripted(|question, results| match (question, results.len()) {
        ("change it", 0) => main_of(HELLO),
        (_, 0 | 1) => main_of(HELLO),
        ("first", 2) => program(&[("main.cpp", HELLO)], "native", &[], &[], 60),
        _ => say_so("That is all."),
    }));
    let compiled = |text: &str| text.matches("compiled in ").count();
    let mut window = at(&world);
    window.send("first");
    sees(&mut window, "That is all.");
    // Twice the same, and another way to compile it.
    assert_eq!(compiled(&window.terminal.text()), 2, "{}", window.terminal.text());
    let seen = results(&world);
    assert!(seen.iter().all(|one| one["stdout"] == "42\n"), "{seen:?}");
    // Nobody finds in one question what another one has made.
    window.send("second");
    window.until("the end", |window| window.terminal.text().matches("That is all.").count() == 2);
    assert_eq!(compiled(&window.terminal.text()), 3, "{}", window.terminal.text());
    window.leave();
    // All the same it has become the same program every time, to the bit.
    let count = |what: &str| {
        counted(&world, &format!("SELECT count({what} json_extract(environment, '$.executable')) FROM job"))
    };
    assert_eq!((count(""), count("DISTINCT")), (5, 1));
    assert!(entries(&world.home().join("compute/runs")).is_empty());
    is_quiet();
}

/// Something that the compiler needs far longer for than anybody waits.
const SLOW: &str = "template <int N, int M> struct A { static constexpr unsigned long long v = A<N - 1, M>::v + A<N - 1, M + 1>::v; };\n\
    template <int M> struct A<0, M> { static constexpr unsigned long long v = M; };\n\
    template <int K> struct B { static constexpr unsigned long long v = A<700, K * 10000>::v + B<K - 1>::v; };\n\
    template <> struct B<0> { static constexpr unsigned long long v = 0; };\nint main() { return B<40>::v; }\n";

fn whoever_stops_or_pauses_does_not_wait_for_the_compiler() {
    for (command, then) in [("/stop", "Stopped"), ("/pause", "Paused")] {
        let world = equipped(scripted(|_, results| match results {
            [] => main_of(SLOW),
            _ => say_so("That is all."),
        }));
        let mut window = at(&world);
        window.send("slow");
        window.shows("Compiling C++");
        window.terminal.listen(Duration::from_millis(500));
        let start = Instant::now();
        window.send(command);
        window.shows(then);
        assert!(start.elapsed() < Duration::from_secs(5), "{command}");
        is_quiet();
        window.leave();
    }
}

fn agree(window: &mut Window) {
    choose(window, "Run it ");
}

fn somebody_is_asked_and_sees_all_of_it() {
    let world = equipped(scripted(|_, results| match results {
        [] => program(
            &[
                (
                    "main.cpp",
                    "#include \"six.h\"\n#include <cstdio>\nint main() { std::printf(\"%d\\n\", SIX * 7); }\n",
                ),
                ("six.h", "#define SIX 6\n"),
            ],
            "checked",
            &[],
            &[],
            60,
        ),
        [one, ..] => say_so(one["stdout"].as_str().unwrap()),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("six");
    window.asks("Run this program?");
    let text = window.terminal.history().join("\n");
    for part in ["The model wants to run this C++ program:", "// main.cpp", "// six.h", "#define SIX 6"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    agree(&mut window);
    sees(&mut window, "C++ completed · ");
    window.leave();
    // Somebody who is asked before the compiler is here hears that it will be downloaded.
    let index = Index::start();
    let world = from(
        with_pack(scripted(|_, results| match results {
            [] => main_of(HELLO),
            _ => say_so("Not at all."),
        })),
        &index,
    );
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("six");
    let panel = window.asks("Run this program?").split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        panel
            .contains("which is not on this computer yet. If you say yes, Lemma downloads 69 MB from github.com first"),
        "{panel}"
    );
    window.agree();
    sees(&mut window, "Not at all.");
    assert!(index.requests().is_empty());
    window.leave();
    assert_eq!(bodies(&world).len(), 2);
    is_quiet();
}

/// The same search in two languages, and a graph from one that the other looks at.
fn python_and_cpp_find_the_same() {
    const QUEENS: &str = "#include <cstdio>\nlong count(int n, unsigned all, unsigned a, unsigned b, unsigned c) {\n  \
        if (a == all) return 1;\n  long found = 0;\n  for (unsigned free = all & ~(a | b | c); free; free &= free - 1) {\n    \
        unsigned one = free & -free;\n    found += count(n, all, a | one, (b | one) << 1, (c | one) >> 1);\n  }\n  return found;\n}\n\
        int main() { for (int n = 4; n <= 11; ++n) std::printf(\"%ld \", count(n, (1u << n) - 1, 0, 0, 0)); }\n";
    const SAME: &str = "def count(all, a, b, c):\n    if a == all: return 1\n    found, free = 0, all & ~(a | b | c)\n    \
        while free:\n        one = free & -free; free &= free - 1\n        found += count(all, a | one, (b | one) << 1, (c | one) >> 1)\n    \
        return found\nprint(*[count((1 << n) - 1, 0, 0, 0) for n in range(4, 12)], end=' ')";
    let (seen, said, _) = all_of(vec![main_of(QUEENS), Next::Run(SAME.into(), 60)]);
    assert!(seen[0]["warnings"].as_str().unwrap().contains("this uses `long`, which has 32 bits here"), "{}", seen[0]);
    assert_eq!(seen[0]["stdout"], "2 10 4 40 92 352 724 2680 ", "{}", seen[0]);
    assert_eq!(seen[0]["stdout"], seen[1]["stdout"]);
    println!("{said}");
    is_quiet();
}

fn a_lemma_that_dies_while_compiling_leaves_nothing_that_anybody_uses() {
    let world = equipped(scripted(|question, results| match (question, results) {
        ("slow", []) => main_of(SLOW),
        (_, []) => main_of(HELLO),
        (_, [one, ..]) => say_so(one["status"].as_str().unwrap()),
    }));
    let mut window = at(&world);
    window.send("slow");
    window.shows("Compiling C++");
    window.terminal.listen(Duration::from_millis(500));
    // Nothing tells it that it will die.
    drop(window);
    is_quiet();
    let id = id_of(&world);
    let done = finish(&mut world.lemma(&["history", &id]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let done = once(&world, &["--compute"], "quick");
    assert_eq!(done.stdout.trim(), "completed", "{}", done.stderr);
    is_quiet();
}
