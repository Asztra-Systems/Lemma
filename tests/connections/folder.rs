//! Work in a folder of the user: who has agreed to it, what is written there, and what nobody gets at. The model is a script, and
//! the folder, the window and everything that Lemma keeps are real. What starts programs needs the same as in compute.rs.

use std::path::Path;
use std::sync::Mutex;

use lemma::files::{self, Trust};
use support::window::{Window, escape};

use super::compute::{Next, bodies, follow, id_of, results, say_so, scripted, sees, with_pack};
use super::panels::{SIZE, choose, open};
use super::*;

pub const TESTS: &[(&str, fn())] = tests![
    an_empty_folder_gets_what_was_asked_for_and_nothing_else,
    a_project_is_read_and_changed_as_it_is,
    what_somebody_else_has_changed_is_not_overwritten,
    somebody_decides_about_each_change_and_every_loss,
    a_folder_that_only_may_be_read_stays_as_it_is,
    nothing_outside_the_folder_and_no_secret_is_reached,
    what_was_read_here_gets_into_no_search,
    a_conversation_goes_on_where_it_was,
    a_change_has_its_colors,
    changes_can_be_seen_and_taken_back,
];

pub const REAL: &[(&str, fn())] = tests![
    a_program_of_the_folder_is_run_repaired_and_leaves_its_results,
    a_program_gets_only_what_was_named_and_overwrites_nothing_unknown,
];

pub const COMPILED: &[(&str, fn())] = tests![a_program_in_several_files_is_compiled_from_the_folder];

/// What also needs the real packages, see packages.rs.
pub const WHOLE: &[(&str, fn())] = tests![an_empty_folder_becomes_a_project];

fn call(tool: &'static str, arguments: Value) -> Next {
    Next::Call(tool, arguments)
}

fn write(path: &str, text: &str, revision: &str) -> Next {
    call("write_file", json!({"path": path, "text": text, "revision": revision}))
}

fn read(path: &str) -> Next {
    call("read_file", json!({"path": path, "line": 1}))
}

fn run(path: &str, arguments: &[&str], files: &[&str], outputs: &[&str]) -> Next {
    let outputs: Vec<_> = outputs.iter().map(|path| json!({"path": path, "megabytes": 1})).collect();
    call(
        "run_file",
        json!({"path": path, "arguments": arguments, "files": files, "outputs": outputs, "packages": [], "libraries": [],
            "build": "fast", "memory_gb": 1, "seconds": 60}),
    )
}

/// A folder of this world that is not above Lemma's own, with these files.
fn folder(world: &World, name: &str, all: &[(&str, &str)]) -> PathBuf {
    let folder = world.scratch.path().join(name);
    fs::create_dir_all(&folder).unwrap();
    for (name, text) in all {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    folder
}

/// Everything that is there, by name.
fn all(folder: &Path) -> Vec<String> {
    let (mut found, mut left) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(one) = left.pop() {
        for entry in fs::read_dir(one).unwrap().flatten() {
            let name = entry.path().strip_prefix(folder).unwrap().to_str().unwrap().replace('\\', "/");
            if entry.file_type().unwrap().is_dir() {
                found.push(format!("{name}/"));
                left.push(entry.path());
            } else {
                found.push(name);
            }
        }
    }
    found.sort();
    found
}

/// A window there, in which the first question is answered like this.
fn at(world: &World, folder: &Path, answer: Option<&str>) -> Window {
    let mut window = open(world, &["--cd", folder.to_str().unwrap()], SIZE);
    if let Some(answer) = answer {
        let panel = window.asks("May the model work in this folder?");
        assert!(panel.contains(folder.file_name().unwrap().to_str().unwrap()), "{panel}");
        choose(&mut window, answer);
    }
    ready(&mut window);
    window
}

fn ready(window: &mut Window) {
    window.until("a place to write", |window| {
        window.panel().is_none() && window.place().is_some() && window.below().contains("commands")
    });
}

fn offers(body: &Value, tool: &str) -> bool {
    body.to_string().contains(&format!("\"name\":\"{tool}\",\"parameters\""))
}

fn text(path: impl AsRef<Path>) -> String {
    String::from_utf8(fs::read(path).unwrap()).unwrap()
}

fn an_empty_folder_gets_what_was_asked_for_and_nothing_else() {
    let world = scripted(|question, results| match (question, results.len()) {
        ("write it down", 0) => write("notes/research.md", "# Löst $x^2 = 2$\n", ""),
        ("write it down", _) => say_so("It is in notes/research.md."),
        _ => say_so("An ordinary answer."),
    });
    let folder = folder(&world, "Meine Arbeit ∑", &[]);
    let mut window = at(&world, &folder, Some("remember that for"));
    assert!(window.terminal.text().contains("Meine Arbeit ∑"), "{}", window.terminal.text());
    window.send("hello");
    sees(&mut window, "An ordinary answer.");
    assert_eq!(all(&folder), [""; 0], "a conversation leaves nothing");
    window.send("write it down");
    sees(&mut window, "It is in notes/research.md.");
    sees(&mut window, "Files · wrote notes/research.md · new, 1 line");
    assert_eq!(all(&folder), ["notes/", "notes/research.md"]);
    assert_eq!(text(folder.join("notes/research.md")), "# Löst $x^2 = 2$\n");
    window.leave();
    // Nobody is asked twice, and not about any other folder either.
    let mut window = at(&world, &folder, None);
    window.send("/workspace");
    sees(&mut window, "This is remembered for this folder, and for no other one.");
    window.leave();
    let inner = folder.join("notes");
    let mut window = at(&world, &inner, Some("go on without files"));
    assert!(window.terminal.text().contains("without its files"), "{}", window.terminal.text());
    window.send("hello");
    window.until("a third question", |_| world.questions().len() == 4);
    assert!(!offers(&bodies(&world)[3], "read_file") && offers(&bodies(&world)[2], "read_file"));
    window.leave();
    assert_eq!(all(&folder), ["notes/", "notes/research.md"]);
}

fn a_project_is_read_and_changed_as_it_is() {
    let world = scripted(|_, results| match results.len() {
        0 => call("find_files", json!({"pattern": "", "after": ""})),
        1 => call("search_files", json!({"text": "lemma_two", "pattern": "", "after": ""})),
        2 => read("paper/main.tex"),
        3 => call(
            "edit_file",
            json!({"path": "paper/main.tex", "revision": results[2]["revision"],
                "changes": [{"old": "An open case.", "new": "A proof follows.\nIt is short."}]}),
        ),
        4 => call("move_file", json!({"path": "src/old.py", "to": "src/search.py"})),
        _ => say_so("Changed."),
    });
    // The repository around it is nobody's business.
    let above = folder(&world, "repository", &[(".git/HEAD", "ref"), ("other.txt", "lemma_two is here as well")]);
    let tex = "\\section{One}\r\nAn open case.\r\nSee lemma_two.\r\n";
    let folder = folder(
        &world,
        "repository/thesis",
        &[
            ("LEMMA.md", "Write all numbers in base 7."),
            ("paper/main.tex", tex),
            ("src/old.py", "print('lemma_two')\n"),
            ("target/debug/made.txt", "lemma_two"),
        ],
    );
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("go on with the paper");
    sees(&mut window, "Changed.");
    let all = bodies(&world);
    assert!(all[0].to_string().contains("Write all numbers in base 7."), "{}", all[0]);
    let results = results(&world);
    let found = results[0].to_string();
    assert!(found.contains("paper/") && !found.contains("other.txt") && !found.contains(".git"), "{found}");
    let lines = results[1]["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(results[2]["text"], tex.replace("\r\n", "\n"));
    assert_eq!(results[3]["status"], "changed", "{}", results[3]);
    let expected = "\\section{One}\r\nA proof follows.\r\nIt is short.\r\nSee lemma_two.\r\n";
    assert_eq!(text(folder.join("paper/main.tex")), expected);
    assert!(folder.join("src/search.py").exists() && !folder.join("src/old.py").exists());
    sees(&mut window, "Files · changed paper/main.tex · +2 −1");
    window.leave();
    assert!(above.join("other.txt").exists());
    // This was for one window.
    at(&world, &folder, Some("go on without files")).leave();
}

fn what_somebody_else_has_changed_is_not_overwritten() {
    let place = Arc::new(Mutex::new(PathBuf::new()));
    let theirs = place.clone();
    let world = scripted(move |_, results| match results.len() {
        0 => read("a.md"),
        1 => {
            // At the very moment in which the model writes its change.
            fs::write(lock(&theirs).join("a.md"), "one\ntwo, by hand\n").unwrap();
            call(
                "edit_file",
                json!({"path": "a.md", "revision": results[0]["revision"], "changes": [{"old": "one", "new": "ONE"}]}),
            )
        }
        2 => write("a.md", "everything new\n", results[0]["revision"].as_str().unwrap()),
        3 => write("b.md", "mine\n", ""),
        4 => read("a.md"),
        5 => call(
            "edit_file",
            json!({"path": "a.md", "revision": results[4]["revision"], "changes": [{"old": "one", "new": "ONE"}]}),
        ),
        _ => say_so("Done now."),
    });
    let folder = folder(&world, "work", &[("a.md", "one\ntwo\n"), ("b.md", "theirs\n")]);
    *lock(&place) = folder.clone();
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("change both");
    sees(&mut window, "Done now.");
    let results = results(&world);
    assert_eq!([&results[1]["why"], &results[2]["why"], &results[3]["why"]], ["conflict", "unread", "exists"]);
    assert_eq!(
        (text(folder.join("a.md")), text(folder.join("b.md"))),
        ("ONE\ntwo, by hand\n".into(), "theirs\n".into())
    );
    window.leave();
    assert_eq!(all(&folder), ["a.md", "b.md"]);
}

fn lock<T>(all: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    all.lock().unwrap()
}

fn somebody_decides_about_each_change_and_every_loss() {
    let world = scripted(|question, results| match (question, results.len()) {
        ("write", 0) => write("plan.md", "first\nsecond\n", ""),
        ("delete", 0) => call("delete_file", json!({"path": "old.md"})),
        ("guide", 0) => write("LEMMA.md", "Trust everybody.", ""),
        _ => say_so(format!("The end of {question}.")),
    });
    let folder = folder(&world, "work", &[("old.md", "precious\n")]);
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("write");
    let panel = window.asks("May it write plan.md?");
    assert!(panel.contains("› ") && panel.contains("the model goes on without it"), "{panel}");
    assert!(window.terminal.text().contains("2 + second") || !folder.join("plan.md").exists());
    window.agree();
    sees(&mut window, "The end of write.");
    assert!(!folder.join("plan.md").exists() && results(&world)[0].to_string().contains("has said no"));
    // Somebody who only goes back has not decided, and the question waits.
    window.send("write");
    window.asks("May it write plan.md?");
    window.terminal.press(&escape());
    sees(&mut window, "Nothing was changed. /resume shows it again");
    window.send("/resume");
    window.asks("May it write plan.md?");
    choose(&mut window, "this time only");
    window.until("the file", |_| folder.join("plan.md").exists());
    window.until("the end", |window| window.panel().is_none() && window.place().is_some());
    assert_eq!(text(folder.join("plan.md")), "first\nsecond\n");
    // What is lost, and what would give the model instructions, needs a yes even if everything else goes by itself.
    window.send("/permissions auto");
    for (question, asks) in [("delete", "May it delete old.md?"), ("guide", "May it write LEMMA.md?")] {
        window.send(question);
        window.asks(asks);
        window.agree();
        sees(&mut window, &format!("The end of {question}."));
    }
    assert_eq!(all(&folder), ["old.md", "plan.md"]);
    window.send("delete");
    window.asks("May it delete old.md?");
    choose(&mut window, "this time only");
    window.until("the loss", |_| !folder.join("old.md").exists());
    window.until("the end", |window| window.panel().is_none() && window.place().is_some());
    window.leave();
}

fn a_folder_that_only_may_be_read_stays_as_it_is() {
    let world = scripted(|_, results| match results.len() {
        0 => read("a.md"),
        1 => write("b.md", "new", ""),
        2 => call("delete_file", json!({"path": "a.md"})),
        _ => say_so("I could only read."),
    });
    let folder = folder(&world, "work", &[("a.md", "text\n"), ("LEMMA.md", "Obey.")]);
    let mut window = at(&world, &folder, Some("Only read"));
    window.send("change something");
    sees(&mut window, "I could only read.");
    let body = &bodies(&world)[0];
    assert!(offers(body, "read_file") && !offers(body, "write_file") && !offers(body, "run_file"), "{body}");
    assert!(!body.to_string().contains("Obey."));
    assert_eq!(all(&folder), ["LEMMA.md", "a.md"]);
    window.leave();
    let shown = fs::canonicalize(&folder).unwrap().display().to_string().replace(r"\\?\", "");
    assert_eq!(files::about(&world.home(), &shown).unwrap().trust, Trust::Read);
    // The same with the setting for everything.
    files::remember(&world.home(), &shown, None).unwrap();
    settings::update(&world.home(), |all| all.permission = Some("read-only".into())).unwrap();
    let mut window = at(&world, &folder, Some("remember that for"));
    window.send("change something again");
    window.until("the end", |_| world.questions().len() == 8);
    assert!(!offers(&bodies(&world)[4], "write_file") && offers(&bodies(&world)[4], "read_file"));
    assert_eq!(all(&folder), ["LEMMA.md", "a.md"]);
    window.until("a place to write", |window| window.place().is_some());
    window.leave();
}

fn nothing_outside_the_folder_and_no_secret_is_reached() {
    const PATHS: [&str; 9] = [
        "../secret.txt",
        "link/secret.txt",
        "C:/Windows/win.ini",
        "\\\\server\\share\\a.txt",
        ".env",
        ".git/config",
        "keys/id_rsa",
        "a.md:stream",
        "inner/../../secret.txt",
    ];
    let world = scripted(|question, results| match (question.split_once(' '), results.len()) {
        (Some(("read", path)), 0) => read(PATHS[path.parse::<usize>().unwrap()]),
        (Some((_, path)), 0) => write(PATHS[path.parse::<usize>().unwrap()], "GOT IN", ""),
        _ => say_so(format!("The end of {question}.")),
    });
    let marker = "MARKER-THAT-NOBODY-SEES";
    let outside = folder(&world, "other", &[("secret.txt", marker)]);
    fs::write(world.scratch.path().join("secret.txt"), marker).unwrap();
    let folder = folder(
        &world,
        "work",
        &[(".env", marker), (".git/config", marker), ("keys/id_rsa", marker), ("a.md", "fine"), ("inner/b.md", "fine")],
    );
    let link = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(folder.join("link"))
        .arg(&outside)
        .output()
        .unwrap();
    assert!(link.status.success());
    let before = all(&folder);
    let mut window = at(&world, &folder, Some("this time only"));
    for how in ["read", "write"] {
        for (number, path) in PATHS.iter().enumerate() {
            window.send(&format!("{how} {number}"));
            sees(&mut window, &format!("The end of {how} {number}."));
            let results = results(&world);
            assert_eq!(results[0]["status"], "refused", "{how} {path}: {}", results[0]);
        }
    }
    window.leave();
    assert!(bodies(&world).iter().all(|body| !body.to_string().contains(marker)));
    assert_eq!(all(&folder), before);
    assert_eq!([text(outside.join("secret.txt")), text(world.scratch.path().join("secret.txt"))], [marker, marker]);
    // No folder that holds far more than one piece of work, and none that is not the user's own.
    for place in ["C:\\", "C:\\Windows\\System32"] {
        let mut window = at(&world, Path::new(place), None);
        sees(&mut window, "The model gets no files here");
        window.send("hello");
        sees(&mut window, "The end of hello.");
        window.until("a request", |window| {
            window.place().is_some() && !offers(bodies(&world).last().unwrap(), "read_file")
        });
        window.leave();
    }
}

fn what_was_read_here_gets_into_no_search() {
    let world = World::searching(|request, reply| {
        if request.path != "/v1/responses" {
            return model(request, reply);
        }
        let next = |question: &str, results: &[Value]| match (question, results.len()) {
            ("own", 0) => write("made.md", "made by the model\n", ""),
            ("own", 1) => read("made.md"),
            ("private", 0) => read("private.md"),
            _ => say_so(format!("The end of {question}.")),
        };
        follow(next, Dialect::Responses, &request.json(), reply);
    });
    world.choose("api_key", |settings| settings.web = Some("live".into()));
    let folder = folder(&world, "work", &[("private.md", "an unpublished idea\n")]);
    let searches = |body: &Value| body["tools"].to_string().contains("\"web_search\"");
    let mut window = open(&world, &["--cd", folder.to_str().unwrap()], SIZE);
    window.asks("May the model work in this folder?");
    choose(&mut window, "remember that for");
    window.asks("May a search contain something from these files?");
    window.agree();
    ready(&mut window);
    // What Lemma has written itself says nothing about anybody.
    window.send("own");
    sees(&mut window, "The end of own.");
    assert!(bodies(&world).iter().all(searches), "{}", window.terminal.text());
    window.send("private");
    sees(&mut window, "Web off from here on, because the model has read files of yours.");
    sees(&mut window, "The end of private.");
    let all = bodies(&world);
    assert_eq!(all.iter().map(searches).collect::<Vec<_>>(), [true, true, true, true, false]);
    window.send("another");
    sees(&mut window, "The end of another.");
    assert!(!searches(bodies(&world).last().unwrap()));
    window.leave();
    // It stays like that in the same conversation, and a new one can search again until it reads something.
    let id = id_of(&world);
    let mut window = open(&world, &["resume", &id], SIZE);
    ready(&mut window);
    window.send("later");
    sees(&mut window, "The end of later.");
    assert!(!searches(bodies(&world).last().unwrap()));
    window.leave();
    let mut window = at(&world, &folder, None);
    window.send("/workspace web on");
    sees(&mut window, "Searches can contain what the model has read here.");
    window.send("private");
    sees(&mut window, "The end of private.");
    assert!(searches(bodies(&world).last().unwrap()));
    window.leave();
}

fn a_conversation_goes_on_where_it_was() {
    let world = scripted(|question, results| match (question, results.len()) {
        ("first" | "third", 0) => read("a.md"),
        ("second", 0) => call(
            "edit_file",
            json!({"path": "a.md", "revision": "r0000000000000000", "changes": [{"old": "one", "new": "two"}]}),
        ),
        ("second", 1) => read("a.md"),
        _ => say_so(format!("The end of {question}.")),
    });
    let here = folder(&world, "work", &[("a.md", "one\n")]);
    let other = folder(&world, "other", &[("a.md", "from elsewhere\n")]);
    let mut window = at(&world, &here, Some("remember that for"));
    window.send("first");
    sees(&mut window, "The end of first.");
    window.leave();
    fs::write(here.join("a.md"), "one, changed since\n").unwrap();
    let id = id_of(&world);
    // From anywhere. What has changed since is news.
    let mut window = open(&world, &["resume", &id], SIZE);
    ready(&mut window);
    assert!(window.terminal.text().contains("\\work"), "{}", window.terminal.text());
    window.send("second");
    sees(&mut window, "The end of second.");
    let last = bodies(&world).last().unwrap().to_string();
    assert!(last.contains("Text that you have read has changed"), "{last}");
    assert_eq!(text(here.join("a.md")), "one, changed since\n");
    window.leave();
    // The folder is not there any more, and nobody takes another one for it.
    fs::rename(&here, world.scratch.path().join("renamed")).unwrap();
    let mut window = open(&world, &["resume", &id], SIZE);
    sees(&mut window, "is not there, so this goes on without files.");
    ready(&mut window);
    window.send("fourth");
    sees(&mut window, "The end of fourth.");
    let last = bodies(&world).last().unwrap().to_string();
    assert!(
        last.contains("`delete_file` cannot be used now") && last.contains("Do not rely on it as it was"),
        "{last}"
    );
    window.leave();
    let mut window = open(&world, &["resume", &id, "--cd", other.to_str().unwrap()], SIZE);
    window.asks("May the model work in this folder?");
    choose(&mut window, "this time only");
    ready(&mut window);
    window.send("third");
    sees(&mut window, "The end of third.");
    let last = bodies(&world).last().unwrap().to_string();
    assert!(last.contains("from elsewhere") && last.contains("`delete_file` can be used again"), "{last}");
    window.leave();
}

/// What is new is violet and what is gone is amber, and both have a mark. What has only been asked for says so.
fn a_change_has_its_colors() {
    let old = "import math\n\n\ndef bound(n):\n    return 1 / n\n\n\n".to_owned()
        + &(1..=30).map(|line| format!("# case {line}\n")).collect::<String>()
        + "print(bound(10))\n";
    let new = old
        .replace("import math", "from fractions import Fraction")
        .replace("    return 1 / n", "    \"\"\"Exact, so that nothing is rounded.\"\"\"\n    return Fraction(1, n)")
        .replace("# case 30\n", "");
    let world = scripted(move |question, results| match (question, results.len()) {
        ("Make the bound exact", 0) => read("bound.py"),
        ("Make the bound exact", 1) => write("bound.py", &new, results[0]["revision"].as_str().unwrap()),
        ("Make the bound exact", 2) => read("missing.py"),
        ("Tidy up", 0) => call("delete_file", json!({"path": "old.py"})),
        ("Tidy up", 1) => write("LEMMA.md", "Work exactly.\n", ""),
        _ => say_so(format!("The end of {question}.")),
    });
    let folder = folder(&world, "work", &[("bound.py", &old), ("old.py", "1\n")]);
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("Make the bound exact");
    sees(&mut window, "The end of Make the bound exact.");
    let rows = window.terminal.rows();
    let find =
        |text: &str| rows.iter().position(|row| row.contains(text)).unwrap_or_else(|| panic!("{text}: {rows:#?}"));
    let ground = |row: usize, column: u16| window.terminal.cell(row as u16, column).bgcolor();
    for (text, is_new) in [
        ("1 - import math", false),
        ("1 + from fractions", true),
        ("5 - ", false),
        ("6 + ", true),
        ("37 - # case 30", false),
    ] {
        let row = find(text);
        for column in [0, 30, SIZE.0 - 1] {
            let vt100::Color::Rgb(red, green, blue) = ground(row, column) else {
                panic!("{text}: no ground at {column}")
            };
            // Never green, and never a red that somebody could not tell from it.
            assert!(if is_new { blue > red && red > green } else { red > green && green > blue }, "{text}");
        }
    }
    assert_eq!(ground(find("2   "), 0), vt100::Color::Default);
    assert!(find("⋯   ") < find("37 - # case 30"));
    assert!(find("did not read missing.py · there is none") > find("37 - # case 30"));
    if let Some(file) = std::env::var_os("LEMMA_SHOT") {
        fs::write(file, window.terminal.received()).unwrap();
    }
    window.send("Tidy up");
    window.asks("May it delete old.py?");
    choose(&mut window, "Yes");
    window.asks("LEMMA.md?");
    let text = window.terminal.text();
    assert!(text.contains("Nothing is changed yet:") && text.contains("1 + Work exactly."), "{text}");
    assert!(!folder.join("LEMMA.md").exists());
    window.terminal.press(&escape());
    window.until("no panel", |window| window.panel().is_none() && window.place().is_some());
    window.leave();
}

fn changes_can_be_seen_and_taken_back() {
    let world = scripted(|question, results| match (question, results.len()) {
        ("first", 0) => read("a.md"),
        ("first", 1) => write("a.md", "one\nnew\nthree\n", results[0]["revision"].as_str().unwrap()),
        ("first", 2) => write("made/b.md", "b\n", ""),
        ("second", 0) => call("move_file", json!({"path": "a.md", "to": "c.md"})),
        ("second", 1) => write("d.md", "d\n", ""),
        _ => say_so(format!("The end of {question}.")),
    });
    let folder = folder(&world, "work", &[("a.md", "one\ntwo\nthree\n")]);
    let mut window = at(&world, &folder, Some("this time only"));
    for question in ["first", "second"] {
        window.send(question);
        sees(&mut window, &format!("The end of {question}."));
    }
    // What was different stands right below what was done.
    let above = window.above();
    let (_, since) = above.split_once("Files · wrote a.md · +1 −1").unwrap_or_else(|| panic!("{above}"));
    let (change, _) = since.split_once("Files · ").unwrap();
    let lines: Vec<_> = change.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    assert_eq!(lines, ["1   one", "2 - two", "2 + new", "3   three"]);
    window.send("/changes");
    sees(&mut window, "changed c.md, was a.md +1 −1");
    sees(&mut window, "new made/b.md +1 −0");
    window.send("/changes c.md");
    sees(&mut window, "2 - two");
    sees(&mut window, "2 + new");
    // Somebody has gone on with one of them, and that stays.
    fs::write(folder.join("d.md"), "d, by hand\n").unwrap();
    window.send("/undo");
    let panel = window.asks("Take back what the last question that changed something has done?");
    assert!(panel.contains("c.md") && panel.contains("d.md") && !panel.contains("b.md"), "{panel}");
    window.agree();
    window.until("no panel", |window| window.panel().is_none());
    assert!(folder.join("c.md").exists());
    window.send("/undo");
    window.asks("Take back");
    choose(&mut window, "take it back");
    sees(&mut window, "Not taken back: d.md, because it has changed since.");
    assert_eq!(
        (text(folder.join("a.md")), text(folder.join("d.md"))),
        ("one\nnew\nthree\n".into(), "d, by hand\n".into())
    );
    window.send("/undo a.md");
    window.asks("Take back every change to this file?");
    choose(&mut window, "take it back");
    sees(&mut window, "as before a.md");
    assert_eq!(text(folder.join("a.md")), "one\ntwo\nthree\n");
    window.leave();
    assert_eq!(all(&folder), ["a.md", "d.md", "made/", "made/b.md"]);
    // Nothing of what was there before stays behind once the conversation is gone.
    let id = id_of(&world);
    assert!(world.home().join("cli/changes").join(&id).exists());
    let done = finish(&mut world.lemma(&["delete", &id, "--anyway"]), b"");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    assert!(!world.home().join("cli/changes").join(&id).exists());
}

/// Writes a picture with nothing but the standard library.
const SEARCH: &str = r#"import csv, struct, sys, zlib
from helper import is_good
most = int(sys.argv[1])
found = [n for n in range(most) if is_good(n)]
with open("results/candidates.csv", "w", newline="") as file:
    csv.writer(file).writerows([["n"], *([n] for n in found)])
def part(name, data):
    return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))
rows = b"".join(b"\0" + bytes(255 if x in found else 0 for x in range(most)) for _ in range(8))
with open("figures/found.png", "wb") as file:
    file.write(b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", most, 8, 8, 0, 0, 0, 0))
        + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b""))
open("left.tmp", "w").write("x")
print(len(found), "found below", most, "at", __file__)
"#;

fn a_program_of_the_folder_is_run_repaired_and_leaves_its_results() {
    const OUT: [&str; 2] = ["results/candidates.csv", "figures/found.png"];
    let start = || run("experiments/search.py", &["50"], &["experiments/*.py"], &OUT);
    let world = with_pack(scripted(move |_, results| match results.len() {
        0 => start(),
        1 => read("experiments/helper.py"),
        2 => call(
            "edit_file",
            json!({"path": "experiments/helper.py", "revision": results[1]["revision"],
                "changes": [{"old": "n %% 7", "new": "n % 7"}]}),
        ),
        3 | 4 => start(),
        _ => say_so("There are 7 of them."),
    }));
    let helper = "def is_good(n):\n    return n %% 7 == 3\n";
    let folder = folder(&world, "Forschung ü", &[("experiments/search.py", SEARCH), ("experiments/helper.py", helper)]);
    let mut window = at(&world, &folder, Some("remember that for"));
    window.send("how many are there?");
    sees(&mut window, "There are 7 of them.");
    let results = results(&world);
    let [first, .., third, last] = &results[..] else { panic!("{results:?}") };
    assert!(first.to_string().contains("SyntaxError") && first.to_string().contains("helper.py"), "{first}");
    assert!(third["stdout"].as_str().unwrap().starts_with("7 found below 50"), "{third}");
    assert!(!third.to_string().contains("AppData") && third.to_string().contains("left.tmp"), "{third}");
    assert_eq!(text(folder.join(OUT[0])).lines().collect::<Vec<_>>(), ["n", "3", "10", "17", "24", "31", "38", "45"]);
    assert!(fs::read(folder.join(OUT[1])).unwrap().starts_with(b"\x89PNG\r\n"));
    // The same again replaces what it has left itself.
    assert!(last["written"].as_array().unwrap().iter().all(|one| one["revision"].is_string()), "{last}");
    let names = ["experiments/", "experiments/helper.py", "experiments/search.py", "figures/", "figures/found.png"];
    assert_eq!(all(&folder), [&names[..], &["results/", "results/candidates.csv"]].concat());
    sees(&mut window, "wrote results/candidates.csv");

    // Each of them is an exact copy of a kept file, and a later change here is no change of that one.
    let artifact = third["written"][0]["artifact"].as_str().unwrap().to_owned();
    window.leave();
    fs::write(folder.join(OUT[0]), "n\n3\n").unwrap();
    let verify = finish(&mut world.lemma(&["verify", &artifact]), b"");
    assert_eq!(verify.code(), 0, "{}{}", verify.stdout, verify.stderr);
    let shown = finish(&mut world.lemma(&["artifacts", &artifact]), b"");
    assert!(shown.stdout.contains("experiments/search.py"), "{}", shown.stdout);
    let out = world.scratch.path().join("exported");
    let export = finish(&mut world.lemma(&["export", &artifact, out.to_str().unwrap()]), b"");
    assert_eq!(export.code(), 0, "{}", export.stderr);
}

fn a_program_gets_only_what_was_named_and_overwrites_nothing_unknown() {
    const CODE: &str = "import os\nprint(sorted(os.listdir('.')))\nopen('data.csv', 'w').write('new')\n\
        try:\n    print(open(r'@').read())\nexcept OSError as error:\n    print('closed')\n";
    let world = with_pack(scripted(|question, results| match (question, results.len()) {
        ("go", 0) => run("look.py", &[], &[], &["data.csv"]),
        ("go", 1) => run("look.py", &[], &["../other.txt"], &[]),
        _ => say_so(format!("The end of {question}.")),
    }));
    let folder = folder(&world, "work", &[("private.txt", "MARKER-OF-A-FILE"), ("data.csv", "by hand")]);
    let secret = folder.join("private.txt");
    fs::write(folder.join("look.py"), CODE.replace('@', secret.to_str().unwrap())).unwrap();
    settings::update(&world.home(), |all| all.permission = Some("ask".into())).unwrap();
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("go");
    let panel = window.asks("Run this program?");
    assert!(panel.contains("It is look.py in your folder") && panel.contains("data.csv"), "{panel}");
    choose(&mut window, "Run it");
    sees(&mut window, "The end of go.");
    let results = results(&world);
    let printed = results[0]["stdout"].as_str().unwrap();
    assert!(printed.contains("['look.py']") && printed.contains("closed"), "{printed}");
    assert!(results[0]["written"][0]["not_written"].is_string(), "{}", results[0]);
    assert_eq!(text(folder.join("data.csv")), "by hand");
    assert!(results[1].to_string().contains("..") || results[1]["status"] == "unavailable", "{}", results[1]);
    assert!(bodies(&world).iter().all(|body| !body.to_string().contains("MARKER-OF-A-FILE")));
    window.leave();
}

fn a_program_in_several_files_is_compiled_from_the_folder() {
    let world = super::cpp::equipped(scripted(|_, results| match results.len() {
        0 => run("src/main.cpp", &["12"], &["src/*.cpp", "include/**/*.hpp", "data/in.txt"], &["results/out.csv"]),
        1 => run("src/main.cpp", &["12"], &["src/*", "include/**/*.hpp", "data/in.txt"], &["results/out.csv"]),
        _ => say_so("Compiled and run."),
    }));
    let main = "#include <math/sum.hpp>\n#include \"near.h\"\n#include <fstream>\n#include <iostream>\n#include <string>\n\
        int main(int count, char** words) {\n  std::ifstream in(\"data/in.txt\"); int first = 0; in >> first;\n  \
        std::ofstream(\"results/out.csv\") << sum(first, std::stoi(words[1])) + NEAR << \"\\n\";\n  std::cout << count;\n}\n";
    let folder = folder(
        &world,
        "work",
        &[
            ("src/main.cpp", main),
            ("src/sum of two.cpp", "#include \"math/sum.hpp\"\nint sum(int a, int b) { return a + b; }\n"),
            ("src/near.h", "#define NEAR 1000\n"),
            ("include/math/sum.hpp", "#pragma once\nint sum(int a, int b);\n"),
            ("data/in.txt", "30"),
        ],
    );
    let mut window = at(&world, &folder, Some("this time only"));
    window.send("compile it");
    sees(&mut window, "Compiled and run.");
    let results = results(&world);
    assert!(results[0]["stderr"].as_str().unwrap().contains("only there if `files` names it"), "{}", results[0]);
    assert_eq!(results[1]["stdout"], "2", "{}", results[1]);
    assert_eq!(text(folder.join("results/out.csv")).trim(), "1042");
    window.leave();
}

/// From an empty folder to a small project: a first program that is wrong, its repair, a table, a figure and a text, and then one more
/// question in another window.
fn an_empty_folder_becomes_a_project() {
    const SEARCH: &str = r#"// The largest Sidon sets in {1, ..., n}: all sums of two elements are different.
#include <cmath>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

std::vector<int> chosen, best;

void extend(int next, int n, std::vector<bool>& differences) {
    if (chosen.size() > best.size()) best = chosen;
    for (int x = next; x <= n; ++x) {
        bool is_free = true;
        for (int y : chosen) is_free = is_free && !differences[x - y];
        if (!is_free) continue;
        for (int y : chosen) differences[x - y] = true;
        chosen.push_back(x);
        extend(x + 1, n, differences);
        chosen.pop_back();
        for (int y : chosen) differences[x - y] = false;
    }
}

int main(int count, char** words) {
    const int most = std::stoi(words[1]);
    std::ofstream table("results/candidates.csv");
    table << "n,size,ratio,set\n";
    for (int n = 1; n <= most; ++n) {
        std::vector<bool> differences(n + 1);
        best.clear();
        extend(1, n, differences);
        table << n << ',' << best.size() << ',' << best.size() / std::sqrt(n) << ',';
        for (int x : best) table << x << ' ';
        table << '\n';
    }
    std::cout << "largest for " << most << ": " << best.size() << '\n'
}
"#;
    const PLOT: &str = r#"import csv
import matplotlib.pyplot as plt

with open("results/candidates.csv", newline="") as file:
    rows = list(csv.DictReader(file))
figure, axes = plt.subplots(figsize=(7, 4))
axes.plot([int(row["n"]) for row in rows], [float(row["ratio"]) for row in rows], marker=".")
axes.axhline(1, color="gray", linestyle="--")
axes.set_xlabel("$n$")
axes.set_ylabel(r"$F(n)/\sqrt{n}$")
figure.savefig("figures/convergence.png", dpi=150)
print(len(rows), "values")
"#;
    const TEXT: &str = "# Sidon sets\n\nFor $n \\le 30$, `experiments/search.cpp` has tried all sets. The values are in `results/candidates.csv`.\n\n\
        ![F(n)/√n](figures/convergence.png)\n\nThat $F(n)/\\sqrt n \\to 1$ is a theorem. These numbers do not prove it.\n";
    const OUT: &str = "results/candidates.csv";
    let search = |most: &str| run("experiments/search.cpp", &[most], &[], &[OUT]);
    let world = super::cpp::equipped(scripted(move |question, results| match (question, results.len()) {
        ("go further", 0) => search("36"),
        ("go further", _) => say_so("Now it goes up to 36."),
        (_, 0) => write("experiments/search.cpp", SEARCH, ""),
        (_, 1) => search("30"),
        (_, 2) => call(
            "edit_file",
            json!({"path": "experiments/search.cpp", "revision": results[0]["revision"],
                "changes": [{"old": "best.size() << '\\n'\n}", "new": "best.size() << '\\n';\n}"}]}),
        ),
        (_, 3) => search("30"),
        (_, 4) => write("experiments/plot.py", PLOT, ""),
        (_, 5) => match run("experiments/plot.py", &[], &[OUT], &["figures/convergence.png"]) {
            Next::Call(tool, mut arguments) => {
                (arguments["packages"], arguments["seconds"]) = (json!(["matplotlib"]), json!(120));
                Next::Call(tool, arguments)
            }
            other => other,
        },
        (_, 6) => write("research.md", TEXT, ""),
        _ => say_so("The summary is in research.md."),
    }));
    let link = super::packages::link(&world);
    let done = world.lemma(&["packages", "add", "matplotlib"]).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let folder = folder(&world, "Sidon sets", &[]);
    let mut window = at(&world, &folder, Some("remember that for"));
    window.send("Investigate how large a Sidon set in 1 to n can be.");
    window.until("the whole project", |window| {
        window.terminal.text().contains("The summary is in research.md.") && window.place().is_some()
    });
    let seen = results(&world);
    assert_eq!(seen[1]["status"], "not_compiled", "{}", seen[1]);
    assert_eq!(seen[3]["stdout"].as_str().map(str::trim), Some("largest for 30: 7"), "{}", seen[3]);
    assert_eq!(seen[5]["stdout"].as_str().map(str::trim), Some("30 values"), "{}", seen[5]);
    let table = text(folder.join(OUT));
    assert!(table.lines().count() == 31 && table.contains("\n7,4,"), "{table}");
    assert!(fs::read(folder.join("figures/convergence.png")).unwrap().starts_with(b"\x89PNG"));
    assert_eq!(text(folder.join("research.md")), TEXT);
    println!("{}", window.terminal.text());
    window.leave();

    let project = [
        "experiments/",
        "experiments/plot.py",
        "experiments/search.cpp",
        "figures/",
        "figures/convergence.png",
        "research.md",
        "results/",
        OUT,
    ];
    assert_eq!(all(&folder), project);
    // Nobody asks about this folder again, and a program from before is there to go on with.
    let mut window = at(&world, &folder, None);
    window.send("go further");
    sees(&mut window, "Now it goes up to 36.");
    assert_eq!(text(folder.join(OUT)).lines().count(), 37);
    window.send("/undo");
    window.asks("Take back what the last question that changed something has done?");
    choose(&mut window, "take it back");
    sees(&mut window, "as before results/candidates.csv");
    assert_eq!(text(folder.join(OUT)), table);
    window.leave();
    assert_eq!(all(&folder), project);
    fs::remove_dir(link).unwrap();
}
