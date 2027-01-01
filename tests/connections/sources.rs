//! Public source code that Lemma compiles for a program: that somebody has to agree, that it is the right one, and that nothing in it
//! gets anything that a program would not get. All but one of these repositories are made up here.

use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;
use support::index::Index;

use super::compute::{Next, is_quiet, once, results, say_so, scripted, sees, with_pack};
use super::cpp::{entries, from, read, real_tools, sourced};
use super::panels::at;
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    source_code_comes_only_if_somebody_agrees_and_stays,
    a_sat_solver_from_its_source_code_finds_what_is_so,
    source_code_that_does_not_fit_says_why,
    an_archive_leaves_nothing_but_its_own_files,
    nobody_is_told_less_than_what_happens_to_a_tag,
    several_sources_do_not_get_in_the_way_of_each_other,
    what_source_code_does_otherwise_than_on_linux_is_told,
    a_class_is_the_same_in_source_code_and_in_the_program,
    whoever_has_the_export_can_compile_the_source_code_as_well,
    source_code_reaches_nothing_that_is_not_its_own,
];

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

enum Entry {
    File(String),
    Link(&'static str),
}

/// An archive as GitHub makes them, but without compression.
fn archive(commit: &str, files: &[(&str, Entry)]) -> Vec<u8> {
    packed(&tar(commit, files))
}

fn tar(commit: &str, files: &[(&str, Entry)]) -> Vec<u8> {
    let mut tar = Vec::new();
    let mut add = |name: &str, kind: u8, link: &str, text: &[u8]| {
        let mut head = [0; 512];
        let mut put = |at: usize, bytes: &[u8]| head[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, name.as_bytes());
        put(100, b"0000644\0");
        put(108, b"0000000\x000000000\0");
        put(124, format!("{:011o}\0", text.len()).as_bytes());
        put(136, b"00000000000\0        ");
        put(156, &[kind]);
        put(157, link.as_bytes());
        put(257, b"ustar\x0000");
        let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend(head);
        tar.extend(text);
        tar.resize(tar.len().next_multiple_of(512), 0);
    };
    add("pax_global_header", b'g', "", format!("52 comment={commit}\n").as_bytes());
    for (name, entry) in files {
        match entry {
            Entry::File(text) => add(&format!("it-1/{name}"), b'0', "", text.as_bytes()),
            Entry::Link(to) => add(&format!("it-1/{name}"), b'2', to, b""),
        }
    }
    tar.resize(tar.len() + 1024, 0);
    tar
}

fn packed(tar: &[u8]) -> Vec<u8> {
    let mut all = b"\x1f\x8b\x08\0\0\0\0\0\0\xff".to_vec();
    for (at, block) in tar.chunks(65_535).enumerate() {
        let size = block.len() as u16;
        all.push(u8::from((at + 1) * 65_535 >= tar.len()));
        all.extend(size.to_le_bytes().into_iter().chain((!size).to_le_bytes()));
        all.extend(block);
    }
    let mut check = !0_u32;
    for byte in tar {
        check ^= u32::from(*byte);
        for _ in 0..8 {
            check = (check >> 1) ^ (0xedb8_8320 & (check & 1).wrapping_neg());
        }
    }
    all.extend((!check).to_le_bytes().into_iter().chain((tar.len() as u32).to_le_bytes()));
    all
}

fn file(text: &str) -> Entry {
    Entry::File(text.into())
}

/// A small library in C and C++, with a second file that is called the same, a header for both and a program of its own.
fn twice() -> Vec<u8> {
    archive(
        COMMIT,
        &[
            (
                "include/twice.h",
                file("#pragma once\n#ifdef __cplusplus\nextern \"C\"\n#endif\nint twice(int n);\nint thrice(int n);\n"),
            ),
            (
                "src/c/part.c",
                file(
                    "#include \"twice.h\"\n#ifndef FACTOR\n#error FACTOR is missing\n#endif\nint old(n) int n; { return FACTOR * n; }\nint twice(int n) { return old(n); }\n",
                ),
            ),
            (
                "src/cpp/part.cpp",
                file("#include <version>\n#include \"twice.h\"\nint thrice(int n) { return twice(n) + n; }\n"),
            ),
            ("src/main.c", file("int main(void) { return 9; }\n")),
            ("VERSION", file("this is no header\n")),
            ("LICENSE", file("Do what you like.\n")),
        ],
    )
}

fn origin(repository: &str, files: &[&str], include: &[&str], defines: &[&str]) -> Value {
    json!([{"repository": repository, "revision": "v1", "files": files, "include": include, "defines": defines}])
}

const USE: &str =
    "#include <cstdio>\n#include <twice.h>\nint main() { std::printf(\"%d %d\\n\", twice(7), thrice(7)); }\n";

fn use_it(factor: &str) -> Next {
    sourced(USE, "fast", &[], origin("Some/Twice", &["src/*/*.c", "src/*/*.cpp", "src/*.c"], &["include"], &[factor]))
}

/// All of LEMMA_TOOLS and these.
fn serving(files: &[(&str, Vec<u8>)]) -> Index {
    let index = Index::start();
    for name in entries(&real_tools().unwrap()) {
        let path = real_tools().unwrap().join(&name);
        if path.is_file() && (name.starts_with("w64devkit") || name.ends_with(".tar.gz")) {
            index.put(&name, read(path));
        }
    }
    files.iter().for_each(|(name, bytes)| index.put(name, bytes.clone()));
    index
}

fn asked(index: &Index) -> Vec<String> {
    index.requests().iter().map(|one| one.path.clone()).filter(|path| path.ends_with(".tar.gz")).collect()
}

/// The model says what has come of it.
fn told(results: &[Value]) -> Next {
    let one = &results[0];
    say_so(one["stdout"].as_str().or(one["why"].as_str()).or(one["status"].as_str()).or(one.as_str()).unwrap())
}

fn source_code_comes_only_if_somebody_agrees_and_stays() {
    let index = serving(&[("some.twice-v1.tar.gz", twice())]);
    let world = from(
        with_pack(scripted(|question, results| match (question, results) {
            ("another", []) => use_it("FACTOR=5"),
            (_, []) => use_it("FACTOR=2"),
            _ => told(results),
        })),
        &index,
    );
    let tools = |words: &[&str]| finish(&mut world.lemma(&[&["tools"], words].concat()), b"");
    get(&world, "cpp");
    // Where nobody can be asked, nobody at GitHub hears of it.
    let done = once(&world, &["--compute"], "try");
    assert!(done.stdout.contains("only downloaded and compiled if the user agrees"), "{} {}", done.stdout, done.stderr);
    assert!(asked(&index).is_empty());
    // Somebody who says no is not asked again, and nothing comes.
    let mut window = at(&world);
    window.send("no");
    let panel = window.asks("Run this program?").split_whitespace().collect::<Vec<_>>().join(" ");
    let words = "It uses public source code: Some/Twice v1. If you say yes, Lemma downloads it from github.com first and compiles it in \
        the same isolation.";
    assert!(panel.contains(words), "{panel}");
    super::panels::choose(&mut window, "Do not run ");
    window.until("the end", |window| window.terminal.text().contains("has said no"));
    assert!(asked(&index).is_empty());
    window.send("yes");
    window.asks("Run this program?");
    super::panels::choose(&mut window, "Run it ");
    sees(&mut window, "14 21");
    let text = window.terminal.text();
    assert!(text.contains(&format!("with Some/Twice v1 (commit {})", &COMMIT[..12])), "{text}");
    // It is here now, and so is what was compiled of it. Nobody has to agree again.
    window.send("again");
    window.until("the end", |window| window.terminal.text().matches("14 21").count() == 2);
    window.leave();
    assert_eq!(asked(&index), ["/files/some.twice-v1.tar.gz"]);
    index.vanish();
    let done = once(&world, &["--compute"], "now?");
    assert!(done.stdout.trim() == "14 21" && !done.stderr.contains("source code"), "{} {}", done.stdout, done.stderr);
    let done = once(&world, &["--compute"], "another");
    assert_eq!(done.stdout.trim(), "35 42", "{}", done.stderr);
    assert!(done.stderr.contains("Compiling the source code of Some/Twice, 3 files."), "{}", done.stderr);
    let done = tools(&[]);
    assert_eq!(done.stdout.matches("  Some/Twice v1, compiled\n").count(), 2, "{}", done.stdout);
    // Whoever has changed a file of it gets another one, or none.
    let parts = world.home().join("tools/sources/parts");
    let part = |end: &str| parts.join(entries(&parts).into_iter().find(|name| name.contains(end)).unwrap());
    let changed = part("v1-library").join("files/library.a");
    fs::write(&changed, [read(&changed), b"x".to_vec()].concat()).unwrap();
    let done = [once(&world, &["--compute"], "now?"), once(&world, &["--compute"], "another")];
    assert_eq!(done.each_ref().map(|done| done.stdout.trim()), ["14 21", "35 42"]);
    assert_eq!(done.iter().filter(|done| done.stderr.contains("Compiling the source code")).count(), 1);
    let tree = entries(&parts).into_iter().find(|name| !name.contains("library")).unwrap();
    fs::write(parts.join(tree).join("files/tree/src/main.c"), "int main(void) { return 8; }\n").unwrap();
    assert_eq!(once(&world, &["--compute"], "and now?").stdout.trim(), "source_changed");
    let done = tools(&["remove", "some/twice"]);
    assert!(done.code() == 0 && entries(&parts).is_empty(), "{} {}", done.stdout, done.stderr);
    assert!(entries(&world.home().join("tools/sources/tags")).is_empty());
    assert_eq!(tools(&["add", "Some/Twice@v1"]).code(), 1);
    assert_eq!(tools(&["add", "Some/Twice@../v1"]).code(), 2);
    is_quiet();
}

/// Gets this source code with nobody there.
fn get(world: &World, name: &str) {
    let mut child = world.lemma(&["tools", "add", name]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(300), "{name}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn a_sat_solver_from_its_source_code_finds_what_is_so() {
    const PIGEONS: &str = "#include <cadical.hpp>\n#include <cstdio>\n\
        int solve(int pigeons, int holes) {\n  CaDiCaL::Solver solver;\n  auto at = [&](int p, int h) { return p * holes + h + 1; };\n  \
        for (int p = 0; p < pigeons; ++p) {\n    for (int h = 0; h < holes; ++h) solver.add(at(p, h));\n    solver.add(0);\n  }\n  \
        for (int h = 0; h < holes; ++h) for (int p = 0; p < pigeons; ++p) for (int q = 0; q < p; ++q) {\n    \
        solver.add(-at(p, h)); solver.add(-at(q, h)); solver.add(0);\n  }\n  return solver.solve();\n}\n\
        int main() { std::printf(\"%s %d %d\\n\", CaDiCaL::Solver::version(), solve(8, 8), solve(8, 7)); }\n";
    let world = from(
        with_pack(scripted(|_, results| match results {
            [] => sourced(
                PIGEONS,
                "fast",
                &[],
                json!([{"repository": "arminbiere/cadical", "revision": "rel-2.2.1",
                "files": ["src/*.cpp", "src/*.c", "!src/mobical.cpp"], "include": ["src"], "defines": ["NBUILD", "NUNLOCKED"]}]),
            ),
            [one, ..] => say_so(format!("{} {}", one["stdout"], one["stderr"])),
        })),
        &serving(&[]),
    );
    get(&world, "cpp");
    get(&world, "arminbiere/cadical@rel-2.2.1");
    let start = Instant::now();
    let mut child = world.lemma(&["run", "--auth", "api-key", "--compute", "try"]);
    let mut child = child.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(600));
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("compiled and run in {:.1} s", start.elapsed().as_secs_f64());
    let seen = results(&world);
    assert_eq!(seen[0]["stdout"], "2.2.1 10 20\n", "{}", seen[0]);
    let done = once(&world, &["--compute"], "again");
    assert!(!done.stderr.contains("source code"), "{}", done.stderr);
    println!("{}", done.stderr.lines().find(|line| line.contains("completed")).unwrap());
    is_quiet();
}

fn source_code_that_does_not_fit_says_why() {
    let other = "f".repeat(40);
    let large = archive(COMMIT, &[("a.c", file(&" ".repeat(1 << 20)))]);
    // Whatever comes after a damaged part is not there for somebody who takes that for the end.
    let mut gap = tar(COMMIT, &[("a.c", file("int a;")), ("b.c", file("int b;")), ("c.c", file("int c;"))]);
    let second = gap.windows(8).position(|name| name == b"it-1/b.c").unwrap();
    gap[second] ^= 1;
    let index = serving(&[
        ("some.twice-v1.tar.gz", twice()),
        (&format!("some.twice-{COMMIT}.tar.gz"), twice()),
        (&format!("some.twice-{other}.tar.gz"), twice()),
        ("some.half-v1.tar.gz", large[..large.len() / 2].to_vec()),
        ("some.page-v1.tar.gz", b"<html>".to_vec()),
        ("some.gap-v1.tar.gz", packed(&gap)),
    ]);
    let world = from(
        with_pack(scripted(|question, results| match results {
            [] => {
                let mut wanted: Value = serde_json::from_str(question).unwrap();
                let text = wanted["text"].take();
                sourced(text.as_str().unwrap_or(USE), "fast", &[], wanted["sources"].take())
            }
            [one, ..] => say_so(one.to_string()),
        })),
        &index,
    );
    for name in ["cpp", &*format!("Some/Twice@{COMMIT}"), "Some/Twice@v1"] {
        get(&world, name);
    }
    let run = |sources: Value, text: Option<&str>| {
        let done = once(&world, &["--compute"], &json!({"sources": sources, "text": text}).to_string());
        assert!(!done.stdout.contains(":\\\\") && !done.stdout.contains(":/"), "{}", done.stdout);
        serde_json::from_str::<Value>(&done.stdout).unwrap_or_else(|_| panic!("{} {}", done.stdout, done.stderr))
    };
    let about = |one: &Value| {
        format!("{} {}", one["why"].as_str().unwrap_or_default(), one["about"].as_str().unwrap_or_default())
    };
    let one = run(origin("Some/Twice", &["source/*.c"], &["include"], &[]), None);
    let words = "source_unfit Not run. The source code is there, but not these files. No source is called like source/*.c. Some/Twice v1 has \
        these folders, with how many sources and headers: include 0/1, src 1/0, src/c 1/0, src/cpp 1/0.";
    assert_eq!(about(&one), words);
    // It is told what is wrong with the source code, and in which file.
    let all = &["src/c/part.c", "src/cpp/part.cpp"];
    let one = run(origin("Some/Twice", all, &["include"], &[]), None);
    assert_eq!(one["status"], "not_compiled", "{one}");
    assert!(about(&one).contains("The source code of Some/Twice v1 does not compile like this."), "{one}");
    assert!(
        one["stderr"].as_str().unwrap().contains("Some/Twice/src/c/part.c:3:2: error: #error FACTOR is missing"),
        "{one}"
    );
    // The linker says who needs what is not there.
    let one = run(origin("Some/Twice", &["src/cpp/*.cpp"], &["include"], &[]), None);
    assert_eq!(one["status"], "not_compiled", "{one}");
    assert!(one["stderr"].as_str().unwrap().contains("Some/Twice/library.a(part.o)"), "{one}");
    // The same by its commit. Another one than was asked for is never used.
    let mut wanted = origin("Some/Twice", all, &["include"], &["FACTOR=2"]);
    wanted[0]["revision"] = COMMIT.into();
    assert_eq!(run(wanted, None)["stdout"], "14 21\n");
    for (name, code, words) in [
        (&*format!("Some/Twice@{other}"), 1, "did not arrive as it should be"),
        ("Some/Nothing@v1", 1, "github.com has no such public repository, or no such tag or commit in it."),
        ("Some/Half@v1", 1, "could not be unpacked"),
        ("Some/Page@v1", 1, "could not be unpacked"),
        ("Some/Gap@v1", 1, "did not arrive as it should be"),
        ("Some/Twice@", 2, "source code at GitHub is OWNER/NAME@TAG"),
    ] {
        let done = finish(&mut world.lemma(&["tools", "add", name]), b"");
        assert!(done.code() == code && done.stderr.contains(words), "{name}: {}", done.stderr);
    }
    assert!(entries(&world.home().join("tools/sources/new")).is_empty());
    assert_eq!(
        entries(&world.home().join("tools/sources/parts")).iter().filter(|name| !name.contains("library")).count(),
        2
    );
    is_quiet();
}

fn an_archive_leaves_nothing_but_its_own_files() {
    let files = [
        ("real.c", file("int real(void) { return 1; }\n")),
        ("copy.c", Entry::Link("real.c")),
        ("up.c", Entry::Link("../../../../secret.c")),
        ("far.c", Entry::Link("C:/Windows/win.ini")),
        ("../../out.c", file("int out;")),
        ("a/../../out.c", file("int out;")),
        ("C:/out.c", file("int out;")),
        ("REAL.C", file("int other;")),
        ("aux.c", file("int aux;")),
        ("dir/nul", file("")),
        ("stream.c:more", file("int more;")),
        ("dot.", file("")),
        ("back\\slash.c", file("int back;")),
        // To Windows, the second of these is the first, and the third would be below a file.
        ("build/x.txt", file("")),
        ("BUILD", file("")),
        ("real.c/y.txt", file("")),
        ("doc/MIT-LICENSE_1_0.txt", file("Do what you like.\n")),
        ("license.py", file("")),
        ("COPYING", Entry::Link("doc/MIT-LICENSE_1_0.txt")),
    ];
    let world = from(
        with_pack(scripted(|_, _| say_so("Nothing."))),
        &serving(&[("some.odd-v1.tar.gz", archive(COMMIT, &files))]),
    );
    let done = finish(&mut world.lemma(&["tools", "add", "some/odd@v1"]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(done.stdout.contains("Its terms are in COPYING, doc/MIT-LICENSE_1_0.txt, in "), "{}", done.stdout);
    let parts = world.home().join("tools/sources/parts");
    let folder = parts.join(&entries(&parts)[0]).join("files");
    let mut names = entries(&folder.join("tree"));
    names.sort();
    assert_eq!(names, ["COPYING", "build", "copy.c", "doc", "license.py", "real.c"]);
    assert_eq!(read(folder.join("tree/copy.c")), read(folder.join("tree/real.c")));
    let about: Value = serde_json::from_slice(&read(folder.join("about.json"))).unwrap();
    assert_eq!((&about["commit"], &about["left_out"]), (&json!(COMMIT), &json!(13)), "{about}");
    is_quiet();
}

/// One header at the top and nothing to compile.
fn number(commit: &str, number: u32) -> Vec<u8> {
    archive(commit, &[("it.h", file(&format!("#define IT {number}\n")))])
}

fn nobody_is_told_less_than_what_happens_to_a_tag() {
    use std::os::windows::fs::OpenOptionsExt;
    let other = "f".repeat(40);
    let index = serving(&[("some.it-v1.tar.gz", number(COMMIT, 1))]);
    let world = from(
        with_pack(scripted(|_, results| match results {
            [] => {
                let text = "#include <cstdio>\n#include <it.h>\nint main() { std::printf(\"it %d\\n\", IT); }\n";
                sourced(text, "fast", &[], origin("Some/It", &[], &["."], &[]))
            }
            _ => told(results),
        })),
        &index,
    );
    let tools = |words: &[&str]| finish(&mut world.lemma(&[&["tools"], words].concat()), b"");
    let run = || once(&world, &["--compute"], "try").stdout.trim().to_owned();
    for name in ["cpp", "Some/It@v1"] {
        get(&world, name);
    }
    assert_eq!(run(), "it 1");
    // Somebody moves the tag. What is here stays what it is.
    index.put("some.it-v1.tar.gz", number(&other, 666));
    assert_eq!(run(), "it 1");
    let parts = world.home().join("tools/sources/parts");
    let header = parts.join(&entries(&parts)[0]).join("files/tree/it.h");
    {
        // Another program has it open for itself. That is no reason to get anything.
        let _open = fs::File::options().read(true).share_mode(0).open(&header).unwrap();
        assert_eq!(run(), "tool_busy");
    }
    assert_eq!(run(), "it 1");
    // What was changed here is not used, and nobody at GitHub hears of it before somebody agrees.
    fs::write(&header, "#define IT 2\n").unwrap();
    assert_eq!(run(), "source_changed");
    let answer = run();
    assert!(answer.contains("only downloaded and compiled if the user agrees"), "{answer}");
    assert_eq!(asked(&index).len(), 1);
    // Whoever agrees hears that it is something else now.
    let done = tools(&["add", "Some/It@v1"]);
    let words = format!("It was Some/It v1, which is commit {other} now and was {COMMIT} before.");
    assert!(done.code() == 1 && done.stderr.contains(&words), "{}", done.stderr);
    assert!(entries(&parts).is_empty() && answer == run());
    assert_eq!(tools(&["remove", "some/it"]).code(), 0);
    assert_eq!(tools(&["add", "Some/It@v1"]).code(), 0);
    assert_eq!(run(), "it 666");
    // At GitHub, capital letters make no other repository, and so the tag means the same here.
    index.put("some.it-v1.tar.gz", number(COMMIT, 1));
    let done = tools(&["add", "some/IT@v1"]);
    let words = format!("which is commit {COMMIT} now and was {other} before.");
    assert!(done.code() == 1 && done.stderr.contains(&words), "{}", done.stderr);
    // If nobody can read any more what a tag has meant, somebody hears of that. It could mean anything now.
    let tags = world.home().join("tools/sources/tags");
    assert_eq!(entries(&tags).len(), 1, "nothing is left of writing it");
    let note = tags.join(&entries(&tags)[0]);
    let whole = read(&note);
    let twice = String::from_utf8(whole.clone()).unwrap().replace("some.it", "some.other");
    for damaged in [&b""[..], &whole[..whole.len() / 2], twice.as_bytes()] {
        fs::write(&note, damaged).unwrap();
        assert_eq!(run(), "tag_damaged");
        let done = tools(&["add", "Some/It@v1"]);
        assert!(
            done.code() == 1 && done.stderr.contains("Lemma has noted which commit this tag means here"),
            "{}",
            done.stderr
        );
    }
    fs::write(&note, whole).unwrap();
    assert_eq!(run(), "it 666");
    // What a Lemma has left that was ended goes with everything else.
    let left = world.home().join("tools/sources/new/get-some.other/in");
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("half.tar.gz"), "half").unwrap();
    assert_eq!(tools(&["remove", "--all"]).code(), 0);
    for folder in ["new", "parts", "tags"] {
        assert!(entries(&world.home().join("tools/sources").join(folder)).is_empty(), "{folder}");
    }
    is_quiet();
}

fn several_sources_do_not_get_in_the_way_of_each_other() {
    let configured = |name: &str, value: u32| {
        let code = format!("#include <config.h>\nint {name}() {{ return VALUE; }}\n");
        let files = [("inc/config.h", file(&format!("#define VALUE {value}\n"))), ("one.cpp", file(&code))];
        archive(COMMIT, &files)
    };
    let graph = [
        (
            "graph.hpp",
            file(
                "#pragma once\n#include <string>\n#include <vector>\nstruct Graph { std::vector<int> a; int n; };\nint nodes(const Graph &g);\n\
                    int sum(const std::vector<int> &all);\nstd::vector<int> three();\n",
            ),
        ),
        (
            "graph.cpp",
            file(
                "#include \"graph.hpp\"\nint nodes(const Graph &g) { return g.n; }\nint sum(const std::vector<int> &all) { int s = 0; for (int n : all) s += n; \
                    return s; }\nstd::vector<int> three() { return {3, 3}; }\n",
            ),
        ),
    ];
    let index = serving(&[
        ("some.one-v1.tar.gz", configured("one", 1)),
        ("some.two-v1.tar.gz", configured("two", 2)),
        ("some.graph-v1.tar.gz", archive(COMMIT, &graph)),
        (
            "some.wrong-v1.tar.gz",
            archive(
                COMMIT,
                &[
                    (
                        "a.cpp",
                        file(
                            "template <int N, int M> struct A { static constexpr unsigned long long v = A<N - 1, M>::v + A<N - 1, M + 1>::v; };\n\
                template <int M> struct A<0, M> { static constexpr unsigned long long v = M; };\nunsigned long long a() { return A<850, 0>::v; }\n",
                        ),
                    ),
                    ("b.c", file("#error first\n")),
                ],
            ),
        ),
    ]);
    let both = |build: &str, names: [&str; 2]| {
        let sources: Vec<_> = names
            .iter()
            .map(|name| json!({"repository": format!("some/{name}"), "revision": "v1", "files": ["*.cpp"], "include": ["inc"], "defines": []}))
            .collect();
        let text =
            "#include <cstdio>\nint one();\nint two();\nint main() { std::printf(\"%d %d\\n\", one(), two()); }\n";
        sourced(text, build, &[], sources.into())
    };
    let graph = |build: &str| {
        let text = "#include <cstdio>\n#include <graph.hpp>\nint main() {\n  auto all = three();\n  \
            std::printf(\"%d %d %d %d\\n\", nodes({{1, 2, 3}, 42}), sum({1, 2, 3}), (int)all.size(), all[1]);\n}\n";
        sourced(text, build, &[], origin("some/graph", &["*.cpp"], &["."], &[]))
    };
    let calls = std::sync::Mutex::new(vec![
        both("fast", ["one", "two"]),
        both("fast", ["two", "one"]),
        graph("fast"),
        graph("native"),
        graph("checked"),
        sourced("int main() {}\n", "fast", &[], origin("some/wrong", &["*.cpp", "*.c"], &[], &[])),
    ]);
    let world = from(
        with_pack(scripted(move |_, _| match calls.lock().unwrap() {
            mut left if !left.is_empty() => left.remove(0),
            _ => say_so("That is all."),
        })),
        &index,
    );
    for name in ["cpp", "some/one@v1", "some/two@v1", "some/graph@v1", "some/wrong@v1"] {
        get(&world, name);
    }
    let done = once(&world, &["--compute"], "try");
    let seen = results(&world);
    for (one, right) in seen.iter().zip(["1 2\n", "1 2\n", "42 6 2 3\n", "42 6 2 3\n", "42 6 2 3\n"]) {
        assert_eq!((&one["status"], &one["stdout"]), (&json!("completed"), &json!(right)), "{one}");
    }
    // The first thing that is wrong is what somebody hears, and nobody waits for the rest.
    assert_eq!(seen[5]["status"], "not_compiled", "{} {}", seen[5], done.stderr);
    assert!(seen[5]["stderr"].as_str().unwrap().contains("some/wrong/b.c:1:2: error: #error first"), "{}", seen[5]);
    is_quiet();
}

/// Runs these with source code out of these archives.
fn with_sources(archives: &[(&str, Vec<u8>)], calls: Vec<Next>) -> (Vec<Value>, World) {
    let files: Vec<_> =
        archives.iter().map(|(name, bytes)| (format!("some.{name}-v1.tar.gz"), bytes.clone())).collect();
    let index = serving(&files.iter().map(|(name, bytes)| (&**name, bytes.clone())).collect::<Vec<_>>());
    let calls = std::sync::Mutex::new(calls);
    let world = from(
        with_pack(scripted(move |_, _| match calls.lock().unwrap() {
            mut left if !left.is_empty() => left.remove(0),
            _ => say_so("That is all."),
        })),
        &index,
    );
    get(&world, "cpp");
    for (name, _) in archives {
        get(&world, &format!("some/{name}@v1"));
    }
    let done = once(&world, &["--compute"], "try");
    assert_eq!(done.stdout.trim(), "That is all.", "{}", done.stderr);
    (results(&world), world)
}

fn what_source_code_does_otherwise_than_on_linux_is_told() {
    let linux = archive(
        COMMIT,
        &[
            (
                "inc/linux.h",
                file(
                    "#pragma once\n#ifdef __cplusplus\nextern \"C\" {\n#endif\nunsigned long set_of(int i);\nlong binomial(int n, int k);\n\
                void show(unsigned long long n);\n#ifdef __cplusplus\n}\n#endif\n",
                ),
            ),
            ("inc/never.h", file("typedef long never;\n")),
            ("inc/wide.hpp", file("#pragma once\ntemplate <int N> struct Wide { static long of() { return N; } };\n")),
            (
                "linux.c",
                file(
                    "#include \"linux.h\"\n#include <stdio.h>\nunsigned long set_of(int i) { return 1UL << i; }\n\
                long binomial(int n, int k) { long all = 1; for (int i = 1; i <= k; ++i) all = all * (n - k + i) / i; return all; }\n\
                void show(unsigned long long n) { printf(\"%lu\\n\", n); }\nunsigned long far(void) { return 1UL << 40; }\n",
                ),
            ),
            ("roll.c", file("#include <stdlib.h>\nint roll(void) { return rand() % 1000000; }\n")),
            (
                "sum.cpp",
                file(
                    "long long sum(int n) { long long all = 0; for (long long i = 1; i <= n; ++i) all += i * i * i; return all; }\n",
                ),
            ),
        ],
    );
    let main = "#include <cstdio>\n#include <linux.h>\nint main() { std::printf(\"%lld\\n\", (long long)binomial(40, 20)); show(5000000000); }\n";
    let sum = "#include <cstdio>\nlong long sum(int n);\nint main() { std::printf(\"%lld\\n\", sum(100000)); }\n";
    let wide = "#include <cstdio>\n#include <wide.hpp>\nint main() { std::printf(\"%d\\n\", (int)Wide<3>::of()); }\n";
    let from_it = |files: &[&str]| origin("some/linux", files, &["inc"], &[]);
    let (seen, _) = with_sources(
        &[("linux", linux)],
        vec![
            sourced(main, "fast", &[], from_it(&["linux.c", "roll.c"])),
            sourced(wide, "fast", &[], from_it(&[])),
            sourced(sum, "fast", &[], from_it(&["sum.cpp"])),
            sourced(sum, "checked", &[], from_it(&["sum.cpp"])),
        ],
    );
    let said = |at: usize| seen[at]["warnings"].as_str().unwrap_or_default();
    assert_eq!(seen[0]["stdout"], "7000236\n705032704\n", "{}", seen[0]);
    for part in [
        "Note of Lemma: the source code some/linux uses `long` in 2 of its files, such as inc/linux.h. That has 32 bits here and 64 on \
            Linux, so its large numbers can be wrong.\n",
        "Note of Lemma: the source code some/linux uses rand(), which gives at most 32767 here",
        "The compiler about some/linux:\nsome/linux/linux.c:5:45: warning: format '%lu' expects argument of type 'long unsigned int'",
        "some/linux/linux.c:6:38: warning: left shift count >= width of type [-Wshift-count-overflow]",
    ] {
        assert!(said(0).contains(part), "{part}: {}", said(0));
    }
    // A header counts if the program has read it. What was only downloaded does not.
    assert_eq!(seen[1]["stdout"], "3\n");
    assert!(said(1).contains("some/linux uses `long` in its file inc/wide.hpp. That"), "{}", said(1));
    assert!(seen[2]["warnings"].is_null(), "{}", seen[2]);
    // It has gone round, and nobody can rely on the build that finds such things.
    assert_eq!(seen[2]["stdout"], seen[3]["stdout"]);
    assert_eq!(said(3), "Note of Lemma: the source code some/linux was not checked. It was compiled as in `fast`.\n");
    is_quiet();
}

fn a_class_is_the_same_in_source_code_and_in_the_program() {
    let counter = archive(
        COMMIT,
        &[
            (
                "counter.hpp",
                file(
                    "struct Counter {\n#ifndef NDEBUG\n  long long touched = 0;\n#endif\n  int n = 0;\n  void add(int);\n};\n",
                ),
            ),
            ("counter.cpp", file("#include \"counter.hpp\"\nvoid Counter::add(int more) { n += more; }\n")),
        ],
    );
    let value = |name: &str| archive(COMMIT, &[("it.cpp", file(&format!("int {name}() {{ return VALUE; }}\n")))]);
    let text = "#include <counter.hpp>\n#include <cstdio>\nint main() { Counter c; c.add(5); c.add(7); std::printf(\"%d\\n\", c.n); }\n";
    let count =
        |build: &str, defines: &[&str]| sourced(text, build, &[], origin("some/counter", &["*.cpp"], &["."], defines));
    let both = |values: [&str; 2]| {
        let of = |name: &str, value: &str| {
            json!({"repository": format!("some/{name}"), "revision": "v1", "files": ["*.cpp"], "include": [],
                "defines": [format!("VALUE={value}")]})
        };
        let text = "#include <cstdio>\nint one();\nint two();\nint main() { std::printf(\"%d %d %d\\n\", one(), two(), VALUE); }\n";
        sourced(text, "fast", &[], json!([of("one", values[0]), of("two", values[1])]))
    };
    let (seen, _) = with_sources(
        &[("counter", counter), ("one", value("one")), ("two", value("two"))],
        vec![
            count("fast", &[]),
            count("native", &[]),
            count("checked", &[]),
            count("fast", &["NDEBUG"]),
            both(["2", "2"]),
            both(["1", "2"]),
        ],
    );
    for (one, right) in seen.iter().zip(["12\n", "12\n", "12\n", "12\n", "2 2 2\n"]) {
        assert_eq!((&one["status"], &one["stdout"]), (&json!("completed"), &json!(right)), "{one}");
    }
    assert!(seen[5].as_str().unwrap().contains("have the same name and different values"), "{}", seen[5]);
    is_quiet();
}

fn whoever_has_the_export_can_compile_the_source_code_as_well() {
    let files = || {
        [
            ("inc/k.h", file("#pragma once\n#ifdef __cplusplus\nextern \"C\"\n#endif\ndouble k(int n);\n")),
            ("src/k.c", file("#include <k.h>\ndouble part(int n);\ndouble k(int n) { return part(n) / NAME; }\n")),
            (
                "src/more/k.cpp",
                file("#include <cmath>\nextern \"C\" double part(int n) { return std::sin(1e22) * n; }\n"),
            ),
        ]
    };
    // Lemma has a cos as well, and the one of the program is something else.
    let main = "#include <cstdio>\n#include <k.h>\nextern \"C\" double cos(double x) { return x + 1; }\n\
        int main(int, char **words) {\n  volatile double none = 0;\n  FILE *out = std::fopen(words[1], \"w\");\n  \
        std::fprintf(out, \"%.17g\\n\", k(3) * cos(none));\n  std::fclose(out);\n}\n";
    let Next::Call(name, mut wanted) =
        sourced(main, "native", &[], origin("some/k", &["src/*.c", "src/*/*.cpp"], &["inc"], &["NAME=7"]))
    else {
        unreachable!()
    };
    wanted["outputs"] = json!([{"name": "k.txt", "megabytes": 1}]);
    let (seen, world) = with_sources(&[("k", archive(COMMIT, &files()))], vec![Next::Call(name, wanted)]);
    let done = finish(&mut world.lemma(&["export", &super::cpp::kept(&seen[0]), "out"]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let out = world.scratch.path().join("out");
    let record: Value = serde_json::from_slice(&read(out.join("record.json"))).unwrap();
    let job = &record["jobs"][0];
    let compiled = &job["environment"]["sources"][0]["compiled"];
    for (language, option) in [("c", "-std=gnu17"), ("c++", "-std=gnu++20"), ("c", "-march=native")] {
        assert!(compiled[language].as_array().unwrap().contains(&json!(option)), "{compiled}");
    }
    assert!(!compiled.to_string().contains("NDEBUG"), "{compiled}");
    let around = compiled["around"].as_str().unwrap();
    assert!(around.contains("-isystem \"some/k/inc\"\n") && around.ends_with("\"-DNAME=7\""), "{around}");
    // Whoever does what README.txt says gets the same file, in the sandbox as well.
    let about = String::from_utf8(read(out.join("README.txt"))).unwrap();
    let commands: Vec<_> = about.lines().filter_map(|line| line.strip_prefix("    ")).collect();
    let of = |start: &str| commands.iter().filter(|line| line.starts_with(start)).copied().collect::<Vec<_>>();
    assert_eq!(
        of("git "),
        ["git clone https://github.com/some/k some/k".to_owned(), format!("git -C some/k checkout {COMMIT}")]
    );
    for (name, entry) in files() {
        let Entry::File(text) = entry else { unreachable!() };
        let path = out.join("some/k").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let run = |command: &str| {
        let words: Vec<_> = command.split(' ').map(|word| word.replace('"', "")).collect();
        let words: Vec<_> = words.iter().map(String::as_str).collect();
        super::cpp::boxed(&world, words[0], &words[1..], &out);
    };
    let compiling = commands.iter().filter(|line| line.contains("some/k/") || line.starts_with("ar "));
    let compiling: Vec<_> = compiling.copied().filter(|line| !line.starts_with("git")).collect();
    // Two files with one name do not become one object.
    assert_eq!(compiling.len(), 3, "{compiling:?}");
    compiling.iter().copied().for_each(run);
    let options: Vec<_> =
        job["parameters"]["options"]["main.cpp"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let mut lines = of("g++ ").into_iter().filter(|line| !line.contains("some/k/"));
    run(lines.next().unwrap());
    let around = around.lines().filter(|line| !line.contains("prefix-map")).collect::<Vec<_>>().join(" ");
    let program = format!("{}/main.cpp", job["program"].as_str().unwrap());
    run(&lines
        .next()
        .unwrap()
        .replace("OPTIONS", &options.join(" "))
        .replace("AROUND", &around)
        .replace("programs/NAME/*.cpp", &program));
    run(&lines.next().unwrap().replace("OBJECTS", "main.o").replace("LIBRARIES", "some-k-1.a"));
    run("program again");
    let kept = record["artifacts"].as_array().unwrap().iter().find(|one| one["name"] == "k.txt").unwrap();
    let right = read(out.join(kept["file"].as_str().unwrap()));
    assert_eq!(read(out.join("again")), right);
    assert_eq!(String::from_utf8(right).unwrap().trim().parse::<f64>().unwrap(), 1e22_f64.sin() * 3.0 / 7.0);
    is_quiet();
}

fn source_code_reaches_nothing_that_is_not_its_own() {
    let outside = Scratch::new();
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "\"SYNTHETIC-MARKER-7431\"\n").unwrap();
    let path = secret.to_str().unwrap().replace('\\', "/");
    let sources = [
        ("include.c", format!("const char *s =\n#include \"{path}\"\n;\n")),
        ("asm.c", format!("__asm__(\".data\\ns: .incbin \\\"{path}\\\"\\n.byte 0\\n.text\");\n")),
        ("up.c", "#include \"../../../../../../profiles/x.h\"\n".into()),
        ("plugin.c", "#pragma GCC plugin \"x\"\n#include \"nothing.h\"\n".into()),
    ];
    let files: Vec<_> = sources.iter().map(|(name, text)| (*name, file(text))).collect();
    let index = serving(&[("some.odd-v1.tar.gz", archive(COMMIT, &files))]);
    let world = from(
        with_pack(scripted(|question, results| match results {
            [] => sourced("int main() {}\n", "fast", &[], origin("some/odd", &[question], &["."], &[])),
            [one, ..] => say_so(one.to_string()),
        })),
        &index,
    );
    for name in ["cpp", "some/odd@v1"] {
        get(&world, name);
    }
    for (name, _) in sources {
        let done = once(&world, &["--compute"], name);
        assert!(done.stdout.contains("\"not_compiled\"") && !done.stdout.contains("MARKER"), "{name}: {}", done.stdout);
    }
    assert_eq!(entries(outside.path()), ["secret.txt"]);
    is_quiet();
}
