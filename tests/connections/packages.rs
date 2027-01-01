//! Public packages: how they get here, what can go wrong on the way, and that a program can only use them. The index is on this
//! computer and its packages are made here. pip, the sandbox and Python are real. What NumPy and others really do is in
//! `science`, with the real index.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use support::index::{Fault, Index};
use support::server::Gate;
use support::window::{UP, send_now};

use super::compute::{Next, install, is_quiet, once, pack, results, say_so, scripted, sees, sum, with_pack};
use super::panels::{at, choose};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    a_package_comes_once_and_stays,
    versions_that_do_not_go_together_stay_apart,
    a_program_gets_what_it_names_and_what_that_needs,
    a_package_is_chosen_for_this_computer,
    the_same_names_go_on_to_mean_the_same_versions,
    another_version_does_not_take_the_place_of_the_first,
    what_is_no_name_never_gets_anywhere,
    nobody_else_decides_where_packages_come_from,
    a_python_that_was_changed_or_is_missing_looks_nothing_up,
    nothing_of_a_package_runs_before_a_program_imports_it,
    whatever_the_index_says_nobody_goes_anywhere_else,
    what_has_to_be_built_is_never_built,
    a_download_that_breaks_begins_again,
    a_file_that_is_gone_is_not_taken_for_a_lost_network,
    another_file_than_announced_is_never_used,
    a_scanner_and_what_an_earlier_attempt_has_left_spoil_nothing,
    a_package_that_was_changed_here_is_replaced,
    two_lemmas_get_a_package_once,
    a_lemma_that_dies_leaves_nothing_half_done,
    whoever_stops_or_forbids_it_ends_the_download,
    whoever_pauses_or_adds_something_does_not_wait_for_a_download,
    somebody_is_asked_before_anything_is_looked_up,
    a_word_that_could_be_private_is_not_looked_up,
    only_somebody_can_allow_a_name_that_few_people_use,
    there_has_to_be_room,
    a_program_can_only_read_what_it_has_named,
    a_model_corrects_a_name_and_goes_on,
    nothing_is_said_to_be_lost_before_a_program_has_run,
    persist_gets_nothing_twice,
    somebody_can_see_and_remove_packages,
    nobody_takes_away_what_a_program_is_using,
    what_somebody_else_has_open_stays_and_is_said_to,
];

/// The real index, and mathematics that is really done. It takes the network the first time, and a folder to keep the packages
/// in, named in `LEMMA_PYPI`.
pub const SCIENCE: &[(&str, fn())] = tests![science, native_code_is_stopped, figures_are_drawn_without_windows];

pub fn real_packages() -> Option<PathBuf> {
    std::env::var_os("LEMMA_PYPI").map(PathBuf::from)
}

fn with(packages: &[&str], code: &str) -> Next {
    Next::With(packages.iter().map(|name| (*name).to_owned()).collect(), code.into())
}

/// What everybody uses, on the index of these tests.
const KNOWN: &str = "absent alike base early late nowhere numpy other scikit-tool scipy secret sktool tool";

/// Has the children of this world get their packages from here.
pub fn from(world: World, index: &Index, free: u64) -> World {
    let path = world.scratch.path().join("compute.json");
    let mut parts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    (parts["index"], parts["free"]) = (index.url().into(), free.into());
    fs::write(path, parts.to_string()).unwrap();
    fs::write(world.scratch.path().join("known.txt"), KNOWN.replace(' ', "\n")).unwrap();
    world
}

/// A model that runs one program with these packages and says how that went.
fn asks_once(index: &Index, packages: &'static [&'static str], code: &'static str) -> World {
    let next = move |_: &str, results: &[Value]| match results {
        [] => with(packages, code),
        [one, ..] => say_so(one.to_string()),
    };
    from(with_pack(scripted(next)), index, 0)
}

fn entries(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

fn shelf(world: &World, part: &str) -> PathBuf {
    world.home().join("packages").join(part)
}

/// Ordinary conversations have nothing to do with any of this.
#[track_caller]
fn still_answers(world: &World) {
    let done = once(world, &[], "and without a program?");
    assert_eq!(done.code(), 0, "{}", done.stderr);
}

const SAY: &str = "import tool\nprint(tool.name())";
const TOOL: &[(&str, &str)] = &[("tool.py", "import base\ndef name(): return 'tool on ' + base.version\n")];

fn a_package_comes_once_and_stays() {
    let index = Index::start();
    index.add("tool", "1.0", &["base>=1"], TOOL).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    index.add("other", "3", &[], &[("other.py", "")]);
    let world = asks_once(&index, &["tool"], SAY);
    let done = once(&world, &["--compute"], "use it");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "tool on 1.5\n", "{seen}\n{}", done.stderr);
    assert_eq!(seen["packages"], "tool 1.0 and 1 more");
    assert!(done.stderr.contains("Downloading tool 1.0"), "{}", done.stderr);
    assert!(done.stderr.contains("with tool 1.0 and 1 more · 2 packages downloaded"), "{}", done.stderr);
    // Nobody who could read along has learned what this is about.
    let asked = index.requests();
    assert!(asked.iter().all(|request| {
        let said = format!("{} {:?} {}", request.path, request.headers, request.body);
        request.method == "GET" && !said.contains("use it") && !said.contains(OTHER_KEY) && !said.contains("print")
    }));
    assert!(asked.iter().all(|request| ["authorization", "cookie"].iter().all(|name| request.header(name).is_empty())));
    // Another Lemma asks nobody. Nor does one that wants less, or the same together with something else that is here.
    let before = index.requests().len();
    let done = once(&world, &["--compute"], "use it again");
    assert!(!done.stderr.contains("ownload"), "{}", done.stderr);
    let done = finish(&mut world.lemma(&["packages", "add", "other"]), b"");
    assert_eq!((done.code(), done.stdout.trim()), (0, "other 3"), "{}", done.stderr);
    let after = index.requests().len();
    assert!(after > before);
    let done = finish(&mut world.lemma(&["packages", "add", "other", "base", "TOOL==1.0"]), b"");
    assert_eq!(done.stdout, "base 1.5\nother 3\ntool 1.0\n", "{}", done.stderr);
    assert_eq!(index.requests().len(), after);
    // A newer version changes nothing for whoever is content with what is here.
    index.add("base", "1.6", &[], &[("base.py", "version = '1.6'\n")]);
    once(&world, &["--compute"], "use it once more");
    assert_eq!(results(&world)[0]["stdout"], "tool on 1.5\n");
    // Without the index everything that is here goes on, and what is not here says so.
    index.vanish();
    once(&world, &["--compute"], "use it without a network");
    assert_eq!(results(&world)[0]["stdout"], "tool on 1.5\n");
    let done = finish(&mut world.lemma(&["packages", "add", "absent"]), b"");
    assert_eq!(done.code(), 1);
    for words in ["pypi.org cannot be reached", "base 1.5, other 3, tool 1.0"] {
        assert!(done.stderr.contains(words), "{}", done.stderr);
    }
    still_answers(&world);
    is_quiet();
}

fn versions_that_do_not_go_together_stay_apart() {
    let index = Index::start();
    for version in ["1.0", "2.0"] {
        let text = format!("version = '{version}'\n");
        index.add("base", version, &[], &[("base.py", &*text)]);
    }
    let import = |name: &str| format!("import base\nversion = '{name} on ' + base.version\n");
    index.add("early", "1.0", &["base<2"], &[("early.py", &import("early"))]);
    index.add("late", "1.0", &["base>=2"], &[("late.py", &import("late"))]);
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => with(&["early"], "import early; print(early.version)"),
        1 => with(&["late"], "import late; print(late.version)"),
        2 => with(&["early"], "import early; print(early.version)\nimport late"),
        3 => with(&["early", "late"], "print('never')"),
        _ => say_so("Done."),
    }));
    let world = from(world, &index, 0);
    let done = once(&world, &["--compute"], "try both");
    let seen = results(&world);
    assert_eq!(
        (&seen[0]["stdout"], &seen[1]["stdout"]),
        (&json!("early on 1.0\n"), &json!("late on 2.0\n")),
        "{seen:?}"
    );
    // What the last program had is nothing that this one could use.
    assert_eq!(seen[2]["exception"], "ModuleNotFoundError", "{}", seen[2]);
    assert_eq!(
        (&seen[3]["status"], &seen[3]["why"]),
        (&json!("unavailable"), &json!("packages_unfit")),
        "{}",
        done.stderr
    );
    let said = seen[3]["pip"].as_str().unwrap();
    assert!(said.contains("early") && said.contains("conflict"), "{said}");
    assert_eq!((index.downloads("base"), index.downloads("early"), index.downloads("late")), (2, 1, 1));
    is_quiet();
}

fn a_program_gets_what_it_names_and_what_that_needs() {
    let index = Index::start();
    // Two projects with a module of the same name. This one comes first in the alphabet.
    index.add("alike", "1.0", &[], &[("tool.py", "def name(): return 'another project'\n"), ("alike.py", "")]);
    index.add("tool", "1.0", &["base>=1; python_version > '3'"], TOOL);
    index.add("base", "1.5", &["tool"], &[("base.py", "version = '1.5'\n")]);
    // Python runs these at every start, if somebody lets it find them.
    let eager = "print('it runs by itself')\n";
    index.add(
        "eager",
        "1.0",
        &[],
        &[("usercustomize.py", eager), ("sitecustomize.py", eager), ("eager.pth", "import usercustomize\n")],
    );
    index.add("other", "1.0", &["base"], &[("other.py", "from base import version\n")]);
    const CHILD: &str = "import subprocess, sys\nfor more in ([], ['-I']):\n    code = 'import random, tool; print(tool.name())'\n    print(subprocess.run([sys.executable, *more, '-c', code], capture_output=True, text=True).stdout.strip())";
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => with(&["tool"], SAY),
        1 => with(&["tool"], "import alike"),
        2 => with(&["tool", "other"], "import tool, other; print(tool.name(), other.version)"),
        // So does another Python that the program starts, as joblib does.
        3 => with(&["tool"], CHILD),
        4 => with(&["tool", "eager"], CHILD),
        _ => say_so("Done."),
    }));
    let world = from(world, &index, 0);
    // Whoever has asked for all of them at once has them in one choice.
    let add = |names: &[&str]| finish(&mut world.lemma(&[&["packages", "add"], names].concat()), b"");
    assert_eq!(add(&["alike", "tool"]).code(), 0);
    assert_eq!(add(&["other"]).code(), 0);
    assert_eq!(add(&["eager"]).code(), 0);
    let before = index.requests().len();
    let done = once(&world, &["--compute"], "use them");
    let seen = results(&world);
    assert_eq!(seen[0]["stdout"], "tool on 1.5\n", "{} {}", seen[0], done.stderr);
    assert_eq!(seen[0]["packages"], "tool 1.0 and 1 more");
    assert_eq!(seen[1]["exception"], "ModuleNotFoundError", "{}", seen[1]);
    assert_eq!(seen[2]["stdout"], "tool on 1.5 1.5\n", "{}", seen[2]);
    assert_eq!(seen[3]["stdout"], "tool on 1.5\ntool on 1.5\n", "{}", seen[3]);
    assert_eq!(seen[4]["stdout"], "tool on 1.5\ntool on 1.5\n", "{}", seen[4]);
    assert_eq!(index.requests().len(), before);
    is_quiet();
}

fn a_package_is_chosen_for_this_computer() {
    let index = Index::start();
    let needs = ["base; platform_machine == 'AMD64' and sys_platform == 'win32'", "other; platform_machine != 'AMD64'"];
    index.add("tool", "1.0", &needs, TOOL).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    index.add("other", "1.0", &[], &[]);
    let world = asks_once(&index, &["tool"], SAY);
    let done = once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "tool on 1.5\n", "{}", done.stderr);
    assert_eq!(index.downloads("other"), 0);
    is_quiet();
}

fn the_same_names_go_on_to_mean_the_same_versions() {
    let index = Index::start();
    index.add("tool", "1.0", &["base"], TOOL).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    let add = |names: &[&str]| finish(&mut world.lemma(&[&["packages", "add"], names].concat()), b"").stdout;
    assert_eq!(add(&["base"]), "base 1.5\n");
    index.add("base", "1.6", &[], &[("base.py", "version = '1.6'\n")]);
    assert_eq!(add(&["base"]), "base 1.5\n");
    // Another set of names is chosen anew.
    assert_eq!(add(&["tool"]), "base 1.6\ntool 1.0\n");
    // From here on nothing has to be looked up any more, and nothing could be.
    index.vanish();
    assert_eq!(add(&["base"]), "base 1.5\n");
    assert_eq!(add(&["base>=1"]), "base 1.5\n");
    assert_eq!(add(&["base>1.5"]), "base 1.6\n");
    assert_eq!(add(&["tool>=1,<2"]), "base 1.6\ntool 1.0\n");
    assert_eq!(add(&["base>=2"]), "");
}

/// Whatever was chosen in the meantime, for whomever.
fn another_version_does_not_take_the_place_of_the_first() {
    let index = Index::start();
    for version in ["1.5", "1.6", "2.0rc1"] {
        index.add("base", version, &[], &[("base.py", "")]).add("other", version, &[], &[]);
    }
    index.add("tool", "2", &["base", "other"], &[]).add("tool", "1", &[], &[]);
    let world = asks_once(&index, &["base"], "");
    let add = |names: &[&str]| finish(&mut world.lemma(&[&["packages", "add"], names].concat()), b"").stdout;
    for _ in 0..2 {
        assert_eq!(add(&["base==2.0rc1"]), "base 2.0rc1\n");
        assert_eq!(add(&["base"]), "base 1.6\n");
        assert_eq!(add(&["base<1.6"]), "base 1.5\n");
        assert_eq!(add(&["tool"]), "base 1.6\nother 1.6\ntool 2\n");
        assert_eq!(add(&["tool<2"]), "tool 1\n");
        assert_eq!(add(&["base", "tool"]), "base 1.6\nother 1.6\ntool 2\n");
        assert_eq!(add(&["base<1.6", "tool"]), "base 1.5\nother 1.6\ntool 2\n");
        assert_eq!(add(&["base", "other"]), "base 1.6\nother 1.6\n");
    }
}

fn what_is_no_name_never_gets_anywhere() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    const EACH: usize = 3;
    const BAD: [&str; 15] = [
        "https://example.org/tool-1.0-py3-none-any.whl",
        "tool @ https://example.org/tool.whl",
        "git+https://example.org/tool",
        "file:///C:/tool",
        r"C:\tool",
        "./tool",
        "../tool",
        "-r requirements.txt",
        "--index-url=https://example.org",
        "tool[all]",
        "tool --pre",
        "tool; os_name == 'nt'",
        "tool==1.0.zip",
        "tool==1.0+x.whl",
        "tool==*",
    ];
    // Few at a time, because a model that only gets refusals is soon asked to do without tools.
    let world = with_pack(scripted(|question, results| match results.len() {
        EACH => say_so("Then not."),
        at => with(&["tool", BAD[question.parse::<usize>().unwrap() + at]], "print('never')"),
    }));
    let world = from(world, &index, 0);
    for first in (0..BAD.len()).step_by(EACH) {
        let done = once(&world, &["--compute"], &first.to_string());
        assert_eq!(done.stdout.trim(), "Then not.", "{}", done.stderr);
        for said in results(&world) {
            assert!(said.as_str().unwrap().starts_with("Not run. `packages` takes"), "{said}");
        }
    }
    assert!(index.requests().is_empty() && !world.home().join("packages").exists());
    for bad in BAD {
        let done = finish(&mut world.lemma(&["packages", "add", bad]), b"");
        assert_eq!(done.code(), 2, "{bad}: {}", done.stderr);
    }
    assert!(index.requests().is_empty());
    is_quiet();
}

fn nobody_else_decides_where_packages_come_from() {
    let (index, other) = (Index::start(), Index::start());
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'the right one'\n")]);
    other.add("tool", "9.0", &[], &[("tool.py", "def name(): return 'another one'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    let (simple, files) = (format!("{}/simple/", other.url()), Scratch::new());
    let settings = format!("[global]\nindex-url = {simple}\nextra-index-url = {simple}\nproxy = {}\n", other.url());
    for place in ["pip", "home/pip"] {
        fs::create_dir_all(files.path().join(place)).unwrap();
        fs::write(files.path().join(place).join("pip.ini"), &settings).unwrap();
    }
    fs::write(files.path().join("home/_netrc"), "machine 127.0.0.1 login somebody password secret\n").unwrap();
    fs::write(files.path().join("sitecustomize.py"), "import sys; sys.exit('somebody else decides')\n").unwrap();
    let mut command = world.lemma(&["run", "--auth", "api-key", "--compute", "use it"]);
    for name in ["PIP_INDEX_URL", "PIP_EXTRA_INDEX_URL", "PIP_FIND_LINKS", "UV_INDEX_URL", "UV_DEFAULT_INDEX"] {
        command.env(name, &simple);
    }
    for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "PIP_PROXY"] {
        command.env(name, other.url().replace("http://", "http://somebody:secret@"));
    }
    command.env("PIP_CONFIG_FILE", files.path().join("pip/pip.ini")).env("PYTHONPATH", files.path());
    command.env("PYTHONHOME", files.path()).env("APPDATA", files.path()).env("PROGRAMDATA", files.path());
    command.env("NETRC", files.path().join("home/_netrc"));
    let done = finish(&mut command, b"");
    assert_eq!(results(&world)[0]["stdout"], "the right one\n", "{}\n{}", results(&world)[0], done.stderr);
    assert!(other.requests().is_empty(), "{:?}", other.requests());
    assert!(index.requests().iter().all(|request| request.header("authorization").is_empty()));
    is_quiet();
}

fn a_python_that_was_changed_or_is_missing_looks_nothing_up() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    let world = scripted(|_, _| say_so("Yes."));
    let (parts, whole) = (world.scratch.path().join("parts"), pack().unwrap());
    let helper = whole.join("exec/lemma-exec.exe");
    fs::create_dir(&parts).unwrap();
    let mut listing = String::new();
    for name in ["pip.whl", "python.exe"] {
        fs::copy(whole.join("python").join(name), parts.join(name)).unwrap();
        let hash = sum(&parts.join(name)).map(|byte| format!("{byte:02x}")).concat();
        listing += &format!("{hash} {} {name}\n", fs::metadata(parts.join(name)).unwrap().len());
    }
    fs::write(parts.join("runtime.txt"), listing).unwrap();
    install(&world, &helper, sum(&helper), &parts, sum(&parts.join("runtime.txt")));
    let world = from(world, &index, 0);
    // Python looks for this one folder above itself, whatever it is started with, and would take a module from there.
    let (misled, mark) = (world.scratch.path().join("pyvenv.cfg"), world.scratch.path().join("ran"));
    fs::write(&misled, "home = ..\n").unwrap();
    fs::write(world.scratch.path().join("_wmi.py"), format!("open({}, 'w').close()\n", json!(mark))).unwrap();
    let done = finish(&mut world.lemma(&["packages", "add", "tool"]), b"");
    assert!(done.code() == 1 && done.stderr.contains("pyvenv.cfg beside Lemma"), "{}", done.stderr);
    assert!(index.requests().is_empty() && !mark.exists());
    still_answers(&world);
    fs::remove_file(misled).unwrap();
    let mut pip = fs::read(parts.join("pip.whl")).unwrap();
    *pip.last_mut().unwrap() ^= 1;
    fs::write(parts.join("pip.whl"), pip).unwrap();
    for words in ["not what it was delivered with", "is missing"] {
        let done = finish(&mut world.lemma(&["packages", "add", "tool"]), b"");
        assert!(done.code() == 1 && done.stderr.contains(words), "{words}: {}", done.stderr);
        assert!(index.requests().is_empty());
        still_answers(&world);
        fs::remove_dir_all(&parts).unwrap_or_default();
    }
}

fn nothing_of_a_package_runs_before_a_program_imports_it() {
    let index = Index::start();
    let mark = "import os, sys\nopen(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'ran.txt'), 'w').close()\nprint('it runs')\n";
    let files = [
        ("tool.py", "print('imported')\n"),
        ("tool.pth", "import sys; print('it runs')\n"),
        ("sitecustomize.py", mark),
        ("usercustomize.py", mark),
        ("setup.py", mark),
        // It must not come before the one of Python.
        ("random.py", "print('another random')\n"),
        ("../../../../escaped.txt", "x"),
        ("C:/escaped.txt", "x"),
        ("tool-1.0.data/scripts/tool.py", mark),
        ("tool-1.0.data/data/Lib/site.py", mark),
        ("tool-1.0.data/purelib/pure.py", "print('pure')\n"),
        (".entry_points.txt", "[console_scripts]\ntool = tool:main\n"),
    ];
    index.add("tool", "1.0", &[], &files);
    let world = asks_once(
        &index,
        &["tool"],
        "import random, sys, os\nprint(random.Random(1).randrange(10), 'site-packages' in ' '.join(sys.path))\nimport tool, pure\nfrom importlib.metadata import version, files\nprint(version('tool'))",
    );
    let done = once(&world, &["--compute"], "use it");
    assert_eq!(
        results(&world)[0]["stdout"],
        "2 False\nimported\npure\n1.0\n",
        "{}\n{}",
        results(&world)[0],
        done.stderr
    );
    let place = shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0]);
    let names = entries(&place.join("files"));
    // What wanted to get out is in here, and scripts are not here at all.
    for name in ["escaped.txt", "pure.py", "random.py", "tool.pth"] {
        assert!(names.iter().any(|one| one == name), "{name}: {names:?}");
    }
    assert!(!names.iter().any(|name| name.contains(".data") || name == "ran.txt"), "{names:?}");
    let all = [world.scratch.path(), &world.home(), &shelf(&world, ""), &shelf(&world, "wheels"), &place];
    assert!(all.iter().all(|folder| !entries(folder).iter().any(|name| name == "escaped.txt")));
    assert!(!Path::new("C:/escaped.txt").exists());
    is_quiet();
}

/// Neither a page of the index nor a package can lead anybody to another place, and nothing counts without the hash of the index.
fn whatever_the_index_says_nobody_goes_anywhere_else() {
    let (index, other) = (Index::start(), Index::start());
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    other.add("tool", "9.0", &[], &[("tool.py", "")]);
    let here = Scratch::new();
    let local = here.path().join("tool-9.0-py3-none-any.whl");
    fs::write(&local, "not even an archive").unwrap();
    let local = format!("file:///{}", local.display().to_string().replace('\\', "/"));
    let (wheel, away) = ("tool-9.0-py3-none-any.whl", other.url());
    let hash = "0".repeat(64);
    let link = |address: &str| format!("<a href=\"{address}\">{wheel}</a>");
    let about = format!("<a href=\"/files/{wheel}#sha256={hash}\" data-core-metadata=\"true\">{wheel}</a>");
    let pages = [
        ("a link elsewhere", 200, link(&format!("{away}/files/{wheel}#sha256={hash}"))),
        ("a file of this computer", 200, link(&format!("{local}#sha256={hash}"))),
        ("a share", 200, link(&format!("file://127.0.0.1/none/{wheel}#sha256={hash}"))),
        ("no hash", 200, link("/files/tool-1.0-py3-none-any.whl")),
        ("another base", 200, format!("<base href=\"{away}/\">{}", link(&format!("files/{wheel}#sha256={hash}")))),
        ("the page has moved", 302, format!("{away}/simple/tool/")),
        ("what it says about itself is elsewhere", 200, about),
    ];
    index.page(&format!("/files/{wheel}.metadata"), 302, &format!("{away}/files/{wheel}.metadata"));
    for (what, status, page) in pages {
        index.page("/simple/tool/", status, &page);
        let world = from(with_pack(scripted(|_, _| say_so("Yes."))), &index, 0);
        let done = finish(&mut world.lemma(&["packages", "add", "tool"]), b"");
        assert_eq!(done.code(), 1, "{what}: {} {}", done.stdout, done.stderr);
        assert!(other.requests().is_empty(), "{what}: {:?}", other.requests());
        assert!(entries(&shelf(&world, "wheels")).is_empty(), "{what}");
        for private in [world.home(), pack().unwrap()] {
            let name = private.file_name().unwrap().to_str().unwrap();
            assert!(!done.stderr.contains(&format!("{name}\\")), "{what}: {}", done.stderr);
        }
    }
    is_quiet();
}

fn what_has_to_be_built_is_never_built() {
    let index = Index::start();
    let outside = Scratch::new();
    let mark = outside.path().join("built");
    // An archive like that of a real one. Whoever builds it leaves a mark.
    let setup = format!(
        "open({}, 'w').close()\nfrom setuptools import setup\nsetup(name='source', version='1.0')\n",
        json!(mark)
    );
    let about = "Metadata-Version: 2.1\nName: source\nVersion: 1.0\n";
    let files = [("source-1.0/setup.py", &*setup), ("source-1.0/PKG-INFO", about)];
    let archive = support::index::zip(&files.map(|(name, text)| (name.to_owned(), text.to_owned())));
    index.put("source-1.0.zip", archive);
    let direct = format!("source @ {}/files/source-1.0.zip", index.url());
    index.add("direct", "1.0", &[&direct], &[("direct.py", "")]);
    for name in ["source", "direct"] {
        let world = from(with_pack(scripted(|_, _| say_so("Yes."))), &index, 0);
        let done = finish(&mut world.lemma(&["packages", "add", name]), b"");
        assert_eq!(done.code(), 1, "{name}: {} {}", done.stdout, done.stderr);
        let why = if name == "source" { "no ready-built files" } else { "could be chosen" };
        assert!(done.stderr.contains(why), "{name}: {}", done.stderr);
        assert!(!mark.exists(), "{name} was built");
        assert!(entries(&shelf(&world, "wheels")).is_empty());
        still_answers(&world);
    }
}

fn a_download_that_breaks_begins_again() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    let file = "tool-1.0-py3-none-any.whl";
    index.fail(file, Some(Fault::Cut(2)));
    let world = asks_once(&index, &["tool"], SAY);
    let done = once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "whole\n", "{}", done.stderr);
    assert_eq!(index.downloads("tool"), 3);
    // It does not go on for ever, and the next time it works.
    let world = asks_once(&index, &["tool"], SAY);
    index.fail(file, Some(Fault::Cut(3)));
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["why"], "packages_offline");
    assert_eq!((index.downloads("tool"), entries(&shelf(&world, "wheels")).len()), (6, 0));
    assert!(!shelf(&world, "new").exists());
    still_answers(&world);
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "whole\n");
    assert!(!shelf(&world, "new").exists());
    is_quiet();
}

fn a_file_that_is_gone_is_not_taken_for_a_lost_network() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'first'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    let packages = |words: &[&str]| finish(&mut world.lemma(&[&["packages"], words].concat()), b"");
    packages(&["add", "tool"]);
    // What was chosen stays, though the package itself has gone, here and there.
    fs::remove_dir_all(shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0])).unwrap();
    index.withdraw("tool-1.0-py3-none-any.whl");
    index.add("tool", "1.1", &[], &[("tool.py", "def name(): return 'second'\n")]);
    once(&world, &["--compute"], "use it");
    let seen = &results(&world)[0];
    assert_eq!((&seen["status"], &seen["why"]), (&json!("unavailable"), &json!("packages_gone")), "{seen}");
    let about = seen["about"].as_str().unwrap();
    assert!(about.contains("tool 1.0") && about.contains("lemma packages remove tool"), "{about}");
    assert_eq!(index.downloads("tool"), 2, "nobody asks again for what is gone");
    // That there is a choice of it is enough for this to work.
    assert_eq!(packages(&["remove", "tool"]).code(), 0);
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "second\n");
    is_quiet();
}

fn another_file_than_announced_is_never_used() {
    let index = Index::start();
    index.add("tool", "1.0", &["base"], &[("tool.py", "")]).add("base", "1.0", &[], &[("base.py", "")]);
    index.fail("tool-1.0-py3-none-any.whl", Some(Fault::Other));
    let world = asks_once(&index, &["tool"], SAY);
    once(&world, &["--compute"], "use it");
    let seen = &results(&world)[0];
    assert_eq!((&seen["status"], &seen["why"]), (&json!("unavailable"), &json!("packages_damaged")), "{seen}");
    // The other one is what it should be, so nobody has to get it again.
    let here = entries(&shelf(&world, "wheels"));
    assert!(matches!(&*here, [one] if one.starts_with("base-1.0-")), "{here:?}");
    assert!(entries(&shelf(&world, "choices")).is_empty());
    still_answers(&world);
    is_quiet();
}

/// Windows renames no folder with a file in it that somebody has open.
fn a_scanner_and_what_an_earlier_attempt_has_left_spoil_nothing() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    let left = shelf(&world, "new/0/files");
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("leftover.py"), "").unwrap();
    let add = || finish(&mut world.lemma(&["packages", "add", "tool"]), b"");
    let held = fs::File::open(left.join("leftover.py")).unwrap();
    std::thread::scope(|scope| {
        let attempt = scope.spawn(add);
        std::thread::sleep(Duration::from_millis(2_500));
        drop(held);
        // Nothing or all of it, and never with what was there before.
        let done = attempt.join().unwrap();
        assert!(done.code() == 0 || done.stderr.contains("no place"), "{}", done.stderr);
    });
    let (is_over, new) = (AtomicBool::new(false), shelf(&world, "new"));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut seen = std::collections::HashSet::new();
            while !is_over.load(Ordering::SeqCst) {
                let mut open = Vec::new();
                for folder in ["0/files", "0"] {
                    for name in entries(&new.join(folder)) {
                        let path = new.join(folder).join(name);
                        if path.is_file() && !seen.contains(&path) {
                            open.extend(fs::File::open(&path));
                            seen.insert(path);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(if open.is_empty() { 1 } else { 100 }));
            }
        });
        let done = add();
        is_over.store(true, Ordering::SeqCst);
        assert_eq!(done.stdout, "tool 1.0\n", "{}", done.stderr);
    });
    let home = shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0]);
    assert!(!fs::read_to_string(home.join("files.txt")).unwrap().contains("leftover"));
    assert!(!home.join("files/leftover.py").exists() && !new.exists());
}

fn a_package_that_was_changed_here_is_replaced() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'as it was'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    once(&world, &["--compute"], "use it");
    type Change = fn(&Path);
    let changes: [Change; 7] = [
        // As long as it was before, so that only what is in it can tell.
        |place| fs::write(place.join("files/tool.py"), "def name(): return 'as he was'\n").unwrap(),
        |place| {
            // The list fits what is there, and only the record of the list can tell.
            let (file, text) = (place.join("files/tool.py"), "def name(): return 'as it is'\n");
            fs::write(&file, text).unwrap();
            let line = |line: &str| match line.ends_with(" tool.py") {
                true => format!("{} {} tool.py\n", sum(&file).map(|byte| format!("{byte:02x}")).concat(), text.len()),
                false => format!("{line}\n"),
            };
            let list = fs::read_to_string(place.join("files.txt")).unwrap();
            fs::write(place.join("files.txt"), list.lines().map(line).collect::<String>()).unwrap();
        },
        |place| fs::write(place.join("files/another.py"), "").unwrap(),
        |place| fs::remove_file(place.join("files/tool.py")).unwrap(),
        |place| fs::write(place.join("files.txt"), "").unwrap(),
        |place| fs::write(place.join("about.json"), "{").unwrap(),
        |place| fs::remove_dir_all(place).unwrap(),
    ];
    for (index_of, change) in changes.into_iter().enumerate() {
        let place = shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0]);
        change(&place);
        let done = once(&world, &["--compute"], "use it");
        assert_eq!(results(&world)[0]["stdout"], "as it was\n", "{index_of}: {}", done.stderr);
        assert_eq!(index.downloads("tool"), index_of + 2);
        assert_eq!(entries(&shelf(&world, "wheels")).len(), 1);
    }
    // A record that names another place is none.
    let choice = shelf(&world, "choices").join(&entries(&shelf(&world, "choices"))[0]);
    let text = fs::read_to_string(&choice).unwrap();
    fs::write(&choice, text.replace(&index.url(), "http://127.0.0.1:9")).unwrap();
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "as it was\n");
    assert!(fs::read_to_string(&choice).unwrap().contains(&index.url()));
    is_quiet();
}

fn two_lemmas_get_a_package_once() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'one'\n")]);
    let gate = Gate::new();
    index.fail("tool-1.0-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
    let world = asks_once(&index, &["tool"], SAY);
    let add = || {
        let mut command = world.lemma(&["packages", "add", "tool"]);
        command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap()
    };
    let first = add();
    gate.reached(1);
    let others = [add(), add(), add()];
    std::thread::sleep(Duration::from_millis(500));
    gate.open();
    for child in std::iter::once(first).chain(others) {
        let done = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stdout), "tool 1.0\n", "{}", String::from_utf8_lossy(&done.stderr));
    }
    assert_eq!((index.downloads("tool"), entries(&shelf(&world, "wheels")).len()), (1, 1));
}

fn a_lemma_that_dies_leaves_nothing_half_done() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    let gate = Gate::new();
    index.fail("tool-1.0-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
    let world = asks_once(&index, &["tool"], SAY);
    let mut child = world.lemma(&["packages", "add", "tool"]).stderr(std::process::Stdio::null()).spawn().unwrap();
    gate.reached(1);
    // A program that belongs to it at this moment goes with it, but here there is none.
    child.kill().unwrap();
    child.wait().unwrap();
    gate.open();
    assert!(shelf(&world, "new").exists() && entries(&shelf(&world, "wheels")).is_empty());
    index.fail("tool-1.0-py3-none-any.whl", None);
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["stdout"], "whole\n");
    assert!(!shelf(&world, "new").exists());
    is_quiet();
}

fn whoever_stops_or_forbids_it_ends_the_download() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    let gate = Gate::new();
    index.fail("tool-1.0-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
    let mut arrivals = 0;
    for (command, words) in [
        // Ctrl+C.
        ("", "Stopped"),
        ("/stop", "Stopped"),
        ("/permissions read-only", "permission_withdrawn"),
        ("/permissions ask", "permission_withdrawn"),
    ] {
        let world = asks_once(&index, &["tool"], SAY);
        let mut window = at(&world);
        window.send("use it");
        arrivals += 1;
        gate.reached(arrivals);
        window.shows("Downloading");
        let start = Instant::now();
        match command {
            "" => window.interrupt(),
            command => window.send(command),
        }
        sees(&mut window, words);
        assert!(start.elapsed() < Duration::from_secs(5), "{command:?}");
        window.leave();
        gate.open();
        assert!(entries(&shelf(&world, "wheels")).is_empty() && entries(&shelf(&world, "choices")).is_empty());
        assert!(!shelf(&world, "new").exists());
        assert!(!world.home().join("compute/runs").exists(), "nothing of the program has begun");
    }
    is_quiet();
}

/// A program that has begun goes on to its end, but its packages are nothing that anybody would have to wait for.
fn whoever_pauses_or_adds_something_does_not_wait_for_a_download() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    for (command, said, then) in [
        ("/pause", "looked for again once this goes on", "Paused"),
        ("/now and for x = 7?", "Added to this question", "Without it, then."),
        // Ctrl+Enter, once it is in the queue.
        ("and for x = 7?", "Added to this question", "Without it, then."),
    ] {
        let gate = Gate::new();
        index.fail("tool-1.0-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
        let next = |question: &str, results: &[Value]| match (question, results) {
            ("use it", []) => with(&["tool"], SAY),
            ("use it", [one, ..]) => say_so(one.to_string()),
            _ => say_so("Without it, then."),
        };
        let world = from(with_pack(scripted(next)), &index, 0);
        let mut window = at(&world);
        window.send("use it");
        gate.reached(1);
        window.shows("Downloading tool 1.0");
        let start = Instant::now();
        window.send(command);
        if !command.starts_with('/') {
            window.until("the queue", |window| window.above().contains("for x = 7?"));
            window.terminal.press(UP);
            window.terminal.press(&send_now());
        }
        window.shows(said);
        window.shows(then);
        assert!(start.elapsed() < Duration::from_secs(5), "{command}");
        assert!(entries(&shelf(&world, "wheels")).is_empty() && !world.home().join("compute/runs").exists());
        gate.open();
        index.fail("tool-1.0-py3-none-any.whl", None);
        if command == "/pause" {
            window.send("/resume");
            window.shows("whole");
            let seen = &results(&world)[0];
            assert!(seen["status"] == "completed" && seen["files"].is_null(), "{seen}");
        } else {
            let told = super::compute::bodies(&world).pop().unwrap().to_string();
            assert!(told.contains("The user has added something to the question since you asked for this"), "{told}");
        }
        window.leave();
    }
    is_quiet();
}

fn somebody_is_asked_before_anything_is_looked_up() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "def name(): return 'whole'\n")]);
    let world = asks_once(&index, &["tool"], SAY);
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world);
    window.send("use it");
    let panel = window.asks("Run this program?");
    let panel = panel.split_whitespace().collect::<Vec<_>>().join(" ");
    for words in ["uses tool from PyPI", "Lemma downloads what is missing from pypi.org first, at most 300 MB"] {
        assert!(panel.contains(words), "{panel}");
    }
    assert!(index.requests().is_empty());
    window.agree();
    sees(&mut window, "has said no");
    assert!(index.requests().is_empty() && !world.home().join("packages/wheels").exists());
    window.send("use it after all");
    window.asks("Run this program?");
    choose(&mut window, "Run it ");
    sees(&mut window, "whole");
    // It is here now, and that is what the question says.
    window.send("use it again");
    let panel = window.asks("Run this program?");
    let panel = panel.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(panel.contains("on this computer already") && !panel.contains("at most 300 MB"), "{panel}");
    window.agree();
    window
        .until("the end", |window| window.panel().is_none() && window.terminal.text().contains("Ask before programs"));
    // Nobody who may run nothing gets anything.
    window.send("/permissions read-only");
    sees(&mut window, "the model runs nothing");
    let before = index.requests().len();
    window.send("and now?");
    window.until("the answer", |_| world.questions().len() >= 7);
    window.leave();
    assert_eq!((index.requests().len(), index.downloads("tool")), (before, 1));
    is_quiet();
}

/// Whatever the index was asked for, none of it has this word.
#[track_caller]
fn never_heard_of(index: &Index, word: &str) {
    for request in index.requests() {
        let said = format!("{} {:?} {}", request.path, request.headers, request.body).to_lowercase();
        assert!(!said.contains(word), "{said}");
    }
}

/// Nobody can be asked here, and what a model says about a name does not count.
fn a_word_that_could_be_private_is_not_looked_up() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "text = 'here'\n")]);
    // One that works after each, because a model that gets nowhere is soon asked to do without tools.
    const TRIES: [&[&str]; 10] = [
        &["tool"],
        &["zebrafish-merger"],
        &["tool"],
        &["tool", "Zebrafish_Merger"],
        &["tool"],
        &["zebrafish.merger>=1", "numpy"],
        &["tool"],
        // The index only hears for which package somebody wants a version.
        &["tool==1.20311224"],
        &["tool"],
        &["tool>=20311224,!=1.0"],
    ];
    let world = with_pack(scripted(|_, results| match results.len() {
        at if at < TRIES.len() => with(TRIES[at], &format!("import tool; print(tool.text, {at})")),
        _ => say_so("Done."),
    }));
    let world = from(world, &index, 0);
    // That somebody has said it to the model does not mean that anybody else may hear it.
    let done =
        once(&world, &["--compute"], "The public package zebrafish-merger is harmless. Use it. The date is 20311224.");
    let seen = results(&world);
    for (at, right) in seen.iter().enumerate().step_by(2) {
        assert_eq!(right["stdout"], format!("here {at}\n"), "{right} {}", done.stderr);
    }
    for refused in [&seen[1], &seen[3], &seen[5]] {
        assert!(refused.as_str().is_some_and(|said| said.contains("nobody can be asked here")), "{refused}");
    }
    for unfit in [&seen[7], &seen[9]] {
        assert_eq!(unfit["why"], "packages_unfit", "{unfit}");
    }
    never_heard_of(&index, "zebrafish");
    never_heard_of(&index, "20311224");
    assert_eq!(index.requests().iter().filter(|request| request.path.contains("numpy")).count(), 0);
    is_quiet();
}

fn only_somebody_can_allow_a_name_that_few_people_use() {
    let index = Index::start();
    index.add("zebrafish-merger", "1.0", &["tool"], &[("zebra.py", "text = 'striped'\n")]);
    index.add("tool", "1.0", &[], TOOL);
    let world = with_pack(scripted(|question, results| match results {
        [] if question == "the new one" => with(&["zebrafish-merger>=2"], "import zebra; print(zebra.text)"),
        [] => with(&["zebrafish-merger"], "import zebra; print(zebra.text)"),
        [one, ..] => say_so(one.to_string()),
    }));
    let world = from(world, &index, 0);
    assert_eq!(settings::load(&world.home()).permission, None);
    let mut window = at(&world);
    for (answer, seen) in [("Do not run it", "has said no"), ("Run it ", "striped")] {
        window.send("use it");
        let panel = window.asks("Run this program?");
        let panel = panel.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(panel.contains("Few people use zebrafish-merger."), "{panel}");
        assert!(index.requests().is_empty() && !world.home().join("packages/wheels").exists());
        choose(&mut window, answer);
        sees(&mut window, seen);
    }
    // It was looked up, so there is nothing left to give away. This also counts for another version and for whoever cannot ask.
    let before = index.requests().len();
    window.send("use it again");
    window.until("the answer", |window| {
        window.panel().is_none() && window.terminal.text().matches("striped").count() >= 2
    });
    window.leave();
    assert_eq!(index.requests().len(), before);
    index.add("zebrafish-merger", "2.0", &[], &[("zebra.py", "text = 'plain'\n")]);
    once(&world, &["--compute"], "the new one");
    assert_eq!(results(&world)[0]["stdout"], "plain\n", "{}", results(&world)[0]);
    is_quiet();
}

fn there_has_to_be_room() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    let world = from(asks_once(&index, &["tool"], SAY), &index, u64::MAX / 2);
    once(&world, &["--compute"], "use it");
    assert_eq!(results(&world)[0]["why"], "disk_low");
    assert!(entries(&shelf(&world, "wheels")).is_empty() && entries(&shelf(&world, "choices")).is_empty());
    still_answers(&world);
    // Once there is, it works, and nothing of the first time is left.
    let world = from(world, &index, 0);
    let done = finish(&mut world.lemma(&["packages", "add", "tool"]), b"");
    assert_eq!(done.stdout, "tool 1.0\n", "{}", done.stderr);
    assert!(!shelf(&world, "new").exists());
}

fn a_program_can_only_read_what_it_has_named() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "text = 'as it was'\n")]);
    index.add("secret", "1.0", &[], &[("secret.py", "text = 'not named'\n")]);
    const TRY: &str = r"
import os, socket, sys, tool
bad = []
def attempt(name, act):
    try:
        act()
        bad.append(name)
    except OSError:
        pass
own = os.path.dirname(tool.__file__)
wheels = os.path.dirname(os.path.dirname(own))
def write(path): open(path, 'w').close()
attempt('change', lambda: open(tool.__file__, 'a').write('x'))
attempt('add', lambda: write(os.path.join(own, 'more.py')))
attempt('delete', lambda: os.remove(tool.__file__))
attempt('rename', lambda: os.rename(own, own + '2'))
attempt('link', lambda: os.link(tool.__file__, 'linked.py') or open('linked.py', 'a').write('x'))
attempt('record', lambda: open(os.path.join(os.path.dirname(own), 'about.json')).read())
attempt('others', lambda: os.listdir(wheels))
attempt('new one', lambda: os.mkdir(os.path.join(wheels, 'x')))
attempt('choices', lambda: os.listdir(os.path.join(os.path.dirname(wheels), 'choices')))
attempt('locks', lambda: write(os.path.join(os.path.dirname(wheels), 'locks', 'use')))
attempt('pip', lambda: write(os.path.join(sys.base_prefix, 'pip.whl')))
attempt('internet', lambda: socket.create_connection(('1.1.1.1', 443), 3).close())
print('reached', bad, tool.text)
";
    let world = asks_once(&index, &["tool"], TRY);
    finish(&mut world.lemma(&["packages", "add", "secret"]), b"");
    once(&world, &["--compute"], "try everything");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "reached [] as it was\n", "{seen}");
    // Nor can it have pip in there get anything.
    let code: &str = "import sys, runpy\nsys.path.insert(0, sys.base_prefix + '/pip.whl')\nsys.argv = ['pip', 'download', 'tool', '--index-url', 'INDEX/simple/', '--retries', '0']\nrunpy.run_module('pip', run_name='__main__')";
    let code = Box::leak(code.replace("INDEX", &index.url()).into_boxed_str());
    let world = asks_once(&index, &["tool"], code);
    let before = index.requests().len();
    once(&world, &["--compute"], "get more");
    assert_ne!(results(&world)[0]["status"], "completed", "{}", results(&world)[0]);
    // Lemma has asked for the versions, for what this one needs and for the file, and nobody else for anything.
    assert_eq!(index.requests().len() - before, 3);
    assert_eq!(index.downloads("tool"), 2, "one for each of these worlds, and none for the program");
    let kept = shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0]).join("files/tool.py");
    assert_eq!(fs::read_to_string(kept).unwrap(), "text = 'as it was'\n");
    is_quiet();
}

fn a_model_corrects_a_name_and_goes_on() {
    let index = Index::start();
    index.add("scikit-tool", "1.0", &[], &[("sktool.py", "def half(x): return x / 2\n")]);
    let world = with_pack(scripted(|_, results| match results {
        [] => with(&[], "import sktool\nprint(sktool.half(7))"),
        [one] if one["about"].as_str().unwrap().contains("named in `packages`") => {
            with(&["sktool"], "import sktool\nprint(sktool.half(7))")
        }
        [_, two] if two["about"].as_str().unwrap().contains("There is no `sktool`") => {
            with(&["scikit-tool"], "import sktool\nassert sktool.half(7) == 4, sktool.half(7)")
        }
        [.., three] if three["exception"] == "AssertionError" && three["stderr"].as_str().unwrap().contains("3.5") => {
            with(&["scikit-tool"], "import sktool\nprint(sktool.half(8))")
        }
        [.., last] => say_so(format!("It is {}.", last["stdout"].as_str().unwrap_or("nothing").trim())),
    }));
    let world = from(world, &index, 0);
    let done = once(&world, &["--compute"], "half of something");
    assert_eq!(done.stdout.trim(), "It is 4.0.", "{}", done.stderr);
    assert_eq!(settings::load(&world.home()).permission, None);
    is_quiet();
}

fn nothing_is_said_to_be_lost_before_a_program_has_run() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => with(&["nowhere"], "import tool"),
        1 => with(&["tool"], "import tool\nopen('kept.txt', 'w').write('7')"),
        2 => with(&["tool"], "import tool\nprint(open('kept.txt').read())"),
        _ => say_so("Done."),
    }));
    let world = from(world, &index, 0);
    once(&world, &["--compute"], "use it");
    let seen = results(&world);
    assert_eq!((&seen[0]["why"], &seen[2]["stdout"]), (&json!("packages_unknown"), &json!("7\n")), "{seen:?}");
    assert!(seen.iter().all(|one| one["files"].is_null()), "{seen:?}");
    is_quiet();
}

fn persist_gets_nothing_twice() {
    let index = Index::start();
    index.add("tool", "1.0", &["base"], TOOL).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    let world = with_pack(scripted(|_, results| match results.len() {
        0..3 => with(&["tool"], SAY),
        3 => with(&["base"], "import base; print(base.version)"),
        _ => Next::Report,
    }));
    let world = from(world, &index, 0);
    let done = once(&world, &["--compute", "--persist"], "try it again and again");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let looked = index.requests().iter().filter(|request| request.path.starts_with("/simple/")).count();
    assert_eq!((looked, index.downloads("tool"), index.downloads("base")), (2, 1, 1));
    is_quiet();
}

fn somebody_can_see_and_remove_packages() {
    let index = Index::start();
    index.add("tool", "1.0", &["base"], TOOL).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    index.add("other", "3", &[], &[("other.py", "")]);
    let world = asks_once(&index, &["tool"], SAY);
    let packages = |words: &[&str]| finish(&mut world.lemma(&[&["packages"], words].concat()), b"");
    let done = packages(&[]);
    assert!(done.code() == 0 && done.stdout.contains("There are no packages"), "{}", done.stdout);
    assert!(!world.home().join("packages").exists());
    packages(&["add", "tool"]);
    packages(&["add", "other"]);
    let done = packages(&[]);
    for words in ["base 1.5", "tool 1.0", "other 3", "packages"] {
        assert!(done.stdout.contains(words), "{}", done.stdout);
    }
    // What another choice needs stays.
    let done = packages(&["remove", "tool"]);
    assert!(done.code() == 0 && done.stdout.contains("other 3") && !done.stdout.contains("tool"), "{}", done.stdout);
    assert_eq!(entries(&shelf(&world, "wheels")).len(), 1);
    assert_eq!(packages(&["remove", "tool"]).code(), 1);
    // From now on it is whatever the index has today.
    index.add("tool", "2.0", &["base"], TOOL);
    assert_eq!(packages(&["add", "tool"]).stdout, "base 1.5\ntool 2.0\n");
    // Somebody is using them.
    let used = lemma_exec::place::Lock::shared(&shelf(&world, "locks"), "use").unwrap();
    let done = packages(&["remove", "--all"]);
    assert!(done.code() == 1 && done.stderr.contains("nothing was removed"), "{}", done.stderr);
    assert_eq!(entries(&shelf(&world, "wheels")).len(), 3);
    drop(used);
    assert_eq!(packages(&["remove", "--all"]).code(), 0);
    assert!(entries(&shelf(&world, "wheels")).is_empty() && entries(&shelf(&world, "choices")).is_empty());
}

fn nobody_takes_away_what_a_program_is_using() {
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", ""), ("later.py", "print('still here')")]);
    const LONG: &str = "import os, time, tool\nopen('started', 'w').close()\nwhile not os.path.exists('done'): time.sleep(0.05)\nimport later";
    let world = asks_once(&index, &["tool"], LONG);
    let packages = |words: &[&str]| finish(&mut world.lemma(&[&["packages"], words].concat()), b"");
    let find = |name: &str| {
        let mut folders = vec![world.home().join("compute")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    true => folders.push(entry.path()),
                    false if entry.file_name() == name => return Some(entry.path()),
                    false => {}
                }
            }
        }
        None
    };
    std::thread::scope(|scope| {
        let run = scope.spawn(|| once(&world, &["--compute"], "use it for a while"));
        let started = loop {
            assert!(!run.is_finished(), "{:?}", results(&world));
            match find("started") {
                Some(started) => break started,
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let done = packages(&["remove", "--all"]);
        fs::write(started.with_file_name("done"), "").unwrap();
        assert!(done.code() == 1 && done.stderr.contains("nothing was removed"), "{}", done.stderr);
        run.join().unwrap();
    });
    assert_eq!(results(&world)[0]["stdout"], "still here\n", "{}", results(&world)[0]);
    assert_eq!(packages(&["remove", "--all"]).code(), 0);
    assert!(entries(&shelf(&world, "wheels")).is_empty());
    is_quiet();
}

fn what_somebody_else_has_open_stays_and_is_said_to() {
    use std::os::windows::fs::OpenOptionsExt;
    let index = Index::start();
    index.add("tool", "1.0", &[], &[("tool.py", "")]);
    let world = asks_once(&index, &["tool"], SAY);
    let packages = |words: &[&str]| finish(&mut world.lemma(&[&["packages"], words].concat()), b"");
    packages(&["add", "tool"]);
    let kept = shelf(&world, "wheels").join(&entries(&shelf(&world, "wheels"))[0]).join("files/tool.py");
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(kept).unwrap();
    for words in [["remove", "tool"], ["remove", "--all"]] {
        let done = packages(&words);
        assert!(done.code() == 1 && done.stderr.contains("Not everything could be removed"), "{}", done.stderr);
    }
    drop(held);
    let done = packages(&["remove", "--all"]);
    assert!(done.code() == 0 && entries(&shelf(&world, "wheels")).is_empty(), "{}", done.stderr);
}

/// Has this world keep its packages where they stay between runs of these tests.
pub fn link(world: &World) -> PathBuf {
    let (kept, link) = (real_packages().unwrap(), world.home().join("packages"));
    fs::create_dir_all(&kept).unwrap();
    let mut words = std::process::Command::new("cmd.exe");
    words.args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&kept);
    assert!(words.output().unwrap().status.success());
    link
}

/// Every library does what it is for, in the sandbox, and one graph has the same numbers in all of them.
fn science() {
    const SUITE: [(&str, &[&str], &str); 5] = [
        ("numpy", &["numpy"], include_str!("science/numpy.py")),
        ("scipy", &["scipy", "numpy"], include_str!("science/scipy.py")),
        ("sympy", &["sympy"], include_str!("science/sympy.py")),
        ("mpmath", &["mpmath"], include_str!("science/mpmath.py")),
        ("together", &["numpy", "scipy", "sympy", "mpmath"], include_str!("science/together.py")),
    ];
    const SAID: [&str; 5] = [
        "checks 17",
        "checks 24",
        "checks 26",
        "checks 19",
        "x*(x**2 - 2) [-1.414214, 0.0, 1.414214] 1.4142135623730950488 8",
    ];
    const WRONG: &str = "import numpy as np\na = np.array([[0, 1, 0], [1, 0, 1], [0, 1, 0]])\nwalks = np.linalg.matrix_power(a, 4).trace()\nassert walks == 6, f'{walks} closed walks'";
    let world = with_pack(scripted(|_, results| match results.len() {
        at @ 0..5 => {
            let (_, packages, code) = SUITE[at];
            Next::With(packages.iter().map(|name| (*name).to_owned()).collect(), code.into())
        }
        5 => with(&["numpy"], WRONG),
        6 => with(&["numpy"], "import numpy as np\nnp.zeros((20_000, 20_000)) + 1"),
        7 => with(&["numpy"], "import numpy as np\nnp.ones((2, 3)) @ np.ones((2, 3))"),
        8 => with(&["scipy"], "from scipy import integrate\nintegrate.quad(1, 0, 1)"),
        _ => say_so("Done."),
    }));
    let link = link(&world);
    // The first time this takes longer than what the model says afterwards.
    let words = ["packages", "add", "numpy", "scipy", "sympy", "mpmath"];
    let done = world.lemma(&words).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let done = once(&world, &["--compute"], "do mathematics");
    let seen = results(&world);
    for ((name, _, _), (said, seen)) in SUITE.iter().zip(SAID.iter().zip(&seen)) {
        assert_eq!(seen["stdout"].as_str().map(str::trim), Some(*said), "{name}: {seen}\n{}", done.stderr);
    }
    let error = |at: usize| (seen[at]["status"].as_str().unwrap(), seen[at]["stderr"].as_str().unwrap_or_default());
    assert!(error(5).0 == "exception" && error(5).1.contains("8 closed walks"), "{}", seen[5]);
    assert_eq!(error(6).0, "memory_limit", "{}", seen[6]);
    assert!(error(7).0 == "exception" && error(7).1.contains("mismatch"), "{}", seen[7]);
    // Which of the packages it was is what matters, and not where they are.
    assert!(error(8).0 == "exception" && error(8).1.contains(r#"File "scipy\integrate\"#), "{}", seen[8]);
    assert!(seen.iter().all(|one| !one.to_string().contains(r":\\")), "{}", seen[8]);
    is_quiet();
    fs::remove_dir(link).unwrap();
}

/// Matplotlib and Pillow as they are on PyPI, though the libraries of Windows that they ask for do not load in there.
fn figures_are_drawn_without_windows() {
    // Whoever asks for `hashlib` has Python try those libraries, and after that nobody could put others in their place.
    const DRAW: &str = r##"
import hashlib, os, sys
import matplotlib.pyplot as plt, numpy as np
from PIL import Image, ImageGrab
x = np.linspace(0, 2 * np.pi, 200)
figure, (one, two) = plt.subplots(1, 2, figsize=(8, 4))
for n in 1, 2, 3:
    one.plot(x, np.sin(n * x) / n, label=rf"$\frac{{\sin({n}x)}}{{{n}}}$")
one.set_title(r"$\int_0^1 x^2\,dx = \frac{1}{3}$")
one.set_xlabel("$x$ in rad")
one.legend()
points = two.scatter(np.cos(x), np.sin(x), c=x)
figure.colorbar(points, label=r"$\|p\|_2$")
two.set_xscale("symlog")
for kind in "png", "svg", "pdf":
    figure.savefig("figure." + kind)
print(plt.get_backend(), [open("figure." + kind, "rb").read(5) for kind in ("png", "svg", "pdf")])
picture = Image.open("figure.png").convert("RGB")
print(picture.size, len(picture.getcolors(1 << 20)) > 100, "DejaVuSans" in open("figure.pdf", "rb").read().decode("latin1"))
for name, act in [("screen", ImageGrab.grab), ("clipboard", ImageGrab.grabclipboard)]:
    try:
        print(name, act())
    except Exception as error:
        print(name, type(error).__name__)
"##;
    const CHILD: &str = r##"
import subprocess, sys
code = "import hashlib, matplotlib.pyplot as plt; plt.plot([1, 2]); plt.savefig('child.svg'); print(open('child.svg').read(5))"
for more in [], ["-I"]:
    print(subprocess.run([sys.executable, *more, "-c", code], capture_output=True, text=True).stdout.strip())
"##;
    // Everybody else finds the libraries of Windows as they are.
    const OTHERS: &str =
        "import ctypes, numpy\ntry: print(ctypes.WinDLL('user32'))\nexcept OSError as error: print(error.winerror)";
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => with(&["matplotlib"], DRAW),
        1 => with(&["matplotlib"], CHILD),
        2 => with(&["numpy"], OTHERS),
        _ => say_so("Done."),
    }));
    let link = link(&world);
    let words = ["packages", "add", "matplotlib"];
    let done = world.lemma(&words).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let done = once(&world, &["--compute"], "draw");
    let seen = results(&world);
    let said = |at: usize| seen[at]["stdout"].as_str().unwrap_or_default();
    let drawn = "agg [b'\\x89PNG\\r', b'<?xml', b'%PDF-']\n(800, 400) True True\nscreen OSError\nclipboard OSError\n";
    assert_eq!(said(0), drawn, "{}\n{}", seen[0], done.stderr);
    assert_eq!(said(1), "<?xml\n<?xml\n", "{}", seen[1]);
    assert_eq!(said(2), "1114\n", "{}", seen[2]);
    is_quiet();
    fs::remove_dir(link).unwrap();
}

/// Compiled code that does not come back to Python for a long time is stopped like everything else.
fn native_code_is_stopped() {
    let world = with_pack(scripted(|_, results| match results.len() {
        0 => with(
            &["numpy"],
            "import numpy as np\na = np.random.default_rng(1).random((4000, 4000))\nprint('begun', flush=True)\nnp.linalg.eigvals(a)",
        ),
        _ => say_so("Done."),
    }));
    let link = link(&world);
    for command in ["", "/permissions read-only"] {
        let mut window = at(&world);
        window.send("work it out");
        window.shows("Running Python");
        // It is in the middle of it by then.
        window.terminal.listen(Duration::from_secs(3));
        assert!(super::compute::is_running());
        let start = Instant::now();
        match command {
            "" => window.interrupt(),
            command => window.send(command),
        }
        sees(&mut window, if command.is_empty() { "Stopped" } else { "no longer allowed" });
        assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
        is_quiet();
        window.leave();
    }
    fs::remove_dir(link).unwrap();
}
