//! What a program of a host needs and what is not on this computer: who is asked about it, what that is, and that nothing else
//! comes. The index is on this computer, see `packages.rs`, and whatever gets there is counted.

use super::compute::{is_quiet, pack, with_pack};
use super::desktop::{MORE, able, again, desk, done, ends, nothing, result};
use super::helpers::{self, Say as Reply_, Who, delegate, say, wait};
use super::workspace::{Desk, Say, Seen, Step, calls, says};
use super::*;
use crate::support::index::{Fault, Index};
use crate::support::server::Gate;

pub const REAL: &[(&str, fn())] = tests![
    somebody_sees_what_is_missing_before_anybody_else_hears_of_it,
    a_no_counts_for_the_whole_question,
    what_turns_out_to_be_more_is_asked_about_again,
    whoever_sees_each_program_sees_what_it_needs_before,
    what_everybody_uses_comes_by_itself_and_nothing_else_does,
    whoever_takes_it_back_ends_the_download_and_keeps_what_was_there,
    what_was_changed_here_does_not_come_back_without_a_word,
    a_compiler_and_libraries_are_asked_about_as_well,
    whoever_has_not_asked_for_plans_notices_nothing,
    a_desktop_shows_its_tools_without_knowing_them,
    without_a_network_or_room_everything_stays_as_it_was,
    two_sessions_get_the_same_package_once,
    whoever_helps_asks_for_the_question_and_hears_the_same_no,
];

fn with_plans() -> Vec<&'static str> {
    MORE.into_iter().chain(["acquisition"]).collect()
}

fn terms(permission: &str, acquire: &str) -> Value {
    json!({"prompt": "Use it.", "computation": {"permission": permission, "acquire": acquire}})
}

const SAY: &str = "import tool\nprint(tool.name())";

fn with_packages(packages: &[&str], code: &str) -> Say {
    calls("run_python", json!({"code": code, "packages": packages, "inputs": [], "outputs": [], "seconds": 60}))
}

fn uses_the_tool(_: &Seen) -> Say {
    with_packages(&["tool"], SAY)
}

fn has_run(seen: &Seen) -> Say {
    let last: Value = serde_json::from_str(&seen.last()).unwrap_or_else(|_| panic!("{}", seen.last()));
    assert_eq!(last["stdout"], "tool on 1.5\n", "{last}");
    says("It is there.")
}

/// An index with one package that needs another one. Everybody knows both names.
fn index() -> Index {
    let index = Index::start();
    let tool = [("tool.py", "import base\ndef name(): return 'tool on ' + base.version\n")];
    index.add("tool", "1.0", &["base>=1"], &tool).add("base", "1.5", &[], &[("base.py", "version = '1.5'\n")]);
    index
}

/// The next thing that somebody has to decide about, once the question waits for that.
fn asked(desk: &mut Desk, run: &str) -> Value {
    let asked = desk.until("approval_required");
    assert_eq!(asked["run"], *run);
    assert_eq!(ends(desk, run)["code"], "approval_required");
    asked
}

fn decide(desk: &mut Desk, op: &str, run: &str, asked: &Value) {
    let done = desk.call(json!({"op": op, "run": run, "approval": asked["approval"]}));
    assert_eq!(done["state"], "active", "{done}");
}

fn names(asked: &Value) -> Vec<&str> {
    asked["plan"]["components"].as_array().unwrap().iter().map(|one| one["name"].as_str().unwrap()).collect()
}

/// How many of these files have come from the index.
fn come(index: &Index) -> usize {
    ["tool", "base", "stranger", "sympy", "mpmath"].iter().map(|name| index.downloads(name)).sum()
}

fn steps(desk: &Desk, run: &str) -> Vec<String> {
    let steps = desk.log.iter().filter(|event| event["event"] == "progress" && event["run"] == *run);
    steps.filter_map(|event| event["step"].as_str().map(str::to_owned)).collect()
}

fn somebody_sees_what_is_missing_before_anybody_else_hears_of_it() {
    let index = index();
    let world = packages::from(able(&[uses_the_tool, has_run, uses_the_tool, has_run]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "ask"));
    let asked = asked(&mut desk, &run);
    assert_eq!((&asked["kind"], &asked["who"]), (&json!("acquisition"), &json!("model")), "{asked}");
    assert_eq!(asked["purpose"], json!({"language": "Python"}));
    let one = json!({"kind": "package", "name": "tool", "version": null, "from": "pypi.org", "familiar": true});
    assert_eq!(asked["plan"]["components"], json!([one]));
    assert!(asked["plan"]["download_bytes"].is_null() && asked["plan"]["most_download"].as_u64().unwrap() > 0);
    assert_eq!(asked["operations"][0]["arguments"]["packages"], json!(["tool"]));
    assert!(asked.get("limits").is_none() && asked.get("notes").is_none(), "this is about no program: {asked}");
    assert_eq!(index.requests().len(), 0, "somebody has heard of it before anybody has agreed");
    decide(&mut desk, "approve", &run, &asked);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    let steps = steps(&desk, &run);
    assert!(steps.contains(&"downloading".into()) && steps.iter().filter(|step| *step == "running").count() == 1);
    assert_eq!(come(&index), 2);
    // What is here needs nobody's word.
    let before = index.requests().len();
    let run = desk.start(terms("auto", "ask"));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.requests().len(), before);
    desk.close();
    is_quiet();
}

fn a_no_counts_for_the_whole_question() {
    fn is_refused(seen: &Seen) -> Say {
        assert!(seen.last().contains("has said no to getting it"), "{}", seen.last());
        // It does not get it by asking in other words.
        with_packages(&["tool"], "import tool\nprint(2)")
    }
    fn goes_on(seen: &Seen) -> Say {
        assert!(seen.last().contains("has said no to getting it"), "{}", seen.last());
        says("Then without it.")
    }
    let index = index();
    let world = packages::from(able(&[uses_the_tool, is_refused, goes_on, uses_the_tool, goes_on]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "ask"));
    let first = asked(&mut desk, &run);
    decide(&mut desk, "reject", &run, &first);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered", "somebody was asked twice");
    // Another question is another matter.
    let run = desk.start(terms("auto", "ask"));
    let second = asked(&mut desk, &run);
    decide(&mut desk, "reject", &run, &second);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.requests().len(), 0);
    desk.close();
    is_quiet();
}

/// It needs something that nobody knows, or it is larger than it usually is.
fn what_turns_out_to_be_more_is_asked_about_again() {
    fn is_refused(seen: &Seen) -> Say {
        assert!(seen.last().contains("has said no to getting it"), "{}", seen.last());
        with_packages(&["tool"], "import tool\nprint(2)")
    }
    fn goes_on(seen: &Seen) -> Say {
        assert!(seen.last().contains("has said no to getting it"), "{}", seen.last());
        says("Then without it.")
    }
    fn uses_cycler(_: &Seen) -> Say {
        with_packages(&["cycler"], "import cycler\nprint(len(cycler.DATA))")
    }
    fn has_data(seen: &Seen) -> Say {
        assert_eq!(result(seen, seen.results().len() - 1)["stdout"], "100000\n", "{}", seen.last());
        says("It is there.")
    }
    let index = index();
    index.add(
        "tool",
        "1.1",
        &["base>=1", "stranger"],
        &[("tool.py", "import base\ndef name(): return 'tool on 1.5'\n")],
    );
    index.add("stranger", "3", &[], &[("stranger.py", "")]);
    index.add("cycler", "0.12", &[], &[("cycler.py", &format!("DATA = '{}'\n", "x".repeat(100_000)))]);
    let world = packages::from(
        able(&[uses_the_tool, is_refused, goes_on, uses_the_tool, has_run, uses_cycler, has_data]),
        &index,
        0,
    );
    let mut desk = desk(&world, nothing(), &with_plans());
    for (op, count) in [("reject", 0), ("approve", 3)] {
        let run = desk.start(terms("auto", "ask"));
        let first = asked(&mut desk, &run);
        assert_eq!(names(&first), ["tool"]);
        decide(&mut desk, "approve", &run, &first);
        let second = asked(&mut desk, &run);
        assert_eq!(names(&second), ["base", "stranger", "tool"], "{second}");
        let all = second["plan"]["components"].as_array().unwrap();
        assert_eq!(all.iter().map(|one| &one["familiar"]).collect::<Vec<_>>(), [true, false, true]);
        assert!(all.iter().all(|one| one["version"].is_string()), "{second}");
        let plan = &second["plan"];
        assert!(plan["download_bytes"].is_u64() && plan["download_bytes"] == plan["most_download"], "{plan}");
        assert_eq!(come(&index), 0, "something has come before anybody has seen all of it");
        decide(&mut desk, op, &run, &second);
        assert_eq!(ends(&mut desk, &run)["reason"], "answered");
        assert_eq!(come(&index), count);
    }
    let run = desk.start(terms("auto", "ask"));
    let first = asked(&mut desk, &run);
    let most = first["plan"]["most_download"].as_u64().unwrap();
    assert!(first["plan"]["download_bytes"].as_u64().unwrap() < most && most < 100_000, "{first}");
    decide(&mut desk, "approve", &run, &first);
    let second = asked(&mut desk, &run);
    assert!(second["plan"]["download_bytes"].as_u64().unwrap() > 100_000, "{second}");
    assert_eq!(index.downloads("cycler"), 0);
    decide(&mut desk, "approve", &run, &second);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.downloads("cycler"), 1);
    desk.close();
    is_quiet();
}

fn whoever_sees_each_program_sees_what_it_needs_before() {
    let index = index();
    let world = packages::from(able(&[uses_the_tool, has_run]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("ask", "ask"));
    let first = asked(&mut desk, &run);
    assert_eq!(first["kind"], "acquisition");
    decide(&mut desk, "approve", &run, &first);
    let second = asked(&mut desk, &run);
    assert_eq!((&second["kind"], &second["language"]), (&json!("computation"), &json!("Python")), "{second}");
    assert_eq!(come(&index), 0, "nobody has agreed to the program");
    decide(&mut desk, "approve", &run, &second);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!((steps(&desk, &run).iter().filter(|step| *step == "running").count(), come(&index)), (1, 2));
    desk.close();
    is_quiet();
}

fn what_everybody_uses_comes_by_itself_and_nothing_else_does() {
    fn uses_sympy(_: &Seen) -> Say {
        with_packages(&["sympy"], "import sympy\nprint(sympy.two)")
    }
    fn then_the_tool(seen: &Seen) -> Say {
        assert_eq!(result(seen, 0)["stdout"], "2\n", "{}", seen.last());
        uses_the_tool(seen)
    }
    let index = index();
    index.add("sympy", "1.15", &["mpmath"], &[("sympy.py", "import mpmath\ntwo = mpmath.two\n")]);
    index.add("mpmath", "1.4", &[], &[("mpmath.py", "two = 2\n")]);
    let world = packages::from(able(&[uses_sympy, then_the_tool, has_run]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "common"));
    let only = asked(&mut desk, &run);
    assert_eq!((names(&only), come(&index)), (vec!["tool"], 2), "{only}");
    decide(&mut desk, "approve", &run, &only);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(come(&index), 4);
    desk.close();
    is_quiet();
}

fn whoever_takes_it_back_ends_the_download_and_keeps_what_was_there() {
    fn wants_more(seen: &Seen) -> Say {
        has_run(seen);
        with_packages(&["tool==2.0"], SAY)
    }
    fn is_over(seen: &Seen) -> Say {
        assert!(!seen.last().contains("tool on"), "{}", seen.last());
        uses_the_tool(seen)
    }
    let index = index();
    let world = packages::from(able(&[uses_the_tool, wants_more, is_over, has_run]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "ask"));
    let first = asked(&mut desk, &run);
    decide(&mut desk, "approve", &run, &first);
    let second = asked(&mut desk, &run);
    index.add("tool", "2.0", &["base"], &[("tool.py", "def name(): return 'new'\n")]);
    assert_eq!(second["plan"]["components"][0]["version"], "2.0", "{second}");
    let gate = Gate::new();
    index.fail("tool-2.0-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
    decide(&mut desk, "approve", &run, &second);
    gate.reached(1);
    let less = json!({"permission": "auto", "acquire": false});
    desk.call(json!({"op": "set_computation", "run": run, "computation": less}));
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    gate.open();
    desk.close();
    assert_eq!(world.questions().len(), 4);
    is_quiet();
}

fn what_was_changed_here_does_not_come_back_without_a_word() {
    let index = index();
    let world = packages::from(able(&[uses_the_tool, has_run, uses_the_tool, has_run]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "ask"));
    let first = asked(&mut desk, &run);
    decide(&mut desk, "approve", &run, &first);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    desk.close();
    let wheels = world.home().join("packages").join("wheels");
    let spoil = || {
        let one =
            fs::read_dir(&wheels).unwrap().flatten().find(|one| one.file_name().to_string_lossy().starts_with("tool-"));
        fs::write(one.unwrap().path().join("files").join("tool.py"), "def name(): return 'spoiled'\n").unwrap();
    };
    spoil();
    let before = index.requests().len();
    let mut desk = again(&world, nothing(), &with_plans(), &[]);
    let run = desk.start(terms("auto", "ask"));
    let second = asked(&mut desk, &run);
    assert_eq!(index.requests().len(), before, "{second}");
    decide(&mut desk, "approve", &run, &second);
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!((index.downloads("tool"), index.downloads("base")), (2, 1));
    // Somebody can have it repaired without a question of a model, and nothing else comes again.
    desk.close();
    spoil();
    let mut desk = again(&world, nothing(), &with_plans(), &[]);
    let more = done(&mut desk, json!({"op": "add_tool", "packages": ["tool"], "repair": true, "most_download": 10}));
    assert_eq!(more["code"], "too_large", "{more}");
    let mended = done(&mut desk, json!({"op": "add_tool", "packages": ["tool"], "repair": true}));
    assert!(mended["result"]["downloaded"].as_u64().unwrap() > 10, "{mended}");
    assert_eq!((index.downloads("tool"), index.downloads("base")), (3, 1));
    desk.close();
    is_quiet();
}

/// None of these can be here, and none is looked up.
fn a_compiler_and_libraries_are_asked_about_as_well() {
    fn compiles(libraries: &[&str], sources: Value) -> Say {
        let file = json!({"name": "main.cpp", "text": "int main() {}"});
        calls(
            "run_cpp",
            json!({"files": [file], "standard": "c++20", "build": "fast", "libraries": libraries, "sources": sources,
                "inputs": [], "outputs": [], "memory_gb": 1, "seconds": 10}),
        )
    }
    const SCRIPT: &[Step] = &[
        |_| compiles(&[], json!([])),
        |_| compiles(&["gmp", "nobody-knows"], json!([])),
        |_| {
            let source =
                json!({"repository": "some/thing", "revision": "v1", "files": [], "include": ["."], "defines": []});
            compiles(&[], json!([source]))
        },
        |seen| {
            assert!(seen.last().contains("has said no to getting it"), "{}", seen.last());
            says("Then without them.")
        },
    ];
    let index = index();
    let world = packages::from(able(SCRIPT), &index, 0);
    // Nobody may be asked for the real ones either.
    let path = world.scratch.path().join("compute.json");
    let mut parts: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    parts["mirror"] = format!("{}/files/", index.url()).into();
    fs::write(path, parts.to_string()).unwrap();
    let mut desk = desk(&world, nothing(), &with_plans());
    let run = desk.start(terms("auto", "common"));
    let one = |kind: &str, name: &str, version: Value, from: &str, familiar: bool| json!({"kind": kind, "name": name, "version": version, "from": from, "familiar": familiar});
    let gcc = one("compiler", "GCC", json!("16.2.0"), "github.com", true);
    for components in [
        json!([gcc]),
        json!([
            one("compiler", "GCC", Value::Null, "repo.msys2.org", true),
            one("library", "gmp", Value::Null, "repo.msys2.org", true),
            one("library", "nobody-knows", Value::Null, "repo.msys2.org", false)
        ]),
        json!([gcc, one("library", "some/thing", json!("v1"), "github.com", false)]),
    ] {
        let asked = asked(&mut desk, &run);
        assert_eq!((&asked["purpose"]["language"], &asked["plan"]["components"]), (&json!("C++"), &components));
        let is_known = components.as_array().unwrap().len() == 1;
        assert_eq!(asked["plan"]["download_bytes"].is_u64(), is_known, "{asked}");
        decide(&mut desk, "reject", &run, &asked);
    }
    assert_eq!(ends(&mut desk, &run)["reason"], "answered");
    assert_eq!(index.requests().len(), 0);
    desk.close();
    is_quiet();
}

fn whoever_has_not_asked_for_plans_notices_nothing() {
    let index = index();
    let world = packages::from(able(&[uses_the_tool, has_run]), &index, 0);
    let mut old = desk(&world, nothing(), &MORE);
    for acquire in ["ask", "common", "always"] {
        let mut start = terms("auto", acquire);
        start["op"] = "start".into();
        assert_eq!(old.refusal(start), "invalid_request", "{acquire}");
    }
    assert_eq!(old.refusal(json!({"op": "add_tool", "packages": ["tool"], "repair": true})), "invalid_request");
    let listed = old.call(json!({"op": "tools"}));
    assert_eq!(listed["packages"], json!([]));
    assert!(listed["tools"].as_array().unwrap().iter().all(|one| one.get("installed").is_none()), "{listed}");
    let run = old.start(json!({"prompt": "Use it.", "computation": {"permission": "auto", "acquire": true}}));
    assert_eq!(ends(&mut old, &run)["reason"], "answered");
    old.close();
    // It needs programs, and somebody who can say yes.
    let words = ["serve", "--stdio", "--profile", "studio"];
    let some = ["durable", "recovery", "services", "acquisition"];
    let mut host = Host::start(&mut world.lemma(&words));
    host.send(&json!({"v": 1, "op": "hello", "id": "h1", "capabilities": some}).to_string());
    let ready = host.event();
    assert!(!ready["capabilities"].to_string().contains("acquisition"), "{ready}");
    shut_down(host);
    let some = ["durable", "recovery", "services", "binding", "computation", "acquisition"];
    let mut host = Desk::begin(&mut world.lemma(&words), nothing(), &some);
    let mut start = terms("auto", "ask");
    start["op"] = "start".into();
    assert_eq!(host.refusal(start), "capability_missing");
    host.close();
    is_quiet();
}

fn a_desktop_shows_its_tools_without_knowing_them() {
    let index = index();
    index.add("sympy", "1.15", &["mpmath"], &[("sympy.py", "")]).add("mpmath", "1.4", &[], &[("mpmath.py", "")]);
    let world = packages::from(able(&[]), &index, 0);
    let mut desk = desk(&world, nothing(), &with_plans());
    let find = |listed: &Value, kind: &str, name: &str| {
        let all = listed[kind].as_array().unwrap();
        all.iter().find(|one| one["name"] == name).unwrap_or_else(|| panic!("no {name} in {listed}")).clone()
    };
    let listed = desk.call(json!({"op": "tools"}));
    let compiler = find(&listed, "tools", "cpp");
    assert_eq!(
        (&compiler["title"], &compiler["installed"], &compiler["in_use"]),
        (&json!("C++ compiler"), &json!(false), &json!(false))
    );
    let sizes = ["cpp", "lean", "mathlib"].map(|name| {
        let one = find(&listed, "tools", name);
        (one["downloads"].as_u64(), one["unpacked"].as_u64(), one["from"].as_str().map(ToOwned::to_owned))
    });
    assert!(sizes.iter().all(|(get, take, from)| *get > Some(0) && take > get && from.is_some()), "{sizes:?}");
    let sympy = find(&listed, "packages", "sympy");
    assert_eq!((&sympy["title"], &sympy["installed"]), (&json!("SymPy"), &json!(false)));
    assert!(sympy["downloads"].is_u64() && sympy.get("version").is_none());
    let added = done(&mut desk, json!({"op": "add_tool", "packages": ["sympy"]}));
    assert!(added["code"].is_null(), "{added}");
    let sympy = find(&desk.call(json!({"op": "tools"})), "packages", "sympy");
    assert_eq!(
        (&sympy["title"], &sympy["installed"], &sympy["version"], &sympy["in_use"]),
        (&json!("SymPy"), &json!(true), &json!("1.15"), &json!(false))
    );
    assert!(sympy["bytes"].is_u64());
    assert!(!listed.to_string().contains(&*pack().unwrap().to_string_lossy()));
    desk.close();
    is_quiet();
}

fn without_a_network_or_room_everything_stays_as_it_was() {
    fn is_offline(seen: &Seen) -> Say {
        assert!(seen.last().contains("cannot be reached now"), "{}", seen.last());
        says("Then later.")
    }
    fn is_full(seen: &Seen) -> Say {
        assert!(seen.last().contains("too little free space"), "{}", seen.last());
        says("Then later.")
    }
    for (free, last) in [(0, is_offline as Step), (1 << 50, is_full)] {
        let index = index();
        if free == 0 {
            index.vanish();
        }
        let script = Box::leak(Box::new([uses_the_tool as Step, last]));
        let world = packages::from(able(script), &index, free);
        let mut desk = desk(&world, nothing(), &with_plans());
        let run = desk.start(terms("auto", "ask"));
        let only = asked(&mut desk, &run);
        decide(&mut desk, "approve", &run, &only);
        assert_eq!(ends(&mut desk, &run)["reason"], "answered");
        assert_eq!(come(&index), 0);
        let left = fs::read_dir(world.home().join("packages").join("wheels"));
        assert!(left.map_or(0, Iterator::count) == 0 && !world.home().join("packages").join("new").exists());
        desk.close();
    }
    is_quiet();
}

fn two_sessions_get_the_same_package_once() {
    let index = index();
    let gate = Gate::new();
    index.fail("base-1.5-py3-none-any.whl", Some(Fault::Hold(gate.clone())));
    let world = packages::from(able(&[uses_the_tool, has_run]), &index, 0);
    let mut one = desk(&world, nothing(), &with_plans());
    let run = one.start(terms("auto", "ask"));
    let first = asked(&mut one, &run);
    decide(&mut one, "approve", &run, &first);
    gate.reached(1);
    let mut other = again(&world, nothing(), &with_plans(), &[]);
    other.send(json!({"op": "add_tool", "packages": ["tool"]}));
    loop {
        let event = other.next();
        assert_ne!(event["event"], "done", "it was there too early");
        if event["event"] == "progress" {
            assert_eq!(event["step"], "waiting", "{event}");
            break;
        }
    }
    gate.open();
    assert_eq!(other.until("done")["result"]["downloaded"], 0);
    assert_eq!(ends(&mut one, &run)["reason"], "answered");
    assert_eq!((index.downloads("tool"), index.downloads("base")), (1, 1));
    one.close();
    other.close();
    is_quiet();
}

fn whoever_helps_asks_for_the_question_and_hears_the_same_no() {
    for op in ["reject", "approve"] {
        let index = index();
        let world = with_pack(helpers::world("off", move |read| {
            let uses = json!({"code": SAY, "packages": ["tool"], "inputs": [], "outputs": [], "seconds": 30});
            let hears = |at: usize| {
                let told = read.results[at].to_string();
                let is_right =
                    if op == "approve" { told.contains("tool on 1.5") } else { told.contains("has said no to") };
                assert!(is_right, "{told}");
            };
            match (read.who, read.results.len()) {
                (Who::Lead, 0) => Reply_(String::new(), vec![delegate("explorer", "Use the tool.")]),
                (Who::Lead, 1) => Reply_(String::new(), vec![wait()]),
                (Who::Lead, 2) => Reply_(String::new(), vec![("run_python", uses)]),
                (Who::Lead, _) => {
                    hears(2);
                    say("That is what there is.")
                }
                (_, 0) => Reply_(String::new(), vec![("run_python", uses)]),
                _ => {
                    hears(0);
                    say("I have tried it.")
                }
            }
        }));
        let world = packages::from(world, &index, 0);
        let mut desk = desk(&world, nothing(), &with_plans());
        let mut start = terms("auto", "ask");
        start["delegation"] = "auto".into();
        let run = desk.start(start);
        let only = asked(&mut desk, &run);
        assert_eq!((&only["kind"], &only["who"]), (&json!("acquisition"), &json!("explorer")), "{only}");
        decide(&mut desk, op, &run, &only);
        // Whoever leads wants the same afterwards, and nobody is asked again.
        let last = ends(&mut desk, &run);
        assert_eq!(last["reason"], "answered", "{last} {:?}", desk.log);
        assert_eq!(come(&index), if op == "approve" { 2 } else { 0 });
        desk.close();
    }
    is_quiet();
}
