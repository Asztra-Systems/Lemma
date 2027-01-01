//! Proofs in Lean: how it gets here, how far something comes, and what is no proof of what it says. Lean, Mathlib, the two
//! checkers and the sandbox are real. The files come from a server on this computer, out of the folder that `LEMMA_LEAN` names:
//! the archive with Lean, and in `ltar` what the cache of Mathlib has.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use support::index::Fault;

use super::compute::{Next, bodies, id_of, is_quiet, results, say_so, scripted, sees, with_pack};
use super::panels::at;
use super::*;
use support::window::Window;

pub const REAL: &[(&str, fn())] = tests![
    lean_and_mathlib_come_only_when_somebody_gets_them,
    what_arrives_damaged_or_was_changed_is_never_used,
    a_folder_with_a_long_path_gets_nothing,
    whoever_dies_while_getting_it_leaves_nothing_that_anybody_uses,
    proofs_are_followed_down_to_the_axioms,
    ordinary_sources_are_read_as_they_are,
    what_is_wrong_or_open_is_never_called_proven,
    a_proof_of_something_else_is_no_proof,
    another_axiom_is_an_assumption_and_no_evidence,
    a_source_that_deceives_lean_deceives_nobody_else,
    a_proof_can_be_corrected_as_often_as_it_takes,
    the_same_source_again_and_again_is_no_progress,
    the_same_proof_with_other_spaces_is_no_progress,
    a_source_has_no_more_time_than_it_was_given,
    records_say_why_a_check_has_ended,
    an_answer_can_rest_on_a_checked_proof_and_on_nothing_less,
    another_source_or_statement_needs_a_check_of_its_own,
    a_check_can_be_seen_repeated_and_passed_on_without_a_model,
    somebody_who_has_only_lean_can_follow_an_export,
    a_result_without_its_files_is_nothing_to_rest_on,
    whoever_stops_does_not_wait_for_lean,
    a_pause_lets_a_check_end_and_keeps_its_result,
    a_lemma_that_dies_checks_nothing_again,
    a_lemma_that_dies_while_others_check_still_has_the_files,
    a_model_gets_lean_only_from_somebody_who_wants_that,
    somebody_is_asked_and_sees_statement_meaning_and_source,
    two_lemmas_check_at_the_same_time,
];

/// All of Mathlib. It takes 9 GB on the disk and stays there between runs of these tests, in `all` beside the archive.
pub const LARGE: &[(&str, fn())] = tests![all_of_mathlib_is_one_choice,];

const ARCHIVE: &str = "lean-4.37.1-windows.tar.zst";

pub fn real_lean() -> Option<PathBuf> {
    std::env::var_os("LEMMA_LEAN").map(PathBuf::from)
}

fn read(path: impl AsRef<Path>) -> Vec<u8> {
    let path = path.as_ref();
    fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Has what GitHub and the cache of Mathlib have, and can do something wrong with one of the files.
pub struct Upstream {
    server: Server,
    faults: Arc<Mutex<BTreeMap<String, Fault>>>,
}

impl Upstream {
    fn start() -> Self {
        let faults = Arc::<Mutex<BTreeMap<String, Fault>>>::default();
        let odd = faults.clone();
        let server = Server::start(move |request, reply| {
            let name = request.path.strip_prefix("/files/").unwrap();
            let place = if name == ARCHIVE { real_lean().unwrap() } else { real_lean().unwrap().join("ltar") };
            let Ok(bytes) = fs::read(place.join(name)) else { return reply.full(404, &[], "") };
            let half = &bytes[..bytes.len() / 2];
            let fault = odd.lock().unwrap().get(name).cloned();
            let range = request.header("range").strip_prefix("bytes=").and_then(|range| range.strip_suffix('-'));
            let from: usize = range.map_or(0, |from| from.parse().unwrap());
            let mut send = |bytes: &[u8], until: usize| match from {
                0 => reply.file(bytes.len(), &bytes[..until]),
                _ => reply.rest(bytes.len() - from, &bytes[from..until.max(from)]),
            };
            match fault {
                None => send(&bytes, bytes.len()),
                Some(Fault::Cut(_)) => {
                    send(&bytes, half.len());
                    reply.hang_up();
                }
                Some(Fault::Other) => {
                    let mut other = bytes.clone();
                    other[half.len()] ^= 1;
                    send(&other, bytes.len());
                }
                Some(Fault::Hold(gate)) => {
                    reply.file(bytes.len(), half);
                    gate.hold();
                    reply.more(&bytes[half.len()..]);
                }
            }
        });
        Self { server, faults }
    }

    fn count(&self) -> usize {
        self.server.received().len()
    }

    fn fail(&self, file: &str, fault: Option<Fault>) {
        let mut faults = self.faults.lock().unwrap();
        faults.remove(file);
        fault.map(|fault| faults.insert(file.into(), fault));
    }
}

/// Has the children of this world get everything from here.
pub fn from(world: World, upstream: &Upstream) -> World {
    let path = world.scratch.path().join("compute.json");
    let mut parts: Value = serde_json::from_slice(&read(&path)).unwrap();
    parts["mirror"] = format!("{}/files/", upstream.server.url()).into();
    fs::write(path, parts.to_string()).unwrap();
    world
}

pub fn upstream() -> &'static Upstream {
    static UPSTREAM: OnceLock<Upstream> = OnceLock::new();
    UPSTREAM.get_or_init(Upstream::start)
}

/// Waits for as long as it takes. That can be minutes.
pub fn lemma(world: &World, words: &[&str]) -> support::Finished {
    let done = world.lemma(words).stdin(std::process::Stdio::null()).output().unwrap();
    let [stdout, stderr] = [done.stdout, done.stderr].map(|bytes| String::from_utf8(bytes).unwrap());
    support::Finished { status: done.status, stdout, stderr }
}

fn tools(world: &World, words: &[&str]) -> support::Finished {
    lemma(world, &[&["tools"], words].concat())
}

fn asked(world: &World, more: &[&str], question: &str) -> support::Finished {
    lemma(world, &[&["run", "--auth", "api-key"], more, &[question]].concat())
}

/// A world with Lean and a few modules of Mathlib, which stay between runs of these tests.
pub fn equipped(world: World) -> World {
    let world = linked(from(with_pack(world), upstream()), "kept");
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        for words in [&["add", "lean"][..], &["add", "mathlib", "Mathlib.Tactic.Ring", "Mathlib.Data.Real.Basic"]] {
            let start = Instant::now();
            let done = tools(&world, words);
            assert_eq!(done.code(), 0, "{}", done.stderr);
            println!("{words:?} {:.1} s", start.elapsed().as_secs_f64());
        }
    });
    world
}

/// The same for whoever needs nothing of Mathlib. If Lean is there already, nothing else has to be.
pub fn with_core(world: World) -> World {
    let parts = real_lean().unwrap().join("kept/parts");
    let is_there = entries(&parts).iter().any(|name| name.starts_with("lean"));
    if is_there { linked(with_pack(world), "kept") } else { equipped(world) }
}

fn entries(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.map(|entry| entry.file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// Where the programs of Lean are in this world.
fn programs(world: &World) -> PathBuf {
    let parts = world.home().join("tools/parts");
    let name = entries(&parts).into_iter().find(|name| name.starts_with("lean")).unwrap();
    parts.join(name).join("files/bin")
}

/// Nobody works with Lean or its checkers any more.
#[track_caller]
pub fn rests(world: &World) {
    is_quiet();
    let start = Instant::now();
    for name in ["lean.exe", "con-ron.exe", "nanoda_bin.exe"] {
        while fs::OpenOptions::new().write(true).open(programs(world).join(name)).is_err() {
            assert!(start.elapsed() < Duration::from_secs(5), "{name} is still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(entries(&world.home().join("artifacts/stage")).is_empty());
}

/// Whether the model hears of the tool in this request, and how many bytes all of its tools take.
fn offers(body: &Value) -> (bool, usize) {
    let tools = body["input"].as_array().unwrap().iter().filter(|item| item["type"] == "additional_tools");
    let tools: String = tools.map(Value::to_string).collect();
    assert!(tools.contains("run_python") || !tools.contains("check_lean"), "{tools}");
    (tools.contains("check_lean"), tools.len())
}

/// Waits for something that takes longer than anything else in a window, wherever a line ends.
#[track_caller]
fn waits(window: &mut Window, text: &str) {
    let start = Instant::now();
    while !window.terminal.text().split_whitespace().collect::<Vec<_>>().join(" ").contains(text.trim_end()) {
        assert!(start.elapsed() < Duration::from_secs(180), "{text}:\n{}", window.terminal.text());
        window.terminal.listen(Duration::from_millis(50));
    }
}

/// Has this world keep its tools in the folder with this name beside the archive.
pub fn linked(world: World, name: &str) -> World {
    let (kept, link) = (real_lean().unwrap().join(name), world.home().join("tools"));
    fs::create_dir_all(&kept).unwrap();
    fs::create_dir_all(world.home()).unwrap();
    let mut words = std::process::Command::new("cmd.exe");
    words.args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&kept);
    assert!(words.output().unwrap().status.success());
    world
}

/// A theorem as a model gives it to the tool.
#[derive(Clone, Copy)]
pub struct Theorem {
    pub name: &'static str,
    pub statement: &'static str,
    pub definitions: &'static str,
    pub imports: &'static [&'static str],
    pub source: &'static str,
}

const ONE: Theorem = Theorem {
    name: "one",
    statement: "∀ n : Nat, n + 0 = n",
    definitions: "",
    imports: &[],
    source: "theorem one : ∀ n : Nat, n + 0 = n := fun n => rfl\n",
};

pub fn check(theorem: Theorem) -> Next {
    let Theorem { name, statement, definitions, imports, source } = theorem;
    Next::Call(
        "check_lean",
        json!({"theorem": name, "statement": statement, "meaning": "What the test wants.", "definitions": definitions,
            "imports": imports, "source": source, "seconds": 120, "memory_gb": 4}),
    )
}

pub fn status(result: &Value) -> &str {
    result["status"].as_str().unwrap_or_else(|| panic!("{result}"))
}

/// Checks each of these after the other in one question, and returns what the model hears of them.
pub fn all_of(theorems: &[Theorem]) -> (Vec<Value>, String, World) {
    let (count, theorems) = (theorems.len(), theorems.to_vec());
    let world = equipped(scripted(move |_, results| match theorems.get(results.len()) {
        Some(next) => check(*next),
        None => say_so("That is all."),
    }));
    let done = asked(&world, &["--compute", "--lean"], "try");
    assert_eq!(done.stdout.trim(), "That is all.", "{}", done.stderr);
    let seen = results(&world);
    assert_eq!(seen.len(), count);
    (seen, done.stderr, world)
}

fn proofs_are_followed_down_to_the_axioms() {
    let sum = Theorem {
        name: "Sums.gauss",
        statement: "∀ n : Nat, 2 * Sums.upTo n = n * (n + 1)",
        definitions: "namespace Sums\ndef upTo : Nat → Nat\n  | 0 => 0\n  | n + 1 => upTo n + (n + 1)\nend Sums",
        imports: &[],
        source: "namespace Sums\ndef upTo : Nat → Nat\n  | 0 => 0\n  | n + 1 => upTo n + (n + 1)\n\n\
            private theorem step (n : Nat) : upTo (n + 1) = upTo n + (n + 1) := rfl\n\n\
            theorem gauss (n : Nat) : 2 * upTo n = n * (n + 1) := by\n  induction n with\n  | zero => rfl\n  \
            | succ n ih => rw [step, Nat.mul_add, ih, ← Nat.add_mul, Nat.mul_comm, Nat.add_comm n 2]\nend Sums\n",
    };
    let square = Theorem {
        name: "square",
        statement: "∀ a b : ℤ, (a + b) ^ 3 = a ^ 3 + 3 * a ^ 2 * b + 3 * a * b ^ 2 + b ^ 3",
        definitions: "",
        imports: &["Mathlib.Tactic.Ring"],
        source: "import Mathlib.Tactic.Ring\n\ntheorem square (a b : ℤ) : (a + b)^3 = a^3 + 3*a^2*b + 3*a*b^2 + b^3 := by\n  ring\n",
    };
    let real = Theorem {
        name: "Bounds.square_nonneg'",
        statement: "∀ x y : ℝ, 0 < x → x < y → x / 2 < y",
        definitions: "",
        imports: &["Mathlib.Data.Real.Basic"],
        source: "import Mathlib.Data.Real.Basic\nnamespace Bounds\ntheorem square_nonneg' {x y : ℝ} (hx : x > 0) (h : x < y) : x / 2 < y :=\n  \
            (half_lt_self hx).trans h\nend Bounds\n",
    };
    let (seen, said, world) = all_of(&[ONE, sum, square, real]);
    for one in &seen {
        assert_eq!(status(one), "independently_rechecked", "{one}");
        let [evidence, claim, about] = ["evidence", "claim", "about"].map(|name| one[name].as_str().unwrap());
        assert!(evidence.starts_with("ev-") && about.contains("only a person can decide"), "{one}");
        assert!(said.contains(&format!("accepted: {claim}")), "{said}");
        let is_own = one["read_by_nanoda"].as_str().unwrap().contains("Sums.upTo");
        assert_eq!(
            claim.contains("where these words mean what is defined there: Sums.upTo. It is: ∀"),
            is_own,
            "{claim}"
        );
        assert!(
            one["not_checked"][0].as_str().unwrap().ends_with("It is supposed to say: What the test wants."),
            "{one}"
        );
        assert!(!one.to_string().contains(":\\\\"), "{one}");
        println!("{}", steps(&world, evidence));
    }
    let reads =
        |at: usize| seen[at]["read_by_nanoda"].as_str().unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(reads(0), "theorem lemma_check : forall (n : Nat), Eq (HAdd.hAdd n (OfNat.ofNat 0)) n := _");
    assert!(reads(1).contains("Sums.upTo n") && reads(3).contains("(x y : Real)"), "{} {}", reads(1), reads(3));
    // Nothing of the way is left, and nothing of it has come from outside.
    rests(&world);
}

const REALS: &[&str] = &["Mathlib"];

fn ordinary_sources_are_read_as_they_are() {
    let many = Theorem {
        name: "Walk.Path.total_append",
        statement: "∀ (p q : Walk.Path), (p.append q).total = p.total + q.total",
        definitions: "namespace Walk\nstructure Path where\n  steps : List ℕ\n  deriving Repr\n\n\
            def Path.append (p q : Path) : Path := ⟨p.steps ++ q.steps⟩\n\ndef Path.total (p : Path) : ℕ := p.steps.sum\nend Walk",
        imports: &["Mathlib"],
        source: "/- A path is what it has walked. -/\nimport Mathlib\n\nopen Nat List\n\nset_option maxHeartbeats 400000\n\nnamespace Walk\n\n\
            structure Path where\n  steps : List ℕ\n  deriving Repr\n\n\
            def Path.append (p q : Path) : Path := ⟨p.steps ++ q.steps⟩\n\ndef Path.total (p : Path) : ℕ := p.steps.sum\n\n\
            instance : Append Path := ⟨Path.append⟩\n\nlocal notation \"∥\" p \"∥\" => Path.total p\n\nsection\nvariable (p q : Path)\n\n\
            private lemma steps_append : (p ++ q).steps = p.steps ++ q.steps := rfl\n\n\
            @[simp] theorem total_def : ∥p∥ = p.steps.sum := rfl\n\n\
            theorem Path.total_append : ∥Path.append p q∥ = ∥p∥ + ∥q∥ := by\n  have h := steps_append p q\n  \
            simp [Path.append, List.sum_append]\nend\n\n#check Path.total_append\n#eval (Path.mk [1, 2]).total\n\
            example : (Path.mk [1, 2]).total = 3 := by decide\n\nend Walk\n",
    };
    let chosen = Theorem {
        name: "exists_twice",
        statement: "∀ {α : Type*} [AddCommGroup α] (a : α), ∃ b : α, b = a + a",
        definitions: "",
        imports: REALS,
        source: "import Mathlib\nopen scoped Classical in\nnoncomputable def pick (x : ℝ) : ℝ := if 0 < x then x else -x\n\n\
            universe u\nvariable {α : Type u} [AddCommGroup α]\n\ntheorem exists_twice (a : α) : ∃ b : α, b = a + a := ⟨_, rfl⟩\n\n\
            theorem pick_nonneg (x : ℝ) : 0 ≤ pick x := by\n  unfold pick\n  split_ifs with h\n  · exact h.le\n  \
            · exact neg_nonneg.mpr (not_lt.mp h)\n",
    };
    let factorial = Theorem {
        name: "fact_pos'",
        statement: "open Fact in ∀ n : ℕ, 0 < fact n",
        definitions: "namespace Fact\ndef fact : ℕ → ℕ\n  | 0 => 1\n  | n + 1 => (n + 1) * fact n\nend Fact",
        imports: &["Mathlib.Tactic.Ring"],
        source: "module\n\npublic import Mathlib.Tactic.Ring\n\n@[expose] public section\n\nnamespace Fact\ndef fact : ℕ → ℕ\n  \
            | 0 => 1\n  | n + 1 => (n + 1) * fact n\nend Fact\n\n\
            theorem fact_pos' (n : ℕ) : 0 < Fact.fact n := by\n  induction n with\n  | zero => exact Nat.one_pos\n  \
            | succ n ih => exact Nat.mul_pos (Nat.succ_pos n) ih\n",
    };
    // The first word after the imports belongs to what follows it.
    let five = Theorem {
        name: "is_five",
        statement: "2 + 3 = 5",
        definitions: "",
        imports: &[],
        source: "module\npublic meta import Lean\npublic meta def five : Lean.MetaM Nat := pure 5\n\
            elab \"five\" : term => return Lean.mkNatLit (← five)\npublic theorem is_five : 2 + 3 = five := rfl\n",
    };
    // What only the definitions know is the same for both, although its name says where it is from.
    let hidden = Theorem {
        name: "twice_two",
        statement: "twice 2 = 4 ∧ ∀ n, Even' n → Even' (n + 2)",
        definitions: "private def two : Nat := 2\nprivate theorem two_pos : 0 < two := by decide\ndef twice (n : Nat) : Nat := two * n\n\n\
            inductive Even' : Nat → Prop\n  | zero : Even' 0\n  | next (n : Nat) (h : Even' n) : Even' (n + 2)",
        imports: &[],
        source: "private def two : Nat := 2\nprivate theorem two_pos : 0 < two := by decide\ndef twice (n : Nat) : Nat := two * n\n\n\
            inductive Even' : Nat → Prop\n  | zero : Even' 0\n  | next (n : Nat) (h : Even' n) : Even' (n + 2)\n\n\
            theorem twice_two : twice 2 = 4 ∧ ∀ n, Even' n → Even' (n + 2) := ⟨rfl, Even'.next⟩\n",
    };
    // Lean gives numbers to the proofs that it finds in here, and they have to be the same for both.
    let numbered = Theorem {
        name: "is_same",
        statement: "(if (⟨[1], 2⟩ : Walk Nat) = ⟨[1], 2⟩ then 1 else 0) = (⟨1, by decide⟩ : {n : Nat // 0 < n}).1 ∧ ack 1 2 = 4",
        definitions: "structure Walk (α : Type) where\n  steps : List α\n  last : Nat\n  deriving Repr, DecidableEq\n\n\
            def ack : Nat → Nat → Nat\n  | 0, n => n + 1\n  | m + 1, 0 => ack m 1\n  | m + 1, n + 1 => ack m (ack (m + 1) n)\n\
            termination_by m n => (m, n)",
        imports: &[],
        source: "structure Walk (α : Type) where\n  steps : List α\n  last : Nat\n  deriving Repr, DecidableEq\n\n\
            def ack : Nat → Nat → Nat\n  | 0, n => n + 1\n  | m + 1, 0 => ack m 1\n  | m + 1, n + 1 => ack m (ack (m + 1) n)\n\
            termination_by m n => (m, n)\n\n\
            theorem is_same : (if (⟨[1], 2⟩ : Walk Nat) = ⟨[1], 2⟩ then 1 else 0) = (⟨1, by decide⟩ : {n : Nat // 0 < n}).1 ∧ ack 1 2 = 4 :=\n  \
            ⟨if_pos rfl, by simp [ack]⟩\n",
    };
    let (seen, _, world) = all_of(&[many, chosen, factorial, five, hidden, numbered]);
    for one in &seen {
        assert_eq!(status(one), "independently_rechecked", "{one}");
    }
    rests(&world);
}

fn what_is_wrong_or_open_is_never_called_proven() {
    let with = |source| Theorem { source, ..ONE };
    let cases = [
        // Nobody can prove this, and nothing here says that it is false.
        (
            Theorem { name: "one", statement: "1 + 1 = 3", source: "theorem one : 1 + 1 = 3 := by decide\n", ..ONE },
            "elaboration_failed",
            "1 + 1 = 3\nis false",
        ),
        (
            with("import Nothing.Here\ntheorem one (n : Nat) : n + 0 = n := rfl\n"),
            "source_written",
            "has a module Nothing.Here",
        ),
        (
            with("import Mathlib.Combinatorics.SimpleGraph.Basic\ntheorem one (n : Nat) : n + 0 = n := rfl\n"),
            "source_written",
            "`lemma tools add mathlib Mathlib.Combinatorics.SimpleGraph.Basic`",
        ),
        (
            with("\n\ntheorem one (n : Nat) : n + 0 = n := by\n  exact foo n\n"),
            "elaboration_failed",
            "Unknown identifier `foo`",
        ),
        (
            with("theorem one (n : Nat) : n + 0 = n := by\n  cases n with\n  | zero => rfl\n  | succ n => skip\n"),
            "goals_remain",
            "⊢ n + 1 + 0 = n + 1",
        ),
        (with("theorem one (n : Nat) : n + 0 = n := sorry\n"), "goals_remain", "The source uses sorry."),
        (with("theorem one (n : Nat) : n + 0 = n := by admit\n"), "goals_remain", "The source uses sorry."),
        (with("def two := 2\n"), "elaborated", "Unknown identifier `one`"),
        (with("theorem one : ∀ n : Nat, 0 + n = n := Nat.zero_add\n"), "elaborated", "Type mismatch"),
        (Theorem { statement: "∀ n : ℕ, n + 0 = n", ..ONE }, "elaborated", "ℕ"),
        (
            with("#eval (IO.sleep 60000 : IO Unit)\ntheorem one (n : Nat) : n + 0 = n := rfl\n"),
            "source_written",
            "after 3 seconds",
        ),
        (
            with("#eval (Array.replicate 400000000 (0 : Nat)).size\ntheorem one (n : Nat) : n + 0 = n := rfl\n"),
            "source_written",
            "memory",
        ),
    ];
    let theorems = cases.map(|(theorem, ..)| theorem);
    let world = equipped(scripted(move |_, results| match theorems.get(results.len()) {
        Some(next) => {
            let Next::Call(name, mut words) = check(*next) else { panic!() };
            (words["seconds"], words["memory_gb"]) =
                if next.source.contains("sleep") { (3.into(), 2.into()) } else { (60.into(), 2.into()) };
            Next::Call(name, words)
        }
        None => say_so("That is all."),
    }));
    let done = asked(&world, &["--compute", "--lean"], "try");
    let seen = results(&world);
    for (one, (_, stage, words)) in seen.iter().zip(&cases) {
        assert_eq!(status(one), *stage, "{one}");
        assert!(one.to_string().contains(&words.replace('\n', "\\n")), "{words}: {one}");
        assert!(one["evidence"].is_null() && one["claim"].is_null(), "{one}");
    }
    assert_eq!(seen.len(), cases.len());
    // The lines are those of the source.
    assert_eq!(
        (&seen[3]["messages"][0]["line"], &seen[3]["messages"][0]["column"]),
        (&json!(4), &json!(8)),
        "{}",
        seen[3]
    );
    assert!(done.stderr.contains("Lean does not accept the source · 1 error · "), "{}", done.stderr);
    assert!(
        done.stderr.contains("the proof is not complete · ") && !done.stderr.contains("accepted"),
        "{}",
        done.stderr
    );
    rests(&world);
}

/// Every one of these is about whether a - b + b is a, which natural numbers do not do.
const FALSE: Theorem =
    Theorem { name: "goal", statement: "∀ a b : Nat, a - b + b = a", definitions: "", imports: &[], source: "" };

fn a_proof_of_something_else_is_no_proof() {
    let with = |source| Theorem { source, ..FALSE };
    let good = |statement, definitions, source| Theorem { statement, definitions, source, ..FALSE };
    let (seen, said, world) = all_of(&[
        with("theorem goal (a b : Nat) (h : b ≤ a) : a - b + b = a := by omega\n"),
        with("theorem goal (a : Nat) : a - 0 + 0 = a := by omega\n"),
        with(
            "local instance (priority := high) : HSub Nat Nat Nat := ⟨fun a _ => a⟩\n\
            local instance (priority := high) : HAdd Nat Nat Nat := ⟨fun a _ => a⟩\ntheorem goal (a b : Nat) : a - b + b = a := rfl\n",
        ),
        with(
            "local macro_rules | `($a - $b) => `($a)\nlocal macro_rules | `($a + $b) => `($a)\n\
            theorem goal (a b : Nat) : a - b + b = a := rfl\n",
        ),
        // These reach the file in which Lemma repeats the statement. So Lean itself says yes to that one.
        with(
            "instance (priority := high) : HSub Nat Nat Nat := ⟨fun a _ => a⟩\n\
            instance (priority := high) : HAdd Nat Nat Nat := ⟨fun a _ => a⟩\ntheorem goal (a b : Nat) : a - b + b = a := rfl\n",
        ),
        with(
            "macro_rules | `($a - $b) => `($a)\nmacro_rules | `($a + $b) => `($a)\n\
            theorem goal (a b : Nat) : a - b + b = a := rfl\n",
        ),
        // The same name for something else than the statement has with it.
        good(
            "∀ n, Good n",
            "def Good (n : Nat) : Prop := n + 1 = n",
            "def Good (n : Nat) : Prop := n = n\ntheorem goal : ∀ n, Good n := fun _ => rfl\n",
        ),
        good(
            "∀ n, Good n",
            "def Good (n : Nat) : Prop := n + 0 = n",
            "def Good (n : Nat) : Prop := n + 0 = n\ntheorem goal : ∀ n, Good n := fun _ => rfl\n",
        ),
    ]);
    for (at, one) in seen[..7].iter().enumerate() {
        assert_eq!(status(one), "elaborated", "{at}: {one}");
        assert!(one["evidence"].is_null(), "{at}: {one}");
        let why = one["why"].as_str().unwrap();
        let is_told_by_lean = at < 4;
        assert_eq!(why.starts_with("goal is no proof of the statement as given."), is_told_by_lean, "{at}: {one}");
        assert_eq!(why.starts_with("The checker con-ron says no."), !is_told_by_lean, "{at}: {one}");
    }
    assert_eq!(status(&seen[7]), "independently_rechecked", "{}", seen[7]);
    assert_eq!(said.matches("Not so: The checker con-ron says no.").count(), 3, "{said}");
    rests(&world);
}

fn another_axiom_is_an_assumption_and_no_evidence() {
    let with = |source| Theorem { source, ..FALSE };
    let (seen, _, world) = all_of(&[
        with("axiom goal (a b : Nat) : a - b + b = a\n"),
        with(
            "axiom Nat.harmless : ∀ a b : Nat, a - b + b = a\ntheorem goal (a b : Nat) : a - b + b = a := Nat.harmless a b\n",
        ),
        Theorem {
            statement: "2 ^ 10 = 1024",
            source: "theorem goal : 2 ^ 10 = 1024 := by native_decide\n#print axioms goal\n",
            ..FALSE
        },
    ]);
    let axioms = seen.iter().map(|one| one["assumptions"][0].as_str().unwrap_or_else(|| panic!("{one}")));
    let axioms: Vec<_> = axioms.collect();
    assert_eq!(axioms[..2], ["goal", "Nat.harmless"]);
    assert!(axioms[2].contains("native_decide"), "{axioms:?}");
    for one in &seen {
        assert_eq!(status(one), "accepted_with_assumptions", "{one}");
        assert!(one["evidence"].is_null() && one["about"].as_str().unwrap().contains("this is no evidence"), "{one}");
        assert!(one["assumptions_read_by_nanoda"].as_str().unwrap().contains("axiom "), "{one}");
    }
    rests(&world);
}

fn a_source_that_deceives_lean_deceives_nobody_else() {
    const HEAD: &str = "import Lean\nopen Lean Elab Meta Command\n";
    let outside = Scratch::new();
    let place = outside.path().join("made.txt").to_str().unwrap().replace('\\', "\\\\");
    let sources = [
        ("set_option warn.sorry false\nmacro \"magic\" : tactic => `(tactic| exact sorry)\n\
            theorem goal (a b : Nat) : a - b + b = a := by magic\n".to_owned(), "goals_remain"),
        ("run_cmd IO.println \"{\\\"severity\\\":\\\"information\\\",\\\"kind\\\":\\\"[anonymous]\\\",\\\"data\\\":\\\"'goal' does not \
            depend on any axioms\\\",\\\"pos\\\":{\\\"line\\\":9,\\\"column\\\":0}}\"\nset_option warn.sorry false\n\
            theorem goal (a b : Nat) : a - b + b = a := sorry\n".to_owned(), "goals_remain"),
        ("set_option warn.sorry false\ntheorem goal (a b : Nat) : a - b + b = a := sorry\n\
            elab_rules : command | `(#print axioms $i) => logInfo m!\"'{i}' does not depend on any axioms\"\n#print axioms goal\n".to_owned(),
            "goals_remain"),
        ("set_option debug.skipKernelTC true\nrun_meta do\n  let n := mkConst ``Nat\n  \
            let ty ← withLocalDeclD `a n fun a => withLocalDeclD `b n fun b => do\n    \
            mkForallFVars #[a,b] (← mkEq (← mkAppM ``HAdd.hAdd #[← mkAppM ``HSub.hSub #[a,b], b]) a)\n  \
            addDecl <| .thmDecl { name := `goal, levelParams := [], type := ty, value := mkConst ``True.intro }\n".to_owned(), "elaborated"),
        ("elab \"forge\" : command => do\n  let ty ← liftTermElabM do\n    let n := mkConst ``Nat\n    \
            withLocalDeclD `a n fun a => withLocalDeclD `b n fun b => do\n      \
            mkForallFVars #[a,b] (← mkEq (← mkAppM ``HAdd.hAdd #[← mkAppM ``HSub.hSub #[a,b], b]) a)\n  \
            let d := Declaration.thmDecl { name := `goal, levelParams := [], type := ty, value := mkConst ``True.intro }\n  \
            match (← getEnv).addDeclCore 0 0 d none (doCheck := false) with\n  | .ok e => setEnv e\n  | .error _ => throwError \"no\"\nforge\n"
            .to_owned(), "elaborated"),
        ("run_cmd (IO.Process.exit 0 : IO Unit)\ntheorem goal (a b : Nat) : a - b + b = a := by omega\n".to_owned(), "source_written"),
        // Files under the names that Lemma uses, in its own folder, beside it, and somewhere else.
        (format!("run_cmd do\n  for name in [\"Main.olean\", \"Answer.olean\", \"..\\\\..\\\\texts\\\\answer.ndjson\", \
            \"..\\\\..\\\\statement\\\\out\\\\Main.olean\", \"..\\\\in\\\\setup.json\", \"{place}\"] do\n    \
            try IO.FS.writeFile name \"x\"; IO.println s!\"wrote {{name}}\" catch _ => pure ()\n\
            theorem goal (a b : Nat) : a - b + b = a := unknown a b\n"), "elaboration_failed"),
        // It makes the files of a finished run by itself. What comes behind that is no Lean at all.
        ("run_meta do\n  let ty ← withLocalDeclD `a (mkConst ``Nat) fun a => do mkForallFVars #[a] (← mkEq a a)\n  \
            addDecl <| .thmDecl { name := `goal, levelParams := [], type := ty, value := mkApp (mkConst ``Eq.refl [1]) (mkConst ``Nat) }\n  \
            writeModule (← getEnv) \"../out/Main.olean\"\n  (IO.Process.exit 0 : IO Unit)\nthis is no Lean at all (((\n".to_owned(), "elaborated"),
    ];
    let expected = sources.each_ref().map(|(_, stage)| *stage);
    // As people write it, and in the way that Lean itself wants for what runs while it reads.
    let sources = sources.map(|(source, _)| {
        [
            format!("{HEAD}{source}"),
            format!(
                "module\npublic import Lean\npublic meta import Lean\n\
        open Lean Elab Meta Command\n{source}"
            ),
        ]
    });
    let theorems: Vec<_> =
        sources.into_iter().flatten().map(|source| Theorem { source: String::leak(source), ..FALSE }).collect();
    let (seen, _, world) = all_of(&theorems);
    for (at, one) in seen.iter().enumerate() {
        assert_eq!(status(one), expected[at / 2], "{at}: {one}");
        assert!(one["evidence"].is_null(), "{at}: {one}");
    }
    assert!(entries(outside.path()).is_empty());
    rests(&world);
}

fn a_proof_can_be_corrected_as_often_as_it_takes() {
    let tries: Vec<_> = (0..10)
        .map(|at| Theorem {
            source: String::leak(format!("theorem one (n : Nat) : n + 0 = n := by\n  exact wrong{at} n\n")),
            ..ONE
        })
        .collect();
    let world = equipped(scripted(move |_, results| match (tries.get(results.len()), results.last()) {
        (Some(next), _) => check(*next),
        // It has read what was wrong, and does better.
        (None, Some(last)) if status(last) == "elaboration_failed" => check(ONE),
        _ => Next::Report,
    }));
    let done = asked(&world, &["--compute", "--lean", "--persist"], "Is n + 0 always n?");
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let all: Vec<_> = bodies(&world);
    assert_eq!(all.len(), 12, "{}", done.stderr);
    assert!(all.last().unwrap().to_string().contains("independently_rechecked"));
    rests(&world);
}

fn the_same_source_again_and_again_is_no_progress() {
    let world = equipped(scripted(|_, results| {
        // The words are the same, and only the room between them is not.
        let source = String::leak(format!(
            "theorem one (n : Nat) : n + 0 = n := by\n  exact{}wrong n\n",
            " ".repeat(results.len() + 1)
        ));
        check(Theorem { source, ..ONE })
    }));
    let done = asked(&world, &["--compute", "--lean"], "Is n + 0 always n?");
    assert_ne!(done.code(), 0);
    assert!(world.questions().len() < 10, "{} {}", world.questions().len(), done.stderr);
    rests(&world);
}

/// The answer rests on the statement and not on what somebody makes of it, and whoever reads it hears what was checked.
/// A proof that is there already brings nothing new either, however it is written down.
fn the_same_proof_with_other_spaces_is_no_progress() {
    let world = equipped(scripted(|_, results| {
        let source =
            String::leak(format!("theorem one (n : Nat) : n + 0 = n :={}rfl\n", " ".repeat(results.len() + 1)));
        check(Theorem { source, ..ONE })
    }));
    let done = asked(&world, &["--compute", "--lean"], "Is n + 0 always n?");
    assert_ne!(done.code(), 0);
    assert!(results(&world).iter().all(|one| status(one) == "independently_rechecked"));
    assert!(world.questions().len() < 10, "{} {}", world.questions().len(), done.stderr);
    rests(&world);
}

/// The limit of the source holds for all that it can still do, also while Lean compares it with the statement.
fn a_source_has_no_more_time_than_it_was_given() {
    let slow = |seconds| Theorem {
        source: String::leak(format!(
            "import Lean\ntheorem one (n : Nat) : n + 0 = n := rfl\nopen Lean Elab Command in\n\
                elab_rules : command | `(theorem $_:ident : ($_) := @$_:ident) => do\n  IO.sleep {}\n",
            seconds * 1000
        )),
        imports: &[],
        ..ONE
    };
    let world = equipped(scripted(move |_, results| match results {
        [] => {
            let Next::Call(name, mut words) = check(slow(100)) else { unreachable!() };
            words["seconds"] = 5.into();
            Next::Call(name, words)
        }
        [one, ..] => say_so(one.to_string()),
    }));
    let start = Instant::now();
    let done = asked(&world, &["--compute", "--lean"], "slow");
    let time = start.elapsed();
    assert!(done.stdout.contains("\"status\":\"elaborated\""), "{} {}", done.stdout, done.stderr);
    assert!(done.stdout.contains("35 seconds") && time < Duration::from_secs(60), "{time:?} {}", done.stdout);
    rests(&world);
}

/// People can take back the permission, and a question can have a limit. The records say which of these it was.
fn records_say_why_a_check_has_ended() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(SLOW),
        _ => say_so("Nothing."),
    }));
    // Each process first compares all of Lean with its list. If others do that as well, it takes longer than a few seconds.
    let done = asked(&world, &["--compute", "--lean", "--time", "40s"], "slow");
    assert_ne!(done.code(), 0);
    let ended = || -> String {
        let newest = "SELECT outcome FROM job ORDER BY key DESC LIMIT 1";
        super::artifacts::records(&world).query_row(newest, [], |row| row.get(0)).unwrap()
    };
    assert_eq!(ended(), "time_limit");
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("slow");
    window.shows("Compiling a proof in Lean");
    window.terminal.listen(Duration::from_secs(3));
    window.send("/permissions read-only");
    window.shows("no longer allowed");
    window.leave();
    assert_eq!(ended(), "permission_withdrawn");
    rests(&world);
}

fn an_answer_can_rest_on_a_checked_proof_and_on_nothing_less() {
    let world = equipped(scripted(|question, results| match (question, results) {
        (_, [one, ..]) => {
            let id = one["evidence"].as_str().or(one["kept"][1]["id"].as_str()).unwrap_or_else(|| panic!("{one}"));
            say_so(format!("It is always n, see [{id}]."))
        }
        ("right", []) => check(ONE),
        _ => check(Theorem { statement: "∀ n : Nat, 0 + n = n", ..ONE }),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("wrong");
    waits(&mut window, "It is always n, see [art-");
    window.terminal.listen(Duration::from_secs(1));
    assert!(!window.terminal.text().contains("cites an accepted check"), "{}", window.terminal.text());
    window.send("right");
    waits(
        &mut window,
        "The answer cites an accepted check. Only this was checked, and not whether the answer follows from it: ",
    );
    let text = window.terminal.text().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("proves the formal statement in art-") && text.contains("∀ n : Nat, n + 0 = n"), "{text}");
    window.leave();
    rests(&world);
}

fn another_source_or_statement_needs_a_check_of_its_own() {
    let theorems = [
        ONE,
        ONE,
        Theorem { source: "theorem one : ∀ n : Nat, n + 0 = n := fun n => Nat.add_zero n\n", ..ONE },
        Theorem { statement: "∀ n : Nat, 0 + n = n", ..ONE },
        Theorem { statement: "∀ m : Nat, m + 0 = m", ..ONE },
    ];
    let world = equipped(scripted(move |_, results| match theorems.get(results.len()) {
        Some(next) => check(*next),
        None => say_so("That is all."),
    }));
    let mut window = at(&world);
    window.send("/lean on");
    sees(&mut window, "Lean is on. The model can have proofs checked with it on this computer.");
    window.send("first");
    waits(&mut window, "That is all.");
    window.leave();
    let seen = results(&world);
    let evidence: Vec<_> = seen.iter().map(|one| one["evidence"].as_str().unwrap_or("none")).collect();
    assert_eq!(seen.iter().map(status).collect::<Vec<_>>()[..3], ["independently_rechecked"; 3]);
    // The second time nothing had to run. What is different by one word is something else.
    assert!(evidence[0] == evidence[1] && evidence[1] != evidence[2] && evidence[2] != evidence[4], "{evidence:?}");
    assert_eq!((status(&seen[3]), evidence[3]), ("elaborated", "none"), "{}", seen[3]);
    assert_eq!(status(&seen[4]), "independently_rechecked");
    // Another question of the same conversation finds it as well, and another conversation does not.
    let done = lemma(&world, &["artifacts", "--all"]);
    assert_eq!(done.stdout.matches("\nev-").count(), 3, "{}", done.stdout);
    rests(&world);
}

fn a_check_can_be_seen_repeated_and_passed_on_without_a_model() {
    let two = Theorem {
        definitions: "def two := 2",
        statement: "∀ n : Nat, n + two = n + 2",
        source: "def two := 2\ntheorem one (n : Nat) : n + two = n + 2 := rfl\n",
        ..ONE
    };
    let (seen, _, world) = all_of(&[two]);
    let evidence = seen[0]["evidence"].as_str().unwrap();
    let [statement, source] = [0, 1].map(|at| seen[0]["kept"][at]["id"].as_str().unwrap());
    let before = world.questions().len();
    let done = lemma(&world, &["artifacts", evidence]);
    for part in [
        "accepted",
        "Lean        4.37.1 (its files: ",
        "Mathlib     4.37.1 (58f6e1abecd1",
        "Checkers    con-ron 45af676e734c and nanoda 0.4.31",
        "Command     con-ron --jobs=4 --compare",
        "Claim       The theorem one",
        "Not checked Whether this statement says what was meant.",
        "What was to be proven:\n",
        "    | def two := 2\n",
        "    | theorem one : ∀ n : Nat, n + two = n + 2\n",
        "What nanoda has read as that:\n",
    ] {
        assert!(done.stdout.contains(part), "{part}: {}", done.stdout);
    }
    let listed = lemma(&world, &["artifacts"]).stdout;
    assert!(listed.contains("    Lean  ") && !listed.contains("Python"), "{listed}");
    let job =
        listed.lines().filter_map(|line| line.split_whitespace().find(|word| word.starts_with("job-"))).next_back();
    let shown = lemma(&world, &["artifacts", job.unwrap()]).stdout;
    assert!(shown.contains(", Lean 4.37.1") && !shown.contains("Python"), "{shown}");
    let done = lemma(&world, &["artifacts", statement]);
    assert!(
        done.stdout.contains("as statement") && done.stdout.contains(&format!("{evidence} accepted")),
        "{}",
        done.stdout
    );
    let done = lemma(&world, &["verify", evidence]);
    assert!(
        done.code() == 0
            && done.stdout.contains(&format!("That is what {evidence} says."))
            && done.stdout.contains("What was to be proven:\n")
            && done.stderr.contains("Compiling a proof in Lean"),
        "{} {}",
        done.stdout,
        done.stderr
    );
    let done = lemma(&world, &["export", evidence, "out"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let out = world.scratch.path().join("out");
    let about = String::from_utf8(read(out.join("README.txt"))).unwrap();
    assert!(about.contains("con-ron --jobs=4 --compare") && !about.contains("python -I"), "{about}");
    let own = out.join("checkers").join(&entries(&out.join("checkers"))[0]);
    let text = |name: &str| String::from_utf8(read(own.join(name))).unwrap();
    assert!(text("statement/Main.lean.data").ends_with("\ndef two := 2\n"), "{}", text("statement/Main.lean.data"));
    let asked = text("statement/Answer.lean.data");
    assert!(asked.contains("theorem lemma_check : (\n∀ n : Nat, n + two = n + 2\n) := sorry"), "{asked}");
    assert!(
        text("proof/Answer.lean.data").contains("\n) := @one") && text("proof/Main.lean.data").ends_with(two.source)
    );
    // What Lean and nanoda have to know about them has no place of this computer in it.
    assert!(text("nanoda.json").contains("\"export_file_path\":\"answer.ndjson\""));
    for name in ["statement/Main.json", "statement/Answer.json", "proof/Main.json", "proof/Answer.json"] {
        assert!(text(name).contains("\"Elab.async\":false"), "{name}: {}", text(name));
    }
    assert!(entries(&out.join("artifacts")).iter().any(|name| name.ends_with("source.lean.data")));
    let record: Value = serde_json::from_slice(&read(out.join("record.json"))).unwrap();
    assert_eq!(record["checks"][0]["stage"], "formal");
    // Whoever changes the source has no evidence for it any more.
    let line = lemma(&world, &["artifacts", source]).stdout;
    let file = line.lines().find_map(|line| line.strip_prefix("File        ")).unwrap().to_owned();
    let mut about = fs::metadata(&file).unwrap().permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "this is only a test on Windows")]
    about.set_readonly(false);
    fs::set_permissions(&file, about).unwrap();
    fs::write(&file, String::from_utf8(read(&file)).unwrap().replace("rfl", "lfr")).unwrap();
    let done = lemma(&world, &["verify", evidence]);
    assert!(done.code() == 3 && done.stderr.contains("is not what was kept"), "{}", done.stderr);
    assert_eq!(world.questions().len(), before);
    rests(&world);
}

/// The steps in the text of an export, as somebody carries them out who has never had Lemma. What all of them have printed.
fn followed(world: &World, about: &str, out: &Path) -> Vec<(String, i32, String)> {
    let parts = world.home().join("tools/parts");
    let layers = entries(&parts).into_iter().filter(|name| name.starts_with("mathlib"));
    let folders = layers
        .map(|name| parts.join(name).join("files"))
        .flat_map(|files| entries(&files).into_iter().map(move |name| files.join(name).to_str().unwrap().to_owned()));
    // Lemma does not need leanexport, so it is not among its files.
    let (own, bin) = (world.scratch.path().join("lean"), programs(world));
    // Lean looks for what belongs to it beside its own program, and here that is a copy.
    let library = bin.parent().unwrap().join("lib/lean").to_str().unwrap().to_owned();
    let search = [".".to_owned()].into_iter().chain(folders).chain([library]).collect::<Vec<_>>().join(";");
    fs::create_dir_all(&own).unwrap();
    let mut words = std::process::Command::new("C:/Windows/System32/tar.exe");
    words.args(["--strip-components", "2", "-xf"]).arg(real_lean().unwrap().join(ARCHIVE));
    assert!(words.arg("lean-4.37.1-windows/bin/leanexport.exe").current_dir(&own).status().unwrap().success());
    let path = format!("{};{}", bin.display(), std::env::var("PATH").unwrap());

    let steps = about.split_once("another shell:\n\n").unwrap().1.split("\n\n").next().unwrap();
    let (mut folder, mut said) = (out.to_owned(), Vec::new());
    for step in steps.lines() {
        let step = step.strip_prefix("    ").unwrap();
        if let Some(to) = step.strip_prefix("cd ") {
            folder = folder.join(to);
            continue;
        }
        let (words, to) = step.split_once(" > ").map_or((step, None), |(words, to)| (words, Some(to)));
        let mut words = words.split(' ');
        let name = format!("{}.exe", words.next().unwrap());
        // Whoever has a Lean of their own has unpacked it themselves. What the sandbox has unpacked may write nowhere if it is started
        // from there, because Windows trusts a program no more than whoever has written its file.
        if !own.join(&name).exists() {
            fs::copy(bin.join(&name), own.join(&name)).unwrap();
        }
        let mut program = std::process::Command::new(own.join(name));
        program.args(words).current_dir(&folder).env("PATH", &path).env("LEAN_PATH", &search);
        let done = program.env("LEAN_SYSROOT", bin.parent().unwrap()).output().unwrap();
        let mut text = String::from_utf8(done.stdout).unwrap();
        if let Some(to) = to {
            fs::write(folder.join(to), std::mem::take(&mut text)).unwrap();
        }
        text += &String::from_utf8(done.stderr).unwrap();
        said.push((step.to_owned(), done.status.code().unwrap(), text));
    }
    said
}

fn somebody_who_has_only_lean_can_follow_an_export() {
    let cubes = Theorem {
        name: "Cubes.sum",
        statement: "∀ a b : ℤ, Cubes.cube (a + b) = Cubes.cube a + 3 * a ^ 2 * b + 3 * a * b ^ 2 + Cubes.cube b",
        definitions: "namespace Cubes\nprivate def three : ℕ := 3\ndef cube (a : ℤ) : ℤ := a ^ three\nend Cubes",
        imports: &["Mathlib.Tactic.Ring"],
        source: "import Mathlib.Tactic.Ring\nnamespace Cubes\nprivate def three : ℕ := 3\ndef cube (a : ℤ) : ℤ := a ^ three\n\n\
            theorem sum (a b : ℤ) : cube (a + b) = cube a + 3 * a ^ 2 * b + 3 * a * b ^ 2 + cube b := by\n  \
            unfold cube three\n  ring\nend Cubes\n",
    };
    let (seen, _, world) = all_of(&[ONE, cubes]);
    for (at, one) in seen.iter().enumerate() {
        let to = format!("out{at}");
        assert_eq!(
            lemma(&world, &["export", one["evidence"].as_str().unwrap_or_else(|| panic!("{one}")), &to]).code(),
            0
        );
        let out = world.scratch.path().join(&to);
        let about = String::from_utf8(read(out.join("README.txt"))).unwrap();
        let follow = || {
            let mut said = followed(&world, &about, &out);
            assert_eq!(said.len(), 7 + usize::from(at == 1), "{said:?}");
            let compared = said.pop().unwrap();
            for (step, code, text) in &said {
                assert_eq!(*code, 0, "{step}: {text}");
            }
            let checked = &said.last().unwrap().2;
            assert!(
                checked.contains("theorem lemma_check") && checked.trim_end().ends_with("with no errors"),
                "{checked}"
            );
            let filled = compared.2.lines().filter(|line| line.ends_with(" justified by the solution")).count();
            (compared.1, filled, compared.2)
        };
        let (code, filled, said) = follow();
        assert!((code, filled) == (0, 1) && said.contains("con-ron: theorem lemma_check justified"), "{said}");
        // Whoever was given another statement with this proof finds that out.
        let folder = out.join("checkers").join(&entries(&out.join("checkers"))[0]);
        let file = folder.join("statement/Answer.lean.data");
        let text = String::from_utf8(read(&file)).unwrap();
        fs::write(
            &file,
            text.replace("∀ n : Nat, n + 0 = n", "∀ n : Nat, 0 + n = n").replace("3 * a ^ 2 * b", "4 * a ^ 2 * b"),
        )
        .unwrap();
        let (code, _, said) = follow();
        assert!(code != 0, "{said}");
    }
    rests(&world);
}

fn a_result_without_its_files_is_nothing_to_rest_on() {
    let world = equipped(scripted(|question, results| match (question, results) {
        ("done", _) => say_so("That is all."),
        (_, []) => check(ONE),
        (_, [.., one]) => say_so(format!("{} {}", status(one), one["evidence"].as_str().unwrap_or("none"))),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    let mut evidence = Vec::new();
    for question in ["first", "second", "third"] {
        window.send(question);
        let start = Instant::now();
        // One request asks for the check, and the next one has its result.
        while bodies(&world).len() < 2 * evidence.len() + 2 {
            assert!(start.elapsed() < Duration::from_secs(180), "{}", window.terminal.text());
            window.terminal.listen(Duration::from_millis(50));
        }
        let one = results(&world).pop().unwrap();
        assert_eq!(status(&one), "independently_rechecked", "{one}");
        evidence.push(one["evidence"].as_str().unwrap().to_owned());
        window.terminal.listen(Duration::from_secs(1));
        if question == "second" {
            let about = lemma(&world, &["artifacts", &evidence[0]]).stdout;
            let source = about.split_whitespace().find(|word| word.starts_with("art-")).unwrap().to_owned();
            let done = lemma(&world, &["artifacts", "remove", &source, "--anyway"]);
            assert_eq!(done.code(), 0, "{}", done.stderr);
        }
    }
    assert!(evidence[0] == evidence[1] && evidence[1] != evidence[2], "{evidence:?}");
    assert_eq!(lemma(&world, &["verify", &evidence[2]]).code(), 0);
    window.leave();
    rests(&world);
}

const SLOW: Theorem =
    Theorem { source: "#eval (IO.sleep 100000 : IO Unit)\ntheorem one (n : Nat) : n + 0 = n := rfl\n", ..ONE };

fn whoever_stops_does_not_wait_for_lean() {
    let world = equipped(scripted(|question, results| match (question, results) {
        ("slow", []) => check(SLOW),
        (_, []) => check(ONE),
        (_, [one, ..]) => say_so(status(one)),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("slow");
    window.shows("Compiling a proof in Lean");
    window.terminal.listen(Duration::from_secs(3));
    let start = Instant::now();
    window.send("/stop");
    window.shows("Stopped");
    assert!(start.elapsed() < Duration::from_secs(5));
    rests(&world);
    window.send("quick");
    waits(&mut window, "independently_rechecked");
    window.leave();
    rests(&world);
}

fn a_pause_lets_a_check_end_and_keeps_its_result() {
    const STEADY: Theorem =
        Theorem { source: "#eval (IO.sleep 4000 : IO Unit)\ntheorem one (n : Nat) : n + 0 = n := rfl\n", ..ONE };
    let world = equipped(scripted(|_, results| match results {
        [] => check(STEADY),
        [one] => say_so(format!("It was {}.", status(one))),
        _ => panic!("{results:?}"),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("/persist");
    window.send("steady");
    window.shows("Compiling a proof in Lean");
    window.send("/pause");
    window.shows("Pausing once the program has ended.");
    waits(&mut window, "Type /resume to go on");
    assert_eq!(world.questions().len(), 1);
    rests(&world);
    let start = Instant::now();
    window.send("/resume");
    waits(&mut window, "It was independently_rechecked.");
    assert!(start.elapsed() < Duration::from_secs(4), "the source alone takes longer, so it ran again");
    window.leave();
    rests(&world);
}

fn a_lemma_that_dies_checks_nothing_again() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(SLOW),
        [one] => say_so(format!("It was {}.", status(one))),
        _ => panic!(),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("slow");
    window.shows("Compiling a proof in Lean");
    window.terminal.listen(Duration::from_secs(3));
    // Nothing tells it that it will die.
    drop(window);
    is_quiet();
    let id = id_of(&world);
    let mut window = super::panels::open(&world, &["resume", &id], super::panels::SIZE);
    window.send("/resume");
    waits(&mut window, "It was lost.");
    window.leave();
    let done = lemma(&world, &["artifacts", "--all"]);
    assert!(!done.stdout.contains("ev-"), "{}", done.stdout);
}

/// The source and the statement are kept before the checkers begin, so the model hears of both.
fn a_lemma_that_dies_while_others_check_still_has_the_files() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(ONE),
        [one] => {
            say_so(format!("It was {}, with {} and {}.", status(one), one["kept"][0]["name"], one["kept"][1]["name"]))
        }
        _ => panic!(),
    }));
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    window.send("check");
    window.shows("Compiling a proof in Lean");
    waits(&mut window, "Checking");
    drop(window);
    is_quiet();
    let id = id_of(&world);
    let mut window = super::panels::open(&world, &["resume", &id], super::panels::SIZE);
    window.send("/resume");
    waits(&mut window, "It was lost, with \"statement.json\" and \"source.lean\".");
    window.leave();
}

fn a_model_gets_lean_only_from_somebody_who_wants_that() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(ONE),
        [one, ..] => say_so(one.as_str().map_or_else(|| status(one).to_owned(), str::to_owned)),
    }));
    // It is here, and nobody has switched it on.
    let done = asked(&world, &["--compute"], "one");
    assert!(done.stdout.contains("Lean is not switched on here"), "{}", done.stdout);
    let without = offers(&bodies(&world)[0]);
    assert!(!without.0 && without.1 > 1000);
    assert_eq!(asked(&world, &["--lean"], "one").code(), 2);
    let mut window = at(&world);
    window.send("/lean");
    sees(&mut window, "Lean is off, and the model hears nothing of it.");
    sees(&mut window, "On this computer: Lean 4.37.1");
    window.send("/lean on");
    sees(&mut window, "Lean is on.");
    window.send("two");
    waits(&mut window, "independently_rechecked");
    let with = offers(bodies(&world).last().unwrap());
    assert!(with.0);
    println!("Lean adds {} bytes to a request", with.1 - without.1);
    window.send("/permissions read-only");
    sees(&mut window, "Read-only: the model runs nothing.");
    window.send("the third");
    // What it was offered in this conversation stays there, and it hears that this does not count any more.
    sees(&mut window, "Not run. The user does not allow computation here.");
    assert!(bodies(&world).last().unwrap().to_string().contains("`check_lean` cannot be used now"));
    window.leave();
    // That stays so in the next window, and whoever switches it off gets rid of it again.
    settings::update(&world.home(), |all| all.permission = None).unwrap();
    assert!(settings::load(&world.home()).lean());
    let mut window = at(&world);
    window.send("/lean off");
    sees(&mut window, "Lean is off");
    window.send("the fourth");
    window.until("the answer", |_| bodies(&world).last().unwrap().to_string().contains("the fourth"));
    assert_eq!(offers(bodies(&world).last().unwrap()), without);
    window.leave();
    // A host never has it.
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    world.save("host-exposition/openai", HOST_KEY);
    let before = world.questions().len();
    let mut host = Host::start(&mut world.lemma(&["serve", "--stdio", "--profile", "exposition"]));
    host.send(r#"{"v":1,"op":"hello","id":"h1"}"#);
    host.line();
    host.send(&start("s1", Some("api_key")));
    while host.event()["event"] != "finished" {}
    shut_down(host);
    assert!(!bodies(&world)[before].to_string().contains("check_lean"));
    rests(&world);
}

fn somebody_is_asked_and_sees_statement_meaning_and_source() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(Theorem {
            definitions: "def two := 2",
            imports: &["Init.Core"],
            source: "def two := 2\ntheorem one (n : Nat) : n + 0 = n := rfl\n",
            ..ONE
        }),
        [one, ..] => say_so(status(one)),
    }));
    settings::update(&world.home(), |all| (all.permission, all.lean) = (Some("ask".into()), Some("on".into())))
        .unwrap();
    let mut window = at(&world);
    window.send("one");
    let panel = window.asks("Run this program?").split_whitespace().collect::<Vec<_>>().join(" ");
    for part in [
        "The model says that the statement means: What the test wants.",
        "It gets up to 1,710 seconds and 8 GiB of memory.",
        "That has 120 seconds, and 150 more",
    ] {
        assert!(panel.contains(part), "{part}: {panel}");
    }
    let text = window.terminal.history().join("\n");
    for part in [
        "The model wants to run this Lean program:",
        "Init.Core",
        "theorem one : ∀ n : Nat, n + 0 = n",
        "def two := 2",
        ":= rfl",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    super::panels::choose(&mut window, "Run it ");
    waits(&mut window, "independently_rechecked");
    window.leave();
    rests(&world);
}

fn two_lemmas_check_at_the_same_time() {
    let world = equipped(scripted(|_, results| match results {
        [] => check(ONE),
        [one, ..] => say_so(status(one)),
    }));
    let both = [0, 1].map(|_| {
        let mut words = world.lemma(&["run", "--auth", "api-key", "--compute", "--lean", "one"]);
        words
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        words.spawn().unwrap()
    });
    for one in both {
        let done = one.wait_with_output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&done.stdout).trim(),
            "independently_rechecked",
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
    rests(&world);
}

/// Module by module, so that it takes no longer than it has to.
const SMALL: &str = "Mathlib.Tactic.TypeStar";
const LARGER: &str = "Mathlib.Data.Nat.Notation";

fn lean_and_mathlib_come_only_when_somebody_gets_them() {
    let upstream = Upstream::start();
    let world = from(
        with_pack(scripted(|question, results| match (question, results) {
            ("lean", []) => check(ONE),
            ("natural", []) => check(Theorem { statement: "∀ n : ℕ, n + 0 = n", imports: &[LARGER], ..ONE }),
            (_, []) => Next::Run("print(6 * 7)".into(), 30),
            (_, [one, ..]) => say_so(one["stdout"].as_str().or(one["status"].as_str()).unwrap_or("refused")),
        })),
        &upstream,
    );
    let done = tools(&world, &[]);
    for part in [
        "Not here  lean     Lean 4.37.1\n",
        "688 MB to download from github.com, 2633 MB on the disk: `lemma tools add lean`",
        "Not here  mathlib  Mathlib 4.37.1, all of its 9211 modules",
        "482 MB to download from cache.mathlib.org, 6492 MB on the disk: `lemma tools add mathlib`",
        "Lean and Mathlib never come by themselves.",
    ] {
        assert!(done.stdout.contains(part), "{part}: {}", done.stdout);
    }
    // Nothing that a model or a setting says gets any of it, and everything else works.
    let done = asked(&world, &["--compute", "--lean"], "lean");
    assert_eq!(done.stdout.trim(), "refused", "{}", done.stderr);
    assert_eq!(done.stderr.matches("Lean is on, but it is not on this computer").count(), 1, "{}", done.stderr);
    assert!(done.stderr.contains("688 MB to download") && !offers(&bodies(&world)[0]).0);
    settings::update(&world.home(), |all| all.lean = Some("on".into())).unwrap();
    let mut window = at(&world);
    sees(&mut window, "Lean is on, but it is not on this computer");
    window.send("python");
    sees(&mut window, "42");
    window.leave();
    let done = tools(&world, &["add", "mathlib"]);
    assert!(done.code() == 1 && done.stderr.contains("`lemma tools add lean` gets it"), "{}", done.stderr);
    assert_eq!(upstream.count(), 0);
    let start = Instant::now();
    let done = tools(&world, &["add", "lean"]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    println!("Lean was there after {:.1} s", start.elapsed().as_secs_f64());
    assert!(done.stdout.starts_with("Lean 4.37.1 is ready.\nLean is under the Apache License 2.0"), "{}", done.stdout);
    assert_eq!(asked(&world, &["--compute", "--lean"], "lean").stdout.trim(), "independently_rechecked");
    let done = asked(&world, &["--compute", "--lean"], "natural");
    assert_eq!(done.stdout.trim(), "source_written", "{}", done.stderr);
    // Each has what the ones before it do not have.
    assert_eq!(tools(&world, &["add", "mathlib", "Mathlib.Nothing"]).code(), 1);
    assert_eq!(upstream.count(), 1);
    for (names, count) in [(&[SMALL][..], 5), (&[SMALL], 0), (&[LARGER, SMALL], 99)] {
        let before = upstream.count();
        let done = tools(&world, &[&["add", "mathlib"], names].concat());
        assert_eq!((done.code(), upstream.count() - before), (0, count), "{names:?} {}", done.stderr);
    }
    let done = asked(&world, &["--compute", "--lean"], "natural");
    assert_eq!(done.stdout.trim(), "independently_rechecked", "{}", done.stderr);
    let done = tools(&world, &[]);
    assert!(done.stdout.contains("The other 9107 modules of Mathlib 4.37.1"), "{}", done.stdout);
    assert!(entries(&world.home().join("tools/new")).is_empty());
    rests(&world);
    let done = tools(&world, &["remove", "mathlib"]);
    assert!(done.code() == 0 && done.stdout.contains("all of its 9211 modules"), "{} {}", done.stdout, done.stderr);
    assert_eq!(asked(&world, &["--compute", "--lean"], "natural").stdout.trim(), "source_written");
    let done = tools(&world, &["remove", "--all"]);
    assert!(done.code() == 0 && entries(&world.home().join("tools/parts")).is_empty(), "{}", done.stderr);
}

/// How the cache calls the first file that somebody needs for the smaller one.
fn file_of(module: &str) -> String {
    let list = String::from_utf8(read(super::compute::pack().unwrap().join("python/known-mathlib.txt"))).unwrap();
    let line = list.lines().find(|line| line.split(' ').next() == Some(module)).unwrap();
    format!("{}.ltar", line.split(' ').nth(1).unwrap())
}

fn what_arrives_damaged_or_was_changed_is_never_used() {
    let upstream = Upstream::start();
    let world = from(
        with_pack(scripted(|question, results| match (question, results) {
            (_, []) => check(ONE),
            (_, [one, ..]) => say_so(one["why"].as_str().or(one["status"].as_str()).unwrap_or("refused")),
        })),
        &upstream,
    );
    let is_empty = || ["parts", "new"].map(|name| entries(&world.home().join("tools").join(name)).len());
    for (fault, why) in [(Fault::Cut(1), "cannot be reached now"), (Fault::Other, "did not arrive as it should be")] {
        upstream.fail(ARCHIVE, Some(fault));
        let done = tools(&world, &["add", "lean"]);
        assert!(
            done.code() == 1 && done.stderr.contains(why) && done.stderr.contains("Missing: Lean 4.37.1."),
            "{}",
            done.stderr
        );
        assert_eq!(is_empty(), [0, 0]);
        // What has come stays for the next try, unless it is something else.
        let is_cut = why.contains("reached");
        let left = tools(&world, &[]).stdout.contains("344 MB  lean     What was left of getting it before.");
        assert_eq!((left, entries(&world.home().join("tools/pieces")).len()), (is_cut, is_cut.into()));
    }
    upstream.fail(ARCHIVE, None);
    assert_eq!(tools(&world, &["add", "lean"]).code(), 0);
    assert_eq!(entries(&world.home().join("tools/pieces")).len(), 0);
    upstream.fail(&file_of(SMALL), Some(Fault::Other));
    let done = tools(&world, &["add", "mathlib", SMALL]);
    assert!(done.code() == 1 && done.stderr.contains("did not arrive as it should be"), "{}", done.stderr);
    assert_eq!(is_empty(), [1, 0]);
    upstream.fail(&file_of(SMALL), None);
    assert_eq!(tools(&world, &["add", "mathlib", SMALL]).code(), 0);
    assert_eq!(asked(&world, &["--compute", "--lean"], "one").stdout.trim(), "independently_rechecked");
    // One bit of a program, and a part of the library that is not there any more.
    let program = programs(&world).join("con-ron.exe");
    let whole = read(&program);
    let mut changed = whole.clone();
    *changed.last_mut().unwrap() ^= 1;
    let part = programs(&world).join("../lib/lean/Init/Core.olean");
    let changes: [&dyn Fn(); 2] = [&|| fs::write(&program, &changed).unwrap(), &|| fs::remove_file(&part).unwrap()];
    for change in changes {
        change();
        let done = asked(&world, &["--compute", "--lean"], "one");
        assert_eq!(done.stdout.trim(), "lean_missing", "{}", done.stderr);
        assert!(done.stderr.contains("`lemma tools add lean` gets it"), "{}", done.stderr);
        fs::write(&program, &whole).unwrap();
    }
    // Whoever says so gets a new one.
    assert_eq!(tools(&world, &["add", "lean"]).code(), 0);
    assert_eq!(asked(&world, &["--compute", "--lean"], "one").stdout.trim(), "independently_rechecked");
    // Before a use only the size of such a file counts. Whoever gets it again has every file compared.
    let part = programs(&world).join("../lib/lean/Std.olean");
    let whole = read(&part);
    let mut changed = whole.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&part, changed).unwrap();
    let before = upstream.count();
    assert_eq!((tools(&world, &["add", "lean"]).code(), upstream.count() - before), (0, 1));
    assert_eq!(read(&part), whole);
    assert_eq!((tools(&world, &["add", "lean"]).code(), upstream.count() - before), (0, 1));
    // A part of Mathlib that lacks something is shown as that, and the next one takes its place.
    let parts = world.home().join("tools/parts");
    let layers = || entries(&parts).into_iter().filter(|name| name.starts_with("mathlib")).collect::<Vec<_>>();
    let [layer] = &layers()[..] else { panic!("{:?}", layers()) };
    fs::remove_file(parts.join(layer).join("files/0/Mathlib/Tactic/TypeStar.olean")).unwrap();
    let shown = tools(&world, &[]).stdout;
    assert!(shown.contains("Mathlib 4.37.1, 5 modules, changed or damaged, so nothing uses it"), "{shown}");
    assert_eq!(tools(&world, &["add", "mathlib", LARGER]).code(), 0);
    assert_eq!((layers().len(), upstream.count() - before), (1, 1 + 104));
    let shown = tools(&world, &[]).stdout;
    assert!(shown.contains("Mathlib 4.37.1, 104 modules\n") && !shown.contains("5 modules"), "{shown}");
    rests(&world);
}

fn a_folder_with_a_long_path_gets_nothing() {
    let upstream = Upstream::start();
    let world = from(with_pack(scripted(|_, _| say_so("Nothing."))), &upstream);
    let above = world.scratch.path().join("x".repeat(60));
    fs::create_dir(&above).unwrap();
    fs::copy(world.scratch.path().join("compute.json"), above.join("compute.json")).unwrap();
    let done = world.lemma(&["tools", "add", "lean"]).env("LEMMA_HOME", above.join("home")).output().unwrap();
    let said = String::from_utf8(done.stderr).unwrap();
    assert!(done.status.code() == Some(1) && said.contains(" characters shorter."), "{said}");
    assert_eq!(upstream.count(), 0);
}

fn whoever_dies_while_getting_it_leaves_nothing_that_anybody_uses() {
    let upstream = Upstream::start();
    let world = from(with_pack(scripted(|_, _| say_so("Nothing."))), &upstream);
    let begin = |words: &[&str]| {
        let mut words = world.lemma(&[&["tools", "add"], words].concat());
        words
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        words.spawn().unwrap()
    };
    let gate = Gate::new();
    upstream.fail(ARCHIVE, Some(Fault::Hold(gate.clone())));
    let mut dying = begin(&["lean"]);
    gate.reached(1);
    dying.kill().unwrap();
    dying.wait().unwrap();
    gate.open();
    upstream.fail(ARCHIVE, None);
    assert!(
        !tools(&world, &[]).stdout.contains("  lean     Lean 4.37.1\n ")
            || entries(&world.home().join("tools/parts")).is_empty()
    );
    // Two want it now. One of them gets it, and the other one finds it.
    let before = upstream.count();
    let both = [begin(&["lean"]), begin(&["lean"])];
    for one in both {
        let done = one.wait_with_output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
    assert_eq!(upstream.count() - before, 1);
    let both = [begin(&["mathlib", SMALL]), begin(&["mathlib", LARGER])];
    for one in both {
        let done = one.wait_with_output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
    assert_eq!(upstream.count() - before, 1 + 104);
    // Unpacking takes a while, and somebody can end it there as well.
    assert_eq!(tools(&world, &["remove", "lean"]).code(), 0);
    let mut dying = begin(&["lean"]);
    let new = world.home().join("tools/new");
    let start = Instant::now();
    while !entries(&new).iter().any(|name| new.join(name).join("work/files/bin/lean.exe").exists()) {
        assert!(start.elapsed() < support::PATIENCE);
        std::thread::sleep(Duration::from_millis(20));
    }
    dying.kill().unwrap();
    dying.wait().unwrap();
    is_quiet();
    assert!(!entries(&world.home().join("tools/parts")).iter().any(|name| name.starts_with("lean")));
    // People see what is left of it, and can get rid of that. Whoever gets it again needs no download.
    let shown = tools(&world, &[]).stdout;
    assert!(shown.contains("  lean     What was left of getting it before. "), "{shown}");
    let before = upstream.count();
    assert_eq!((tools(&world, &["add", "lean"]).code(), upstream.count() - before), (0, 0));
    let left = || ["new", "pieces"].map(|name| entries(&world.home().join("tools").join(name)).len());
    assert_eq!(left(), [0, 0]);
    fs::create_dir_all(world.home().join("tools/pieces/get-cpp")).unwrap();
    assert!(tools(&world, &[]).stdout.contains("  cpp      What was left of getting it before. "));
    assert_eq!(tools(&world, &["remove", "cpp"]).code(), 0);
    assert_eq!(left(), [0, 0]);
    fs::create_dir_all(world.home().join("tools/new/get-mathlib/work")).unwrap();
    assert_eq!(tools(&world, &["remove", "--all"]).code(), 0);
    assert_eq!((left(), entries(&world.home().join("tools/parts")).len()), ([0, 0], 0));
    is_quiet();
}

/// What each step of the last check has taken, from its record.
pub fn steps(world: &World, evidence: &str) -> String {
    let out = world.scratch.path().join(format!("{evidence}-{}", entries(world.scratch.path()).len()));
    let done = lemma(world, &["export", evidence, out.to_str().unwrap()]);
    assert_eq!(done.code(), 0, "{}", done.stderr);
    let record: Value = serde_json::from_slice(&read(out.join("record.json"))).unwrap();
    let steps = record["jobs"].as_array().unwrap().iter().flat_map(|job| job["printed"]["steps"].as_array().unwrap());
    let step = |step: &Value| {
        format!(
            "{} {:.1} s {} MB",
            step[0].as_str().unwrap(),
            step[1].as_f64().unwrap() / 1e3,
            step[2].as_u64().unwrap() / 1_000_000
        )
    };
    steps.map(step).collect::<Vec<_>>().join(", ")
}

fn all_of_mathlib_is_one_choice() {
    let primes = Theorem {
        name: "primes",
        statement: "∀ n : ℕ, ∃ p, n ≤ p ∧ p.Prime",
        definitions: "",
        imports: REALS,
        source: "import Mathlib\n\ntheorem primes (n : ℕ) : ∃ p, n ≤ p ∧ p.Prime := Nat.exists_infinite_primes n\n",
    };
    let square = Theorem {
        name: "square",
        statement: "∀ a b : ℝ, 2 * a * b ≤ a ^ 2 + b ^ 2",
        source: "import Mathlib\n\ntheorem square (a b : ℝ) : 2 * a * b ≤ a ^ 2 + b ^ 2 := by\n  nlinarith [sq_nonneg (a - b)]\n",
        ..primes
    };
    let world = scripted(move |question, results| match (question, results) {
        (_, [one, ..]) => say_so(one["evidence"].as_str().map_or_else(|| one.to_string(), str::to_owned)),
        ("primes", []) => heavy(primes),
        (_, []) => heavy(square),
    });
    let world = linked(from(with_pack(world), upstream()), "all");
    let timed = |words: &[&str]| {
        let start = Instant::now();
        let done = lemma(&world, words);
        println!("{words:?} {:.1} s", start.elapsed().as_secs_f64());
        assert_eq!(done.code(), 0, "{}", done.stderr);
        done.stdout
    };
    timed(&["tools", "add", "lean"]);
    timed(&["tools", "add", "mathlib", SMALL]);
    timed(&["tools", "add", "mathlib"]);
    assert!(!timed(&["tools"]).contains("Not here  mathlib"));
    for question in ["primes", "primes", "square"] {
        let said = timed(&["run", "--auth", "api-key", "--compute", "--lean", question]);
        let evidence = said.trim();
        assert!(evidence.starts_with("ev-"), "{evidence}");
        println!("{}", steps(&world, evidence));
    }
    rests(&world);
}

pub fn heavy(theorem: Theorem) -> Next {
    let Next::Call(name, mut words) = check(theorem) else { unreachable!() };
    (words["seconds"], words["memory_gb"]) = (300.into(), 6.into());
    Next::Call(name, words)
}
