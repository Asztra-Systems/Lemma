//! Public C and C++ libraries: how they get here, that programs with them do what they should, and that none of them comes from
//! anybody else. The list, the libraries and the compiler are those of MSYS2, out of the folder that `LEMMA_TOOLS` names.

use support::index::{Fault, Index};

use super::compute::{Next, is_quiet, once, results, say_so, scripted, sees, with_pack};
use super::cpp::{THIRD, all_of, entries, equipped, from, kept, linked, read, real_tools};
use super::panels::at;
use super::*;
use std::process::Stdio;
use std::time::{Duration, Instant};

pub const REAL: &[(&str, fn())] = tests![
    a_library_comes_with_what_it_needs_and_stays,
    exact_numbers_and_matrices_come_out_right,
    graphs_and_geometry_come_out_right,
    another_language_finds_the_same,
    a_library_that_cannot_be_had_says_why,
    nothing_comes_from_anybody_else,
    a_list_that_is_wrong_about_one_library_is_good_for_the_others,
    whatever_goes_wrong_with_a_library_is_told,
    a_program_reaches_nothing_but_its_own_libraries,
    somebody_who_decides_hears_which_libraries_and_the_record_says_it,
];

const LIST: &str = "ucrt64.db";

/// The file of this package in the folder with the tools.
fn file_of(name: &str) -> String {
    let start = format!("mingw-w64-ucrt-x86_64-{name}-");
    let is_it =
        |file: &String| file.strip_prefix(&start).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    entries(&real_tools().unwrap()).into_iter().find(is_it).unwrap_or_else(|| panic!("no {name}"))
}

/// A server with everything that MSYS2 has for these tests.
fn msys() -> Index {
    let index = Index::start();
    for name in entries(&real_tools().unwrap()) {
        let path = real_tools().unwrap().join(&name);
        if path.is_file() && !name.starts_with("w64devkit") {
            index.put(&name, read(path));
        }
    }
    index
}

const DET: &str = "#include <Eigen/Dense>\n#include <iostream>\nint main() {\n  Eigen::Matrix3i a;\n  a << 2, 1, 0, 1, 3, 1, 0, 1, 4;\n  \
    std::cout << \"det \" << a.determinant() << \"\\n\";\n}\n";
const POWER: &str =
    "#include <gmpxx.h>\n#include <iostream>\nint main() { std::cout << (mpz_class(1) << 100) << \"\\n\"; }\n";

fn det(libraries: &[&str]) -> Next {
    linked(&[("main.cpp", DET)], "fast", libraries, &[], &[], [1, 60])
}

fn a_library_comes_with_what_it_needs_and_stays() {
    let index = msys();
    let world = from(
        with_pack(scripted(|question, results| match (question, results) {
            ("power", []) => linked(&[("main.cpp", POWER)], "fast", &["gmp"], &[], &[], [1, 60]),
            (_, []) => det(&["eigen3>=5"]),
            (_, [one, ..]) => say_so(one["stdout"].as_str().unwrap_or_else(|| one["why"].as_str().unwrap())),
        })),
        &index,
    );
    let tools = |words: &[&str]| finish(&mut world.lemma(&[&["tools"], words].concat()), b"");
    let done = once(&world, &["--compute"], "det");
    assert_eq!(done.stdout.trim(), "det 18", "{}", done.stderr);
    for part in [
        "Looking for packages at repo.msys2.org",
        "Downloading C++ compiler for programs with libraries (GCC 16.2.0",
        "Downloading eigen3 5.0.1-1 from repo.msys2.org, ",
    ] {
        assert!(done.stderr.contains(part), "{part}: {}", done.stderr);
    }
    assert!(done.stderr.contains(" · with eigen3 5.0.1-1 · 23 packages downloaded, "), "{}", done.stderr);
    // The list with its signature, the compiler, and the one library, which needs nothing else.
    let compiler = index.requests().len() - 3;
    assert_eq!(compiler, 22, "{:?}", index.requests().iter().map(|one| one.path.clone()).collect::<Vec<_>>());
    assert!(entries(&world.home().join("tools/libraries/new")).is_empty());
    let done = tools(&[]);
    for part in
        ["eigen3 5.0.1-1\n", "cpp-libraries C++ compiler for programs with libraries (GCC 16.2.0", "Not here  cpp "]
    {
        assert!(done.stdout.contains(part), "{part}: {}", done.stdout);
    }
    // From here on it works without a network, but nothing new does.
    index.vanish();
    let done = once(&world, &["--compute"], "det again");
    assert!(done.stdout.trim() == "det 18" && !done.stderr.contains("ownload"), "{} {}", done.stdout, done.stderr);
    assert_eq!(once(&world, &["--compute"], "power").stdout.trim(), "tool_offline");
    // Whoever has changed a file of it gets another one, or none.
    let parts = world.home().join("tools/libraries/parts");
    let part = parts.join(entries(&parts).into_iter().find(|name| name.starts_with("eigen3-")).unwrap());
    let changed = part.join("files/include/eigen3/Eigen/Dense");
    let whole = read(&changed);
    fs::write(&changed, [&*whole, b"\n#error changed\n"].concat()).unwrap();
    assert_eq!(once(&world, &["--compute"], "now?").stdout.trim(), "tool_offline");
    fs::write(&changed, whole).unwrap();
    assert_eq!(once(&world, &["--compute"], "and now?").stdout.trim(), "det 18");
    assert!(tools(&["remove", "gmp"]).code() == 1 && tools(&["remove", "eigen3"]).code() == 0);
    assert!(!part.exists());
    let done = tools(&["add", "eigen3"]);
    assert!(done.code() == 1 && done.stderr.contains("cannot be reached now"), "{}", done.stderr);
    let done = tools(&["remove", "--all"]);
    assert!(done.code() == 0 && entries(&parts).is_empty(), "{} {}", done.stdout, done.stderr);
    assert!(entries(&world.home().join("tools/libraries/lists")).is_empty());
    is_quiet();
}

/// Gets this and all that it needs, if it is not here from an earlier run.
fn get(world: &World, name: &str) {
    let start = Instant::now();
    let mut child = world.lemma(&["tools", "add", name]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(300), "{name}");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("{name} is here after {:.1} s", start.elapsed().as_secs_f64());
}

/// Runs this alone, and returns what it prints.
fn printed(name: &str, text: &str, build: &str, libraries: &[&str], memory: u64) -> String {
    let next = std::sync::Mutex::new(Some(linked(&[(name, text)], build, libraries, &[], &[], [memory, 120])));
    let world = equipped(scripted(move |_, results| match results {
        [] => next.lock().unwrap().take().unwrap(),
        _ => say_so("That is all."),
    }));
    libraries.iter().for_each(|library| get(&world, library));
    let done = once(&world, &["--compute"], "try");
    let [one] = &*results(&world) else { panic!("{}", done.stderr) };
    assert_eq!((&one["status"], &one["warnings"]), (&json!("completed"), &Value::Null), "{one}");
    assert!(!one.to_string().contains(":\\\\") && !one.to_string().contains(":/"), "{one}");
    println!("{}", done.stderr.lines().find(|line| line.contains("completed")).unwrap());
    one["stdout"].as_str().unwrap().to_owned()
}

fn exact_numbers_and_matrices_come_out_right() {
    assert_eq!(
        printed("exact.cpp", include_str!("libraries/exact.cpp"), "fast", &["flint", "mpfr", "gmp"], 3),
        "digits of 1000! 2568 sum 10539\nH(30) = 9304682830147/2329089562800\n\
            pi = 3.141592653589793238462643383279502884197169399375105820974945\nfactors of x^105 - 1: 8\n\
            det 35740566642812256256 right\n"
    );
    assert_eq!(printed("third.c", THIRD, "fast", &["gmp"], 1), "0.333333333333333 1.41421356237\n");
    // Its import library is empty at MSYS2, and its headers make `long` something else. Class numbers of imaginary quadratic fields, the first of them known since Gauss.
    let classes = "#include <pari/pari.h>\n#include <cstdio>\n#include <initializer_list>\nint main() {\n  pari_init(64000000, 500000);\n  \
        for (int d : {-163, -47, -71, -5923})\n    \
        std::printf(\"h(%d) = %d\\n\", d, (int)itos(gel(quadclassunit0(stoi(d), 0, nullptr, DEFAULTPREC), 1)));\n  pari_close();\n}\n";
    assert_eq!(
        printed("classes.cpp", classes, "fast", &["pari"], 1),
        "h(-163) = 1\nh(-47) = 5\nh(-71) = 7\nh(-5923) = 7\n"
    );
    for build in ["fast", "checked"] {
        let lines = printed("matrix.cpp", include_str!("libraries/matrix.cpp"), build, &["eigen3", "boost"], 1);
        assert_eq!(lines, "path right\nhilbert 1 11445589052352 1\n", "{build}");
    }
    is_quiet();
}

fn graphs_and_geometry_come_out_right() {
    let lines = printed("petersen.c", include_str!("libraries/petersen.c"), "fast", &["nauty"], 1);
    assert_eq!(lines, "symmetries 120 orbits 1\n");
    let lines = printed("hull.cpp", include_str!("libraries/hull.cpp"), "fast", &["cgal"], 1);
    assert_eq!(lines, "hull 3 planar 10\n");
    is_quiet();
}

/// Two programs that have nothing in common but the question.
fn another_language_finds_the_same() {
    const COUNT: &str = "import itertools, math\n\
        pairs = list(itertools.combinations(range(5), 2))\n\
        edges = {frozenset((a, b)) for a, b in itertools.combinations(range(10), 2) if not set(pairs[a]) & set(pairs[b])}\n\
        near = [[b for b in range(10) if frozenset((a, b)) in edges] for a in range(10)]\n\
        def extend(images):\n    at = len(images)\n    if at == 10: return 1\n    \
        return sum(extend(images + [to]) for to in range(10) if to not in images and\n        \
        all((frozenset((a, at)) in edges) == (frozenset((images[a], to)) in edges) for a in range(at)))\n\
        print('symmetries', extend([]), 'orbits 1')\nprint(sum(map(int, str(math.factorial(1000)))))";
    let (seen, _, _) = all_of(vec![
        linked(&[("petersen.c", include_str!("libraries/petersen.c"))], "fast", &["nauty"], &[], &[], [1, 60]),
        linked(
            &[(
                "main.cpp",
                "#include <gmpxx.h>\n#include <iostream>\nint main() {\n  mpz_class all = 1;\n  for (int n = 2; n <= 1000; ++n) all *= n;\n  \
                    int sum = 0;\n  for (char c : all.get_str()) sum += c - '0';\n  std::cout << sum << \"\\n\";\n}\n",
            )],
            "native",
            &["gmp"],
            &[],
            &[],
            [1, 60],
        ),
        Next::Run(COUNT.into(), 60),
    ]);
    let stdout = |at: usize| seen[at]["stdout"].as_str().unwrap_or_else(|| panic!("{}", seen[at]));
    assert_eq!(format!("{}{}", stdout(0), stdout(1)), stdout(2));
    is_quiet();
}

fn a_library_that_cannot_be_had_says_why() {
    let index = msys();
    let many: &'static [&'static str] =
        &["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q"];
    let world = from(
        with_pack(scripted(move |question, results| match (question, results) {
            ("many", []) => det(many),
            (libraries, []) => det(&libraries.split(' ').collect::<Vec<_>>()),
            (_, [one, ..]) => say_so(one["about"].as_str().unwrap_or_else(|| one.as_str().unwrap())),
        })),
        &index,
    );
    let cases = [
        (
            "eigen",
            "Not run. One of these libraries is not among those that Lemma can get. There is no `eigen`. There are these: eigen3.",
        ),
        (
            "gmp>=99",
            "Not run. These libraries are not there like this. There is gmp 6.3.0 and no other version, and not gmp>=99.",
        ),
        (
            "blis cblas",
            "Not run. These libraries are not there like this. blis and cblas cannot be used together, and these libraries need both.",
        ),
        ("../gmp", "Not run. This takes 1 to 16 `files`"),
        ("https://example.org/x", "Not run. This takes 1 to 16 `files`"),
        ("many", "Not run. This takes 1 to 16 `files`"),
    ];
    for (libraries, about) in cases {
        let done = once(&world, &["--compute"], libraries);
        assert!(done.stdout.starts_with(about), "{libraries}: {} {}", done.stdout, done.stderr);
    }
    // Neither the compiler nor any library was needed to find that out, and nobody asks for the list again and again.
    let asked: Vec<_> = index.requests().iter().map(|one| one.path.clone()).collect();
    assert_eq!(asked, ["/files/ucrt64.db", "/files/ucrt64.db.sig"]);
    is_quiet();
}

fn nothing_comes_from_anybody_else() {
    let whole = read(real_tools().unwrap().join(LIST));
    let mut other = whole.clone();
    other[whole.len() / 2] ^= 1;
    let signature = format!("{LIST}.sig");
    let half = |index: &Index| index.put(&signature, read(real_tools().unwrap().join(&signature))[..200].to_vec());
    type Change<'a> = &'a dyn Fn(&Index);
    let cases: [(&str, Change<'_>, &str); 6] = [
        ("one bit of the list is different", &|index| index.put(LIST, other.clone()), "tool_unsigned"),
        ("half of a signature", &half, "tool_unsigned"),
        ("no signature", &|index| index.withdraw(&signature), "library_gone"),
        ("another library", &|index| index.fail(&file_of("eigen3"), Some(Fault::Other)), "tool_damaged"),
        ("a library is gone", &|index| index.withdraw(&file_of("eigen3")), "library_gone"),
        (
            "a part of the compiler is another one",
            &|index| index.fail(&file_of("isl"), Some(Fault::Other)),
            "tool_damaged",
        ),
    ];
    for (what, change, why) in cases {
        let index = msys();
        change(&index);
        let world = from(
            with_pack(scripted(|_, results| match results {
                [] => det(&["eigen3"]),
                [one, ..] => say_so(one["why"].as_str().unwrap_or("it ran")),
            })),
            &index,
        );
        let done = once(&world, &["--compute"], "det");
        assert_eq!(done.stdout.trim(), why, "{what}: {}", done.stderr);
        let is_there = |start: &str| {
            entries(&world.home().join("tools/libraries/parts")).iter().any(|name| name.starts_with(start))
        };
        assert!(!is_there("eigen3"), "{what}");
        assert!(entries(&world.home().join("tools/libraries/new")).is_empty(), "{what}");
        assert!(why != "tool_unsigned" || entries(&world.home().join("tools/libraries/lists")).is_empty(), "{what}");
    }
    is_quiet();
}

/// The list is right and signed, but one file of it is not there today, or somebody hands out the list of last year.
fn a_list_that_is_wrong_about_one_library_is_good_for_the_others() {
    let index = msys();
    let world = from(with_pack(scripted(|_, _| say_so("Nothing."))), &index);
    let tools = |words: &[&str]| finish(&mut world.lemma(&[&["tools"], words].concat()), b"");
    let nauty = file_of("nauty");
    index.withdraw(&nauty);
    get(&world, "gmp");
    for _ in 0..2 {
        let done = tools(&["add", "nauty"]);
        let words = "repo.msys2.org has a file on its list that it does not hand out now.";
        assert!(done.code() == 1 && done.stderr.contains(words) && done.stderr.contains("nauty"), "{}", done.stderr);
    }
    let done = tools(&["add", "eigen3"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(
        done.stdout.contains("eigen3 5.0.1-1 is ready, with all that it needs, as MSYS2 had it on 2026-"),
        "{}",
        done.stdout
    );
    index.put(&nauty, read(real_tools().unwrap().join(&nauty)));
    assert_eq!(tools(&["add", "nauty"]).code(), 0);
    // Whoever has seen a newer list does not go back.
    let lists = world.home().join("tools/libraries/lists");
    assert_eq!(entries(&lists), ["0001"]);
    let about = lists.join("0001/about.json");
    let mut newer: Value = serde_json::from_slice(&read(&about)).unwrap();
    (newer["database"], newer["signed"]) = ("0".repeat(64).into(), 4_000_000_000_u64.into());
    fs::write(&about, newer.to_string()).unwrap();
    let day = std::time::SystemTime::now() - Duration::from_secs(25 * 3_600);
    fs::File::options().write(true).open(&about).unwrap().set_modified(day).unwrap();
    let done = tools(&["add", "nobody-has-this"]);
    assert!(
        done.code() == 1 && done.stderr.contains("an older list of libraries than the one that is here"),
        "{}",
        done.stderr
    );
    assert_eq!(entries(&lists), ["0001"]);
    is_quiet();
}

fn whatever_goes_wrong_with_a_library_is_told() {
    let flint = "#include <flint/fmpz.h>\n#include <flint/fmpz_mat.h>\n#include <cstdio>\nint main() {\n  std::puts(\"begun\");\n  std::fflush(stdout);\n  \
        fmpz_mat_t a; fmpz_mat_init(a, 90, 90); fmpz_mat_one(a); fmpz_t n; fmpz_init(n); fmpz_mat_det(n, a);\n  \
        std::printf(\"%ld\\n\", (long)fmpz_get_si(n));\n}\n";
    let (seen, _, _) = all_of(vec![
        det(&[]),
        det(&["gmp"]),
        // It asks for memory before the program begins, more than this one has.
        linked(&[("main.cpp", flint)], "fast", &["flint"], &[], &[], [1, 60]),
        linked(&[("main.cpp", flint)], "fast", &["flint"], &[], &[], [3, 60]),
        linked(
            &[(
                "main.cpp",
                "#include <Eigen/Dense>\nint main(int c, char **) { Eigen::VectorXd v(3); v.setZero(); return int(v(c + 5)); }\n",
            )],
            "checked",
            &["eigen3"],
            &[],
            &[],
            [1, 60],
        ),
        linked(
            &[(
                "main.cpp",
                "#include <gmpxx.h>\n#include <iostream>\nint main() { mpz_class a = 1, b = 0; std::cout << a / b; }\n",
            )],
            "fast",
            &["gmp"],
            &[],
            &[],
            [1, 60],
        ),
    ]);
    for one in &seen[..2] {
        assert!(one["stderr"].as_str().unwrap().contains("Eigen/Dense: No such file or directory"), "{one}");
    }
    assert!(seen[2]["about"].as_str().unwrap().ends_with("Set `memory_gb` to 3 or 4."), "{}", seen[2]);
    assert_eq!(seen[3]["stdout"], "begun\n1\n", "{}", seen[3]);
    assert_eq!(seen[4]["status"], "nonzero_exit", "{}", seen[4]);
    assert!(seen[4]["stderr"].as_str().unwrap().contains("eigen3/include/eigen3/Eigen/"), "{}", seen[4]);
    assert_eq!(seen[5]["status"], "nonzero_exit", "{}", seen[5]);
    for one in &seen {
        assert!(!one.to_string().contains(":\\\\") && !one.to_string().contains(":/"), "{one}");
    }
    is_quiet();
}

fn a_program_reaches_nothing_but_its_own_libraries() {
    let (seen, _, _) = all_of(vec![linked(
        &[(
            "main.cpp",
            "#include <cstdio>\n#include <filesystem>\n#include <gmpxx.h>\nint main(int, char **words) {\n  std::error_code none;\n  \
                for (auto name : {\"../in\", \"../obj\", \"../../..\", \"../../../../tools\", \"../../../../tools/libraries\", \
                \"../../../../tools/libraries/parts\"}) {\n    std::filesystem::directory_iterator all(name, none);\n    \
                std::printf(\"%d\", !none);\n  }\n  std::printf(\"\\n\");\n  mpz_class n = 7;\n  \
                for (auto &one : std::filesystem::directory_iterator(std::filesystem::path(\"..\") / \"..\", none)) std::puts(one.path().string().c_str());\n  \
                std::puts(n.get_str().c_str());\n}\n",
        )],
        "fast",
        &["gmp"],
        &[],
        &[],
        [1, 60],
    )]);
    assert_eq!(seen[0]["stdout"], "000000\n7\n", "{}", seen[0]);
    is_quiet();
}

fn somebody_who_decides_hears_which_libraries_and_the_record_says_it() {
    let world = equipped(scripted(|_, results| match results {
        [] => linked(
            &[(
                "main.cpp",
                "#include <fstream>\n#include <gmpxx.h>\nint main(int, char **words) { std::ofstream(words[1]) << (mpz_class(1) << 100); }\n",
            )],
            "fast",
            &["gmp", "boost"],
            &[],
            &[("power.txt", 1)],
            [1, 60],
        ),
        _ => say_so("That is all."),
    }));
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("power");
    let panel = window.asks("Run this program?").split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(panel.contains("It uses these public libraries") && panel.contains("gmp"), "{panel}");
    super::panels::choose(&mut window, "Run it ");
    sees(&mut window, "That is all.");
    window.leave();
    let done = finish(&mut world.lemma(&["export", &kept(&results(&world)[0]), "out"]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let (mut about, mut left) = (String::new(), vec![world.scratch.path().join("out")]);
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            match entry.path().is_dir() {
                true => left.push(entry.path()),
                false => about += &String::from_utf8_lossy(&read(entry.path())),
            }
        }
    }
    let hash = |bytes: &[u8]| lemma_exec::place::sum(&mut &*bytes).unwrap().map(|byte| format!("{byte:02x}")).concat();
    let tools = real_tools().unwrap();
    let parts = [
        "6.3.0-3".into(),
        "LGPL-3.0-or-later".into(),
        hash(&read(tools.join(file_of("gmp")))),
        hash(&read(tools.join(LIST))),
    ];
    for part in parts {
        assert!(about.contains(&*part), "{part}: {about}");
    }
    // Boost has too many headers to read them all again. Whoever takes its hash for all that is in there has to hear of that.
    let record: Value = serde_json::from_slice(&read(world.scratch.path().join("out/record.json"))).unwrap();
    let libraries = record["jobs"][0]["environment"]["libraries"].as_array().unwrap();
    let covers = |name: &str| {
        let one = libraries.iter().find(|one| one[0] == name).unwrap_or_else(|| panic!("{libraries:?}"));
        assert_eq!(one[4].as_str().unwrap().len(), 64, "{one}");
        one[5].as_str().unwrap().to_owned()
    };
    assert_eq!(covers("gmp"), "all files");
    assert_eq!(covers("boost"), "names and sizes of all files, and what is in its libraries, but not in its headers");
    is_quiet();
}
