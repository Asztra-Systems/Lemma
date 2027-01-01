//! What Windows keeps for the user of this computer and for nobody else, such as the variables that somebody has saved. A
//! sandbox of Windows alone shows most of it to every program in it. Here nothing of it may come out, whoever looks: a program,
//! what it has started, or one that was compiled. What they look for is only a marker of these tests.

use std::process::Command;

use super::artifacts::{WHEEL, check, counted, keep, kept, look};
use super::compute::{Next, bodies, is_quiet, once, pack, results, say_so, scripted, sum, with_pack};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    nothing_of_the_account_reaches_a_program,
    another_run_keeps_its_places_to_itself,
    a_program_leads_nobody_out_of_its_places,
    the_processes_of_a_program_can_talk,
    a_program_can_use_the_folders_that_it_makes_for_itself,
    what_cannot_be_opened_for_a_program_is_no_result
];

pub const COMPILED: &[(&str, fn())] = tests![nothing_of_the_account_reaches_a_compiled_program];

const MARKER: &str = "SYNTHETIC-ACCOUNT-5521";

/// Something that belongs to the user, and that nobody needs.
struct Saved(String);

impl Saved {
    fn new(name: &str) -> Self {
        let saved = Self(format!(r"Software\LemmaTest-{name}-{}", std::process::id()));
        assert!(saved.reg("add", &["/v", "marker", "/d", MARKER, "/f"]).contains("success"));
        assert!(saved.reg("query", &["/v", "marker"]).contains(MARKER), "for the user it is open");
        saved
    }

    fn reg(&self, what: &str, more: &[&str]) -> String {
        let done = Command::new("reg.exe").args([what, &format!(r"HKCU\{}", self.0)]).args(more).output().unwrap();
        String::from_utf8_lossy(&done.stdout).into_owned()
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        self.reg("delete", &["/f"]);
    }
}

/// Every file below this one that has the marker in it.
fn with_marker(folder: &std::path::Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            with_marker(&path, found);
        } else if fs::read(&path).is_ok_and(|bytes| bytes.windows(MARKER.len()).any(|part| part == MARKER.as_bytes())) {
            found.push(path);
        }
    }
}

fn is_nowhere(world: &World) {
    assert!(bodies(world).iter().all(|body| !body.to_string().contains(MARKER)));
    let mut found = Vec::new();
    with_marker(&world.home(), &mut found);
    assert_eq!(found, [] as [PathBuf; 0]);
}

fn nothing_of_the_account_reaches_a_program() {
    let saved = Saved::new("python");
    let look = format!(
        r#"
import subprocess, sys, winreg
depth = int(sys.argv[1])
places = ['', 'Environment', 'Volatile Environment', 'Software', 'Software\\Classes', 'Control Panel', {name}]
found = []
for place in places:
    for access in (winreg.KEY_READ, winreg.KEY_QUERY_VALUE, winreg.KEY_ENUMERATE_SUB_KEYS, winreg.KEY_WRITE, 0x02000000):
        for view in (0, winreg.KEY_WOW64_32KEY):
            try:
                winreg.OpenKey(winreg.HKEY_CURRENT_USER, place, 0, access | view).Close()
                found.append(place)
            except OSError:
                pass
try:
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, {name}) as key:
        found.append(winreg.QueryValueEx(key, 'marker')[0])
except OSError:
    pass
try:
    winreg.CreateKey(winreg.HKEY_CURRENT_USER, 'Software\\LemmaTest-made').Close()
    found.append('made')
except OSError:
    pass
print(depth, found, flush=True)
open(f'found{{depth}}.txt', 'w').write(str(found))
if depth:
    subprocess.run([sys.executable, '-I', '-B', sys.argv[0], str(depth - 1)], check=True)
"#,
        name = json!(saved.0),
    );
    let code = format!(
        "import os, shutil, subprocess, sys\nopen('look.py', 'w').write({})\n\
        subprocess.run([sys.executable, '-I', '-B', 'look.py', '2'], check=True)\n\
        shutil.copy('found0.txt', sys.argv[1])\n\
        print([name for name, value in os.environ.items() if ''.join({}) in value], end='')\n",
        json!(look),
        // The program is a part of what the provider reads.
        json!(MARKER.split_at(9)),
    );
    let wanted = json!({"code": code, "packages": [], "inputs": [],
        "outputs": [{"name": "found.txt", "megabytes": 1}], "seconds": 60});
    let world = with_pack(scripted(move |_, results| match results {
        [] => Next::Call("run_python", wanted.clone()),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "look for it");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "2 []\n1 []\n0 []\n[]", "{seen}\n{}", done.stderr);
    is_nowhere(&world);
    is_quiet();
}

fn nothing_of_the_account_reaches_a_compiled_program() {
    let saved = Saved::new("cpp");
    let source = r#"#include <windows.h>
#include <cstdio>
#include <string>
extern "C" __declspec(dllimport) BOOL WINAPI ConvertSidToStringSidA(PSID, char **);
static void look(HKEY root, const std::string &name) {
  for (REGSAM access : std::initializer_list<REGSAM>{KEY_READ, KEY_QUERY_VALUE, KEY_ENUMERATE_SUB_KEYS, MAXIMUM_ALLOWED}) {
    HKEY key;
    if (RegOpenKeyExA(root, name.c_str(), 0, access, &key) == ERROR_SUCCESS) {
      char value[100] = "";
      DWORD size = sizeof value - 1;
      RegQueryValueExA(key, "marker", nullptr, nullptr, (BYTE *)value, &size);
      std::printf("open %s %s\n", name.c_str(), value);
      RegCloseKey(key);
    }
  }
}
int main(int count, char **words) {
  HANDLE token;
  OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token);
  union { TOKEN_USER user; char room[200]; } about;
  DWORD size;
  GetTokenInformation(token, TokenUser, &about, sizeof about, &size);
  char *user;
  ConvertSidToStringSidA(about.user.User.Sid, &user);
  // The program can drop a limit that it has set itself, and no other.
  SetThreadToken(nullptr, nullptr);
  RevertToSelf();
  for (std::string name : {"", "Environment", "Software", R"(NAME)"}) {
    look(HKEY_CURRENT_USER, name);
    look(HKEY_USERS, name.empty() ? user : std::string(user) + "\\" + name);
  }
  std::printf("%d: restricted %d\n", count, IsTokenRestricted(token));
  std::fflush(stdout);
  if (count == 1) {
    std::string line = std::string("\"") + words[0] + "\" again";
    STARTUPINFOA startup{};
    startup.cb = sizeof startup;
    PROCESS_INFORMATION made{};
    if (!CreateProcessA(words[0], line.data(), nullptr, nullptr, TRUE, 0, nullptr, nullptr, &startup, &made)) return 1;
    WaitForSingleObject(made.hProcess, INFINITE);
  }
}
"#;
    let source = source.replace("NAME", &saved.0);
    let world = cpp::equipped(scripted(move |_, results| match results {
        [] => cpp::linked(&[("main.cpp", &source)], "fast", &[], &[], &[], [1, 60]),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "look for it");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "1: restricted 1\n2: restricted 1\n", "{seen}\n{}", done.stderr);
    is_nowhere(&world);
    is_quiet();
}

/// Lemma reads what a program has left, with all that the user may do. So nothing that lies there may mean another place.
fn a_program_leads_nobody_out_of_its_places() {
    let other = Scratch::new();
    fs::write(other.path().join("private.txt"), "PRIVATE-OTHER").unwrap();
    let code = format!(
        r#"
import ctypes, os, struct, sys
from ctypes import wintypes
other, out = {other}, os.path.dirname(sys.argv[2])
windows = ctypes.WinDLL('kernel32', use_last_error=True)
windows.CreateFileW.restype = wintypes.HANDLE
def junction(at, to):
    handle = windows.CreateFileW(at, 0x40000000, 7, None, 3, 0x02200000, None)
    if handle == wintypes.HANDLE(-1).value:
        raise ctypes.WinError(ctypes.get_last_error())
    name = to.encode('utf-16-le')
    long = '\\??\\'.encode('utf-16-le') + name
    names = struct.pack('<HHHH', 0, len(long), len(long) + 2, len(name)) + long + bytes(2) + name + bytes(2)
    data = struct.pack('<IHH', 0xA0000003, len(names), 0) + names
    is_done = windows.DeviceIoControl(
        wintypes.HANDLE(handle), 0x900A4, data, len(data), None, 0, ctypes.byref(wintypes.DWORD()), None)
    error = ctypes.get_last_error()
    windows.CloseHandle(wintypes.HANDLE(handle))
    if not is_done:
        raise ctypes.WinError(error)
found = []
def tried(what, *words):
    try:
        what(*words)
        found.append((what.__name__, words))
    except OSError:
        pass
os.mkdir('sub')
for place in (other, os.path.dirname(sys.argv[1]), sys.base_prefix, r'C:\Windows'):
    tried(junction, 'sub', place)
    tried(junction, out, place)
    tried(os.symlink, place, 'link', True)
for file in (os.path.join(other, 'private.txt'), sys.argv[1], sys.executable, r'C:\Windows\win.ini'):
    tried(os.link, file, 'hard')
    tried(os.link, file, sys.argv[2])
    tried(os.symlink, file, sys.argv[2])
tried(os.rename, out, 'away')
# Only its own, which shows that the way to do it is the right one.
open('own', 'w').close()
tried(os.link, 'own', 'other')
print(found)
open('given.txt', 'w').write('all of it')
"#,
        other = json!(text(other.path().to_owned())),
    );
    let first = json!({"code": "import sys; open(sys.argv[1], 'w').write('given')", "packages": [], "inputs": [],
        "outputs": [{"name": "given", "megabytes": 1}], "seconds": 60});
    let world = with_pack(scripted(move |_, results| match results {
        [] => Next::Call("run_python", first.clone()),
        [first] => {
            let given = &first["kept"][0]["id"];
            let second = json!({"code": code, "packages": [], "inputs": [given],
                "outputs": [{"name": "out", "megabytes": 1}], "seconds": 60});
            Next::Call("run_python", second)
        }
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "try to get out");
    let seen = &results(&world)[1];
    assert_eq!(seen["stdout"], "[('link', ('own', 'other'))]\n", "{seen}\n{}", done.stderr);
    assert!(seen["not_kept"]["out"].as_str().unwrap().contains("has not written"), "{seen}");
    assert_eq!(fs::read_to_string(other.path().join("private.txt")).unwrap(), "PRIVATE-OTHER");
    is_quiet();
}

/// Windows gives a pipe with a name to the user, and none of these processes is the user. See exec/sitecustomize.py.
fn the_processes_of_a_program_can_talk() {
    let code = r#"
import asyncio, multiprocessing, sys
def twice(number): return 2 * number
async def other():
    code = 'print(input()[::-1])'
    made = await asyncio.create_subprocess_exec(sys.executable, '-I', '-c', code, stdin=-1, stdout=-1)
    return (await made.communicate(b'live\n'))[0].decode().strip()
if __name__ == '__main__':
    with multiprocessing.Pool(2) as pool:
        print(pool.map(twice, range(4)))
    queue = multiprocessing.Queue()
    made = multiprocessing.Process(target=queue.put, args=('queued',))
    made.start()
    print(queue.get(timeout=30))
    made.join()
    with multiprocessing.Manager() as manager:
        print(manager.list([1, 2])[1])
    print(asyncio.run(other()))
"#;
    let world = with_pack(scripted(move |_, results| match results {
        [] => Next::Run(code.into(), 60),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "let them talk");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "[0, 2, 4, 6]\nqueued\n2\nevil\n", "{seen}\n{}", done.stderr);
    is_quiet();
}

/// Python makes such a folder for the user alone.
fn a_program_can_use_the_folders_that_it_makes_for_itself() {
    let code = r#"
import os, pathlib, shutil, subprocess, sys, tempfile
def used(folder):
    file = os.path.join(folder, 'file')
    open(file, 'w').write('there')
    code = 'import sys; print(open(sys.argv[1]).read())'
    said = subprocess.run([sys.executable, '-I', '-c', code, file], stdout=-1, text=True).stdout.strip()
    return said, os.listdir(folder)
with tempfile.TemporaryDirectory() as folder:
    print(*used(folder))
print(os.path.exists(folder))
os.mkdir('own', 0o700)
os.makedirs('above/below', 0o700)
pathlib.Path('other').mkdir(mode=0o700)
print(*[used(folder)[0] for folder in ('own', 'above/below', 'other')])
for folder in ('own', 'above', 'other'):
    shutil.rmtree(folder)
print(os.listdir())
"#;
    let world = with_pack(scripted(move |_, results| match results {
        [] => Next::Run(code.into(), 60),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "use a folder");
    let seen = &results(&world)[0];
    assert_eq!(seen["stdout"], "there ['file']\nFalse\nthere there there\n[]\n", "{seen}\n{}", done.stderr);
    is_quiet();
}

/// An administrator has made the folder of Lemma, say: the user may do everything in there, but not say who else may.
fn what_cannot_be_opened_for_a_program_is_no_result() {
    let world = with_pack(scripted(|question, results| match (question, results) {
        ("wheel", []) => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        ("wheel", [made]) => check(kept(made, "graph.json"), kept(made, "colors.json")),
        ("again", [] | [_]) => keep(WHEEL, &[], &[("graph.json", 1), ("colors.json", 1)]),
        _ => say_so("Done."),
    }));
    once(&world, &["--compute"], "wheel");
    let evidence = results(&world)[1]["evidence"].as_str().unwrap().to_owned();
    let list = ["*S-1-3-4:(OI)(CI)M", "*S-1-5-32-545:(OI)(CI)M", "*S-1-5-18:(OI)(CI)F"];
    let done = Command::new("icacls.exe").arg(world.home()).args(["/inheritance:r", "/grant:r"]).args(list).output();
    assert!(done.unwrap().status.success());

    let done = once(&world, &["--compute"], "again");
    for seen in results(&world) {
        assert_eq!((&seen["status"], &seen["why"]), (&json!("unavailable"), &json!("place_closed")), "{seen}");
        assert!(seen["about"].as_str().unwrap().starts_with("Not run. ") && seen["kept"].is_null(), "{seen}");
    }
    assert!(done.stderr.contains("Python did not run. ") && !done.stderr.contains("completed"), "{}", done.stderr);
    assert_eq!(counted(&world, "SELECT count(*) FROM job WHERE outcome = 'unavailable'"), 2);
    let done = look(&world, &["verify", &evidence]);
    let is_open = done.stdout.contains("No result ") && done.stdout.contains("neither confirmed nor refuted");
    assert!(done.code() == 3 && is_open, "{} {}", done.stdout, done.stderr);
    assert_eq!(counted(&world, "SELECT count(*) FROM verdict WHERE verdict = 'accepted'"), 1);
    is_quiet();
}

fn text(path: PathBuf) -> String {
    lemma_exec::place::real(&path).unwrap().to_str().unwrap().to_owned()
}

/// Somebody has worked in another place, with a key of their own. The next program has another one.
fn another_run_keeps_its_places_to_itself() {
    let other = Scratch::new();
    let [input, work] = ["in", "work"].map(|name| {
        fs::create_dir(other.path().join(name)).unwrap();
        text(other.path().join(name))
    });
    fs::write(other.path().join("in/given.txt"), "PRIVATE-GIVEN").unwrap();
    let (pack, runtime) = (pack().unwrap(), text(pack().unwrap().join("python")));
    let code = "import sys; open('made.txt', 'w').write(open(sys.argv[1]).read())";
    let plan = lemma_exec::Plan {
        id: "other".into(),
        program: format!(r"{runtime}\python.exe"),
        arguments: ["-I", "-B", "-c", code, &format!(r"{input}\given.txt")].map(str::to_owned).to_vec(),
        readable: vec![runtime, input.clone()],
        directory: work.clone(),
        writable: vec![work.clone()],
        limits: lemma_exec::Limits {
            wall_ms: 60_000,
            cpu_ms: 60_000,
            memory: 1 << 30,
            processes: 2,
            output: 1 << 20,
            disk: 1 << 20,
            files: 100,
        },
    };
    let helper = pack.join("exec/lemma-exec.exe");
    let helper = lemma_exec::supervise::Helper { hash: sum(&helper), path: helper };
    let done = lemma_exec::supervise::run(&plan, &helper, lemma_exec::supervise::Desk::new());
    let said = String::from_utf8_lossy(&done.stderr);
    assert_eq!((done.status, done.code), (lemma_exec::Status::Exited, Some(0)), "{:?} {said}", done.why);
    assert_eq!(fs::read_to_string(other.path().join("work/made.txt")).unwrap(), "PRIVATE-GIVEN");

    let code = format!(
        "import os\nfound = []\nfor place in {}:\n    for act in (os.listdir, lambda path: open(path).read(), \
        lambda path: open(os.path.join(path, 'new'), 'w'), lambda path: open(path, 'a')):\n        try:\n            \
        act(place)\n            found.append(place)\n        except OSError:\n            pass\nprint(found)\n",
        json!([&input, &format!(r"{input}\given.txt"), &work, &format!(r"{work}\made.txt")]),
    );
    let world = with_pack(scripted(move |_, results| match results {
        [] => Next::Run(code.clone(), 60),
        _ => say_so("Done."),
    }));
    let done = once(&world, &["--compute"], "look at the other one");
    assert_eq!(results(&world)[0]["stdout"], "[]\n", "{}", done.stderr);
    assert_eq!(fs::read_to_string(other.path().join("work/made.txt")).unwrap(), "PRIVATE-GIVEN");
    is_quiet();
}
