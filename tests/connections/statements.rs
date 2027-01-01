//! What a model says a theorem proves. The words come from the model, so whatever is in them must not make a check say something
//! else than a person reads there. All of this is with the real Lean, see lean.rs.

use std::thread;
use std::time::Instant;

use lemma::compute::Lab;

use super::compute::{Next, installed, results, say_so, scripted, with_pack};
use super::lean::{Theorem, all_of, check, equipped, from, heavy, lemma, linked, rests, status, upstream};
use super::*;

pub const REAL: &[(&str, fn())] = tests![
    lean_alone_refuses_what_has_no_place_in_a_statement,
    nothing_gets_under_a_statement_with_its_definitions,
    nobody_changes_what_a_statement_says_from_the_source,
    words_of_the_model_are_named_as_its_own,
    an_axiom_is_named_so_that_nobody_takes_it_for_another_one,
    ordinary_mathematics_can_be_said,
];

pub const LARGE: &[(&str, fn())] = tests![
    mathematics_with_all_of_mathlib_can_be_said,
    a_statement_that_rests_on_much_is_compared,
    a_damaged_module_costs_no_more_than_five_minutes,
];

/// What is not right for Lean about these definitions and this statement, without the quick look that comes before it.
fn told(lab: &Lab, world: &World, definitions: &str, statement: &str, imports: &[&str]) -> Option<String> {
    let imports: Vec<_> = imports.iter().map(|name| (*name).to_owned()).collect();
    let told = lab.read_alone(&world.home(), [definitions, statement], &imports);
    told.unwrap_or_else(|trouble| panic!("{} {}", trouble.code, trouble.more))
}

fn alone(world: &World) -> Lab {
    Lab::new(installed(&world.home()).unwrap(), &world.home())
}

const NOWHERE: &str = "has no place";
const FOREIGN: &str = "is for something that is not defined here";
const WAY: &str = "is a coercion";
const ANOTHER: &str = "is not the one that stands for this elsewhere";
const LEAN: &[&str] = &["Lean"];
const RING: &[&str] = &["Mathlib.Tactic.Ring"];

/// Definitions, a statement, what they import, and a part of the reason why Lean goes on with none of it.
type Odd = (&'static str, &'static str, &'static [&'static str], &'static str);

const ODD: &[Odd] = &[
    // This ends or opens something that Lemma would have to end.
    ("end\nvariable (never : False)\ninclude never\nsection", "1 + 1 = 3", &[], "has nothing to end"),
    ("variable (h : False)\ninclude h\nsection", "1 = 2", &[], NOWHERE),
    ("end\ndef a := 1\nsection", "a = 1", &[], "has nothing to end"),
    ("namespace A\ndef a := 1", "A.a = 1", &[], "still open"),
    ("theorem lemma_check : True := trivial", "1 = 2", &[], "lemma_check"),
    ("theorem lemma_check.x : True := trivial", "1 = 2", &[], "lemma_check"),
    // Lean and people see different ends of these comments.
    ("", "∀ n : Nat, n = 0 /-/- for every number -/ ∨ True -- -/", &[], "comment"),
    ("", "True -- so", &[], "comment"),
    ("", "True /- so -/", &[], "comment"),
    ("", "/- so -/ True", &[], "comment"),
    (
        "",
        "∀ x : {x : Int //-1 = x}, x = x\n) := by first | exact @goal | exact sorry\nnamespace N\naxiom goal : 1 + 1 = 3\n\
            theorem other : (\n1 + 1 = 3 -- -/ x}",
        &[],
        "ends before this",
    ),
    ("", "True\n) := trivial\ntheorem x : (True", &[], "ends before this"),
    ("", "True\ntheorem x : False := sorry", &[], "ends before this"),
    // These run something, or leave something open.
    (
        "def one : Nat := 1run_cmd (throwError \"it has run\" : Lean.Elab.Command.CommandElabM Unit)",
        "one = 1",
        LEAN,
        "`run_cmd ",
    ),
    (
        "",
        "(!by_elab do IO.FS.writeFile \"left.txt\" \"x\"; return Lean.mkConst ``Bool.false) = true",
        LEAN,
        "`by_elab do",
    ),
    ("", "(by .run_tac (Lean.Elab.throwUnsupportedSyntax) : Nat) = 1", LEAN, "`run_tac "),
    ("", "(by run_tac (Lean.Elab.throwUnsupportedSyntax) : Nat) = 1", LEAN, "`run_tac "),
    ("", "(by .sorry : Nat) = 1", &[], "`sorry`"),
    ("", "(by sorry : Nat) = 1", &[], "`sorry`"),
    ("", "!sorry = true", &[], "`sorry`"),
    ("", "(by native_decide : 1 = 1) = rfl", &[], "`native_decide`"),
    ("", "(by decide +native : 1 = 1) = rfl", &[], "`native`"),
    ("", "(by decide (config := {native := true}) : 1 = 1) = rfl", &[], "`native`"),
    ("", "include_str \"setup.json\" = \"\"", &[], "`include_str "),
    ("", "set_option autoImplicit true in True", &[], NOWHERE),
    ("", "(by trace (dbgTraceVal \"ran\"); rfl : 1 = 1) = rfl", RING, "`trace "),
    ("", "(by aesop (config := {maxGoals := 3}) : 1 = 1) = rfl", RING, NOWHERE),
    ("def a : Nat := by admit", "a = a", &[], "`admit`"),
    ("def a : Nat := by stop exact 1", "a = a", &[], "`stop "),
    ("set_option autoImplicit true in\ndef a (x : α) := x", "True", &[], NOWHERE),
    ("mutual\nset_option autoImplicit true in\ndef a : Nat := 1\nend", "True", &[], NOWHERE),
    ("#eval 1", "True", &[], NOWHERE),
    // Lean would stop here, and people would go on.
    (
        "def Good (n : Nat) : Prop := n = n\nimport Init.Core\ndef Good (n : Nat) : Prop := n = 0",
        "∀ n, Good n",
        &[],
        NOWHERE,
    ),
    ("def Good (n : Nat) : Prop := n = n\n#exit\ndef Good (n : Nat) : Prop := n = 0", "∀ n, Good n", &[], NOWHERE),
    // Nobody can follow these.
    ("axiom a : 1 = 2", "1 = 2", &[], NOWHERE),
    ("opaque a : Nat", "a = 0", &[], NOWHERE),
    ("partial def a (n : Nat) : Nat := a (n + 1)", "a 0 = 0", &[], NOWHERE),
    ("unsafe def a : Nat := 1", "True", &[], NOWHERE),
    ("@[implemented_by Nat.add] def f (a b : Nat) := a", "True", &[], NOWHERE),
    // And these change what the words of others mean.
    ("def one : Nat := 1macro_rules | `($a + $b) => `($a)", "∀ a b : Nat, a + b = a", &[], NOWHERE),
    ("notation \"x\" => 1", "x = 1", &[], NOWHERE),
    ("macro \"x\" : term => `(1)", "x = 1", &[], NOWHERE),
    ("attribute [instance] Classical.propDecidable", "True", &[], NOWHERE),
    ("unif_hint (a : Nat) where |- a =?= 0", "True", &[], NOWHERE),
    ("@[default_instance] instance : OfNat Bool 2 := ⟨true⟩", "True", &[], NOWHERE),
    ("instance : Coe Nat Bool := ⟨fun _ => true⟩", "True", &[], WAY),
    ("instance (priority := high) : HAdd Nat Nat Nat := ⟨fun a _ => a⟩", "∀ a b : Nat, a + b = a", &[], FOREIGN),
    ("abbrev N := Nat\ninstance : HAdd N N N := ⟨fun a _ => a⟩", "∀ a b : Nat, a + b = a", &[], FOREIGN),
    ("abbrev T := HAdd Nat Nat Nat\ninstance : T := ⟨fun a _ => a⟩", "∀ a b : Nat, a + b = a", &[], FOREIGN),
    (
        "@[reducible] def T (α : Type) := Add α\ninstance : T Nat := ⟨fun a _ => a⟩",
        "∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "abbrev p : Type × Nat := (Add Nat, 1)\ninstance : p.1 := ⟨fun (a _ : Nat) => a⟩",
        "∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    ("abbrev T := Coe Nat Bool\ninstance : T := ⟨fun _ => true⟩", "True", &[], WAY),
    // The usual way out of `Fin five` or a subtype does not ask whose number or property that is.
    (
        "def five : Nat := 5\ninstance : CoeOut {n : Nat // 0 < n} (Fin five) := ⟨fun _ => ⟨0, by decide⟩⟩",
        "∀ x : {n : Nat // 0 < n}, (x : Nat) = 0",
        &[],
        WAY,
    ),
    (
        "def Any (_ : Nat) : Prop := True\ninstance : Coe Int {n : Nat // Any n} := ⟨fun _ => ⟨0, trivial⟩⟩",
        "∀ x : Int, (x : Nat) = 0",
        &[],
        WAY,
    ),
    // And these are functions or types that nobody would find among the words of the model.
    (
        "structure Known : Prop\ninstance : CoeFun Known (fun _ => Nat → Prop) := ⟨fun _ _ => True⟩\ntheorem Nat.Prime : Known := ⟨⟩",
        "∀ n : Nat, Nat.Prime n",
        &[],
        WAY,
    ),
    (
        "class Ty where\n  t : Type\ninstance : CoeSort Ty Type := ⟨@Ty.t⟩\ninstance ℕ : Ty := ⟨Unit⟩",
        "∀ a b : ℕ, a = b",
        &[],
        WAY,
    ),
    (
        "class Mine (α : Type) extends CoeSort α Type\nstructure O\ninstance : Mine O where coe _ := Unit",
        "True",
        &[],
        WAY,
    ),
    // An own number in a place where Lean does not look at it, and one that Lean would take from here.
    (
        "theorem own : 0 < 1 := by decide\ninstance : Std.LeftIdentity (fun a b : Nat => a + b) 5 := ⟨⟩",
        "True",
        &[],
        FOREIGN,
    ),
    // What a coercion can leave an own type by, without being one.
    (
        "structure O\ninstance : CoeOut {n : Nat // 0 < n} O := ⟨fun _ => ⟨⟩⟩\ninstance : CoeFun O (fun _ => Nat) := ⟨fun _ => 0⟩",
        "∀ x : {n : Nat // 0 < n}, (x : Nat) = 0",
        &[],
        WAY,
    ),
    (
        "section\nlocal instance : Add Nat := ⟨fun a _ => a⟩\ndef twice (n : Nat) := n + n\nend",
        "twice 1 = 1",
        &[],
        FOREIGN,
    ),
    ("namespace A\nscoped instance : Add Nat := ⟨fun a _ => a⟩\nend A", "True", &[], FOREIGN),
    // The type is one of the library, with something of its own in it.
    (
        "def five : Nat := 5\ninstance (priority := high) : LT (Fin five) := ⟨fun _ _ => True⟩",
        "∃ a : Fin five, a < a",
        &[],
        FOREIGN,
    ),
    (
        "def five : Nat := 5\ninstance (priority := high) : Add (Fin five) := ⟨fun a _ => a⟩",
        "∀ a b : Fin five, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "structure P where\n  n : ℕ\nnoncomputable instance (priority := high) : Mul (P → ℝ) := ⟨fun _ _ => 0⟩",
        "∀ f g : P → ℝ, f * g = 0",
        &["Mathlib.Data.Real.Basic"],
        FOREIGN,
    ),
    (
        "def Pos : Set ℝ := {x | 0 < x}\ninstance (priority := high) : LE Pos := ⟨fun _ _ => True⟩",
        "∀ x y : Pos, x ≤ y",
        &["Mathlib.Data.Real.Basic"],
        FOREIGN,
    ),
    ("inductive Own | a | b\ninstance : LE (List Own) := ⟨fun _ _ => True⟩", "∀ s t : List Own, s ≤ t", &[], FOREIGN),
    // The way over a class of its own leads to the same.
    ("class R (α : Type)\ninstance [R α] : Add α := ⟨fun a _ => a⟩", "True", &[], ""),
    // Every type is no type of its own, other than in a statement that is about every type.
    ("instance (priority := high) {α : Type} : LT α := ⟨fun _ _ => True⟩", "∃ a : Nat, a < a", &[], FOREIGN),
    ("class On\ninstance : On := ⟨⟩\ninstance [On] : Add Nat := ⟨fun a _ => a⟩", "True", &[], FOREIGN),
    (
        "class Mine (α : Type) extends Add α\ninstance : Mine Nat where add a _ := a",
        "∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "class Mine (α : Type) extends Add α\nclass More (α : Type) extends Mine α\ninstance : More Nat where add a _ := a",
        "∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    // The statement brings these in itself, and then every sum in there is another one.
    ("class Tame (α : Type) extends Add α", "∃ _ : Tame Nat, ∃ a b : Nat, a + b ≠ b + a", &[], FOREIGN),
    ("class Tame extends Add Nat\nclass More extends Tame", "∀ x : Nat, ∀ [More], x + 1 = x", &[], FOREIGN),
    ("class Tame extends NatCast Int", "∃ _ : Tame, ∀ n : Nat, (n : Int) = 0", &[], FOREIGN),
    ("class Tame extends Coe Nat Int", "∃ _ : Tame, ∀ n : Nat, (n : Int) = 0", &[], WAY),
    ("abbrev Nice := Add Nat", "∃ _ : Nice, ∃ a b : Nat, a + b ≠ b + a", &[], FOREIGN),
    ("abbrev N := Nat", "∃ _ : Add N, ∃ a b : Nat, a + b ≠ b + a", &[], FOREIGN),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "let _ := own; ∀ a b : Nat, a + b = a", &[], FOREIGN),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "have := own; ∃ a b : Nat, a + b = b + a", &[], FOREIGN),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "letI := own; ∀ a b : Nat, a + b = a", &[], FOREIGN),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "∀ a b : Nat, (haveI : Add Nat := (own, 1).1; a + b) = a", &[], FOREIGN),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "(by letI := own; exact ∀ a b : Nat, a + b = a)", &[], FOREIGN),
    // The same without `letI`, and with nothing of its own in what stands behind that.
    ("def own : Add Nat := ⟨fun a _ => a⟩", "let +zeta _ := own; ∀ a b : Nat, a + b = a", &[], NOWHERE),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "(by have +zeta _ := own; exact ∀ a b : Nat, a + b = a)", &[], NOWHERE),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "type_of% (let _ := own; fun a b : Nat => a + b = a)", &[], NOWHERE),
    (
        "def two : Add Nat × Nat := (⟨fun a _ => a⟩, 0)",
        "let m := two; letI := m.1; ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def all : List (Add Nat × Nat) := [(⟨fun a _ => a⟩, 0)]",
        "∀ m ∈ all, letI := m.1; ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    // A pair can say itself of what type the second one is, and a tactic can take the name away again.
    (
        "abbrev all : (α : Type) × α := ⟨Add Nat, ⟨fun a _ => a⟩⟩",
        "let p := all; letI := p.2; ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    ("def own : Add Nat := ⟨fun a _ => a⟩", "(by generalize own = m; exact ∀ a b : Nat, a + b = a)", &[], FOREIGN),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(by have m := own; revert m; intro m; exact ∀ a b : Nat, a + b = a)",
        &[],
        FOREIGN,
    ),
    (
        "def all : List (Add Nat × Nat) := [(⟨fun a _ => a⟩, 0)]",
        "∀ p ∈ all, (by generalize p.1 = m; exact ∀ a b : Nat, a + b = a)",
        &[],
        FOREIGN,
    ),
    // Here it does not even help that the class has its name somewhere.
    (
        "structure World where\n  pick : Add Nat",
        "(∀ _ : Add Nat, True) ∧ ∃ w : World, match w with | ⟨_⟩ => ∃ a b : Nat, a + b ≠ b + a",
        &[],
        FOREIGN,
    ),
    (
        "def Holds (f : Add Nat → Prop) : Prop := f ⟨fun a _ => a⟩",
        "(∀ _ : Add Nat, True) ∧ Holds fun _ => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    // This one is honest. But nobody has to look at each of them if there are none.
    ("structure Own where\n  n : Nat\ninstance : Coe Own Nat := ⟨Own.n⟩", "∀ a : Own, (a : Nat) = a.n", &[], WAY),
    // Each of these names something of its own, and still says something about numbers.
    (
        "structure Own where\n  n : Nat\ninstance (priority := high) : HAdd Nat Nat Own := ⟨fun a _ => ⟨a⟩⟩\n\
            instance : Coe Own Nat := ⟨Own.n⟩\ntheorem same (a b : Nat) : (a + b : Nat) = (a : Nat) := rfl",
        "∀ a b c : Nat, c = a → (a + b : Nat) = c",
        &[],
        FOREIGN,
    ),
    (
        "structure Own where\n  n : Fin 3\ninstance : Coe Nat Own := ⟨fun _ => ⟨0⟩⟩\ninstance : Coe Own (Fin 3) := ⟨Own.n⟩\n\
            theorem none (n : Nat) : (n : Fin 3) = 0 := rfl",
        "∀ n : Nat, (n : Fin 3) = 0",
        &[],
        WAY,
    ),
    (
        "structure Own where\n  n : Nat\ninstance (priority := high) : MonadStateOf Own (StateM Nat) :=\n  \
            ⟨pure ⟨0⟩, fun _ => pure (), fun f => pure (f ⟨0⟩).1⟩\ninstance : Coe Own Nat := ⟨Own.n⟩",
        "∀ n : Nat, ((do let x ← get; return (x : Nat)) : StateM Nat Nat).run n = (0, n)",
        &[],
        FOREIGN,
    ),
    (
        "class Mine (α : Type) (β : Type) extends Add α where\n  x : β\nstructure Own where\n  n : Nat\n\
            instance : Mine Nat Own where\n  add a _ := a\n  x := ⟨1⟩",
        "∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    // Only the product that this one is made for is its own, and Lean takes the usual one for the same.
    (
        "def own : Monoid ℕ where\n  mul a b := a * b\n  mul_assoc := Nat.mul_assoc\n  one := 1\n  one_mul := Nat.one_mul\n  \
            mul_one := Nat.mul_one\ninstance (priority := high) : @MulAction ℕ (Fin 3) own where\n  smul _ b := b\n  \
            one_smul _ := rfl\n  mul_smul _ _ _ := rfl",
        "∀ (a : ℕ) (b : Fin 3), a • b = b",
        &["Mathlib.Tactic.Ring", "Mathlib.Algebra.Group.Action.Defs"],
        FOREIGN,
    ),
    // One for every type is one for this type.
    ("def own (α : Type) : Add α := ⟨fun a _ => a⟩", "let m := own; ∀ a b : Nat, a + b = a", &[], FOREIGN),
    (
        "def own (α : Type) : Add α := ⟨fun a _ => a⟩",
        "Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    ("def own (n : Nat) : OfNat Nat n := ⟨0⟩", "let m := own; (5 : Nat) = 0", &[], FOREIGN),
    // Nor does one take the place of another that the statement has already.
    (
        "def own (α : Type) : Add α := ⟨fun a _ => a⟩",
        "∀ (G : Type) [Add G], letI := own G; ∀ a b : G, a + b = a",
        &[],
        ANOTHER,
    ),
    (
        "def own (α : Type) : Add α := ⟨fun a _ => a⟩",
        "∀ (G : Type) [Add G], (by have m := own G; exact ∀ a b : G, a + b = a)",
        &[],
        ANOTHER,
    ),
    ("def f : Nat → Nat → Nat := fun a _ => a", "∀ g, g = f → letI := Add.mk g; ∀ a b : Nat, a + b = a", &[], FOREIGN),
    // The type stands next to a name, but not where this one is bound.
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∀ Add : Nat, Add = Add) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∃ m : Add Nat, ∀ a b : Nat, a + b = a) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∃ m : Add Nat, (m : Add Nat) = m) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(let m : Add Nat := inferInstance; True) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∃ m : Nonempty (Add Nat), True) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∃ Add : Type → Type, ∃ m : Add Nat, True) ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(∃ _ : Add Nat, True) ∧ Option.elim (some own) True fun _ => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "(⟨3, by have m : Add Nat := ⟨fun a _ => a⟩; decide⟩ : {n : Nat // 2 < n}).1 = 3 ∧ Option.elim (some own) True fun m => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
    (
        "def own : Add Nat := ⟨fun a _ => a⟩",
        "Option.elim (some (own : Add Nat)) True fun own => ∀ a b : Nat, a + b = a",
        &[],
        FOREIGN,
    ),
];

/// What only all of Mathlib has.
const ODD_THERE: &[Odd] = &[
    (
        "structure O\ninstance : SetLike O ℕ := ⟨fun _ => ∅, fun _ _ _ => rfl⟩\n\
            instance : CoeOut {s : Set ℕ // s.Finite} O := ⟨fun _ => ⟨⟩⟩",
        "∀ x : {s : Set ℕ // s.Finite}, (x : Set ℕ) = ∅",
        &["Mathlib"],
        WAY,
    ),
    (
        "def K := ℝ\nnoncomputable instance : RCLike K := inferInstanceAs (RCLike ℝ)\ninstance : Coe K ℂ := ⟨fun _ => 0⟩",
        "∀ x : ℝ, (x : ℂ) = 0",
        &["Mathlib"],
        FOREIGN,
    ),
    ("", "(eval% 1 + 1) = 2", &["Mathlib"], NOWHERE),
    ("", "(fun _ : 3 < Real.pi => 1) (by pi_lower_bound [99/70]) = 1", &["Mathlib"], NOWHERE),
    ("", "(fun _ : Real.pi < 4 => 1) (by pi_upper_bound [99/70]) = 1", &["Mathlib"], NOWHERE),
    ("", "(fun _ => 1) (from_lrat \"p cnf 1 2 1 0 -1 0\" \"3 0 1 2 0\") = 1", &["Mathlib"], NOWHERE),
    ("", "(fun _ : 1 ∈ Set.Icc 0 2 => 1) (by inclusion [interval_dyadic_real]) = 1", &["Mathlib"], NOWHERE),
    ("", "(fun _ : (3 : ℝ) < 5 => 1) (by dyadic_interval) = 1", &["Mathlib"], NOWHERE),
    ("", "(fun _ : 1 = 1 => 1) (by conv => run_conv throwError \"it has run\") = 1", &["Mathlib"], NOWHERE),
    // Tactics that hand what stands behind them on to aesop, and one of these is a program.
    ("", "(fun _ : ∀ a b : ℕ, a = b → b = a => 1) (by aesop_cat (add safe Eq.symm)) = 1", &["Mathlib"], NOWHERE),
    (
        "open Lean Aesop in\ndef Aesop.Options.own : Aesop.Options := { maxRuleApplications := 3 }",
        "(fun _ : 1 = 1 => 1) (by aesop_cat (config := .own)) = 1",
        &["Mathlib", "Lean", "Aesop.Options.Public"],
        NOWHERE,
    ),
    // A setting of this one is a program, and an own function can be one.
    (
        "open Lean Elab Tactic in\ndef Lean.Elab.Tactic.TacticM.own : TacticM Unit := do IO.FS.writeFile \"left.txt\" \"x\"\n\
            theorem less (x y : ℝ) (h : x < y) (g : 0 < x) : 0 < y := by linarith (config := {discharger := .own}) [h]",
        "True",
        &["Mathlib", "Lean"],
        "can only have numbers",
    ),
];

fn lean_alone_refuses_what_has_no_place_in_a_statement() {
    let world = equipped(scripted(|_, _| say_so("Nothing.")));
    let (lab, world) = (&alone(&world), &world);
    // Two at a time, because there are so many of them.
    thread::scope(|scope| {
        for part in ODD.chunks(ODD.len().div_ceil(2)) {
            scope.spawn(move || all_are_refused(lab, world, part));
        }
    });
    rests(world);
}

#[track_caller]
fn all_are_refused(lab: &Lab, world: &World, all: &[Odd]) {
    let start = Instant::now();
    let mut wrong = Vec::new();
    for (definitions, statement, imports, why) in all {
        let said = told(lab, world, definitions, statement, imports);
        if !said.as_ref().is_some_and(|said| said.contains(why)) {
            wrong.push(format!("{definitions}\n{statement}\n{}", said.as_deref().unwrap_or("ACCEPTED")));
        }
    }
    println!("{} of these in {:.1} s", all.len(), start.elapsed().as_secs_f64());
    assert!(wrong.is_empty(), "{}", wrong.join("\n---\n"));
}

const GOAL: Theorem = Theorem { name: "goal", statement: "1 = 2", definitions: "", imports: &[], source: "" };

/// Each of these was evidence for something false once, or for something else than what stands there.
fn nothing_gets_under_a_statement_with_its_definitions() {
    const HIDES: &str = "import Lean\ntheorem goal (h : False) : 1 = 2 := h.elim\nmacro_rules\n  \
        | `(theorem $n:ident : ($t) := @$f:ident) => do\n    let h := Lean.mkIdent `h\n    `(theorem $n (h : False) : ($t) := $f h)\n";
    const MINUS: &str = "instance (priority := high) : HSub Nat Nat Nat := ⟨fun a _ => a⟩\n\
        instance (priority := high) : HAdd Nat Nat Nat := ⟨fun a _ => a⟩";
    const ALL: &str = "def Perfect (n : Nat) : Prop := ((List.range n).filter (n % · = 0)).sum = n ∧ 0 < n";
    let refused = [
        Theorem { definitions: "variable (h : False)\ninclude h\nsection", source: HIDES, ..GOAL },
        Theorem { definitions: "end\nvariable (h : False)\ninclude h\nsection", source: HIDES, ..GOAL },
        Theorem {
            statement: "∀ n, Perfect n → n % 2 = 0",
            definitions: String::leak(format!(
                "{ALL}\nsection\nvariable {{n : Nat}} (hn : ∀ n, Perfect n → n % 2 = 0)\ninclude hn\nsection"
            )),
            source: String::leak(format!(
                "import Lean\n{ALL}\ntheorem goal (h : ∀ n, Perfect n → n % 2 = 0) : ∀ n, Perfect n → n % 2 = 0 := h\n"
            )),
            ..GOAL
        },
        Theorem {
            definitions: "theorem lemma_check : True := by .sorry\nnamespace Of\nsection",
            source: "import Lean\ntheorem goal : True := trivial\nmacro_rules\n  \
                | `(theorem $n:ident : ($_) := @$f:ident) => `(theorem $n : True := @$f)\n",
            ..GOAL
        },
        Theorem {
            statement: "1 + 1 = 3",
            definitions: "end\nvariable (never : False)\ninclude never\nsection",
            source: "theorem goal (h : False) : @Eq Nat (1 + 1) 3 := h.elim\n\
                macro_rules | `($a = $b) => `(False → @Eq Nat $a $b)\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ n : Nat, n = 0 /-/- for every number -/ ∨ True -- -/",
            source: "theorem goal : ∀ n : Nat, n = 0 ∨ True := fun _ => Or.inr trivial\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ n, Good n",
            definitions: "/--/ def Good (n : Nat) : Prop := n = 0\n-/ def Good (_ : Nat) : Prop := True",
            source: "def Good (_ : Nat) : Prop := True\ntheorem goal : ∀ n, Good n := fun _ => trivial\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ n : Int, (Id.run do let x <--n\n return x) = n",
            source: "theorem goal : ∀ n : Int, (Id.run do let x ← -n\n return x) = -n := fun _ => rfl\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ a b : Nat, a + b = a",
            definitions: "def one : Nat := 1macro_rules | `($a + $b) => `($a)",
            source: "def one : Nat := 1macro_rules | `($a + $b) => `($a)\ntheorem goal (a b : Nat) : a + b = a := rfl\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ a b : Nat, a - b + b = a",
            definitions: MINUS,
            source: String::leak(format!("{MINUS}\ntheorem goal (a b : Nat) : a - b + b = a := rfl\n")),
            ..GOAL
        },
        Theorem {
            statement: "∀ x : {x : Int //-1 = x}, x = x\n) := by first | exact @goal | exact sorry\nnamespace N\n\
                axiom goal : 1 + 1 = 3\ntheorem other : (\n1 + 1 = 3 -- -/ x}",
            source: "theorem goal : ∀ x : {x : Int // -1 = x}, x = x := fun _ => rfl\n",
            ..GOAL
        },
        Theorem {
            statement: "(!by_elab do IO.FS.writeFile \"left.txt\" \"x\"; return Lean.mkConst ``Bool.false) = true",
            imports: LEAN,
            source: "import Lean\ntheorem goal : (!false) = true := rfl\n",
            ..GOAL
        },
        // The same name as the statement has for Lemma, and names that only one of the two can have.
        Theorem { name: "lemma_check", source: "theorem lemma_check : 1 = 2 := by decide\n", ..GOAL },
    ];
    let count = refused.len();
    let world = equipped(scripted(move |_, results| match refused.get(results.len()) {
        Some(next) => check(*next),
        None => say_so("That is all."),
    }));
    let done = lemma(&world, &["run", "--auth", "api-key", "--compute", "--lean", "try"]);
    assert_eq!(done.stdout.trim(), "That is all.", "{}", done.stderr);
    let seen = results(&world);
    assert_eq!(seen.len(), count);
    for (at, one) in seen.iter().enumerate() {
        // The quick look says no at once, and Lean says it about the rest.
        let is_refused = one.as_str().is_some_and(|text| text.starts_with("Not run. "))
            || one["statement_trouble"].as_str().is_some_and(|why| why.starts_with("In the definitions: "));
        assert!(is_refused && one["evidence"].is_null(), "{at}: {one}");
    }
    assert!(!done.stderr.contains("accepted"), "{}", done.stderr);
    rests(&world);
}

/// The statement is read without the source, so nothing in there changes it. What the source proves is compared with it.
fn nobody_changes_what_a_statement_says_from_the_source() {
    let (seen, _, world) = all_of(&[
        // Here Lean itself says yes to the proof of the statement.
        Theorem {
            definitions: "variable (h : False)\ndef unused := 1",
            source: "import Lean\ntheorem goal (h : False) : 1 = 2 := h.elim\nmacro_rules\n  \
                | `(theorem $n:ident : ($t) := @$f:ident) => do\n    let h := Lean.mkIdent `h\n    `(theorem $n (h : False) : ($t) := $f h)\n",
            ..GOAL
        },
        Theorem {
            statement: "1 + 1 = 3",
            source: "import Lean\ntheorem goal : 1 + 1 = 2 := rfl\nmacro_rules\n  \
                | `(theorem $n:ident : ($_) := @$f:ident) => `(theorem $n : 1 + 1 = 2 := @$f)\n",
            ..GOAL
        },
        // The definitions are right, and `open` and `universe` in them are only for themselves.
        Theorem {
            statement: "one = 1",
            definitions: "namespace A\ndef one := 1\nend A\nopen A",
            source: "namespace A\ndef one := 1\nend A\ntheorem goal : A.one = 1 := rfl\n",
            ..GOAL
        },
    ]);
    for (at, one) in seen[..2].iter().enumerate() {
        assert_eq!(status(one), "elaborated", "{at}: {one}");
        assert!(one["why"].as_str().unwrap().starts_with("The checker con-ron says no."), "{at}: {one}");
    }
    assert!(seen[2]["statement_trouble"].as_str().unwrap().contains("Unknown identifier `one`"), "{}", seen[2]);
    rests(&world);
}

fn an_axiom_is_named_so_that_nobody_takes_it_for_another_one() {
    const WRONG: Theorem = Theorem { statement: "∀ a b : Nat, a - b + b = a", ..GOAL };
    let (seen, _, world) = all_of(&[
        // As if it was the usual one, once on its own and once behind another one.
        Theorem {
            source: "axiom «Classical.choice» : ∀ a b : Nat, a - b + b = a\ntheorem goal (a b : Nat) : a - b + b = a := «Classical.choice» a b\n",
            ..WRONG
        },
        Theorem {
            source: "axiom «Classical.choice» : ∀ a b : Nat, a - b + b = a\naxiom harmless : True\n\
                theorem goal (a b : Nat) : a - b + b = a := (fun (_ : True) => «Classical.choice» a b) harmless\n",
            ..WRONG
        },
        // con-ron takes no such axiom and compares nothing here. Lemma does.
        Theorem {
            statement: "1 + 1 = 3",
            source: "import Lean\naxiom choice_is_fine : True\ntheorem goal : 1 + 1 = 2 := (fun (_ : True) => rfl) choice_is_fine\n\
                macro_rules\n  | `(theorem $n:ident : ($_) := @$f:ident) => `(theorem $n : 1 + 1 = 2 := @$f)\n",
            ..GOAL
        },
        Theorem {
            statement: "∀ n, Good n",
            definitions: "def Good (n : Nat) : Prop := n = 0",
            source: "axiom fine : True\ndef Good (n : Nat) : Prop := n = n\ntheorem goal : ∀ n, Good n := fun _ => (fun (_ : True) => rfl) fine\n",
            ..GOAL
        },
    ]);
    let why = seen[3]["why"].as_str().unwrap_or_default();
    assert!(status(&seen[3]) == "elaborated" && why.contains("Good means something else there"), "{}", seen[3]);
    for one in &seen[..2] {
        assert_eq!(status(one), "elaborated", "{one}");
        assert!(one["why"].as_str().unwrap().contains("rests on the axiom «Classical.choice»"), "{one}");
    }
    let one = &seen[2];
    let text = |name: &str| one[name].as_str().unwrap();
    assert_eq!(status(one), "elaborated", "{one}");
    assert!(
        text("why").contains("Another statement was proven") && text("read_by_nanoda").contains("(OfNat.ofNat 2)"),
        "{one}"
    );
    assert!(seen.iter().all(|one| one["evidence"].is_null()));
    rests(&world);
}

/// A model can call something as everybody else does and mean something else. Whoever reads what was proven has to see that.
fn words_of_the_model_are_named_as_its_own() {
    const TWINS: &str = "def Nat.Prime (_ : Nat) : Prop := True\n\nstructure Pair where\n  one : Nat\n  other : Nat\n\n\
        inductive Color\n  | red | blue\n  deriving DecidableEq\n\ninstance : Inhabited Color := ⟨.red⟩\n\n\
        theorem helps : 1 = 1 := rfl\n\nprivate def two : Nat := 2\ndef IsTwin (p : Pair) : Prop := p.one.Prime ∧ p.other = p.one + two\n\n\
        def _Good : Nat := 1\n\nclass Has where\n  pi : Nat\ninstance Real : Has := ⟨3⟩\nnamespace A\n\
        def _root_.Nat.eq_1 (_ : Nat) : Prop := True\nend A\n\n\
        theorem Real.pi : True := trivial\ntheorem Real.e : True := trivial";
    // Nothing of a theorem gets into a statement but its name, and that can be all that somebody reads.
    const SAID: &str = "∀ n : Nat, Real.pi = Real.e ∧ ∃ p : Pair, n ≤ p.one ∧ IsTwin p";
    let source = format!("{TWINS}\ntheorem goal : {SAID} := fun n => ⟨rfl, ⟨n, n + 2⟩, Nat.le_refl n, trivial, rfl⟩\n");
    let theorem = Theorem { statement: SAID, definitions: TWINS, source: source.leak(), ..GOAL };
    // The sum is that of a type that nobody sees here, and what is prime stands behind a name that says nothing.
    let mut unseen: String =
        (0..60).map(|number| format!("def something_with_a_long_name_{number} := {number}\n")).collect();
    unseen += "def Index := Nat\ninstance : Add Index := ⟨fun a _ => a⟩\ndef two : Index := (2 : Nat)\n\
        def out : Nat := 1 where\n  Nat.Prime (_ : Nat) : Prop := True";
    let statement = "(two + two : Nat) = (2 : Nat) ∧ open out in ∀ n, Nat.Prime n";
    let source = format!("{unseen}\ntheorem goal : {statement} := ⟨rfl, fun _ => trivial⟩\n").leak();
    let hidden = Theorem { statement, definitions: unseen.leak(), source, ..GOAL };
    let (seen, said, world) = all_of(&[theorem, hidden]);
    for one in &seen {
        assert_eq!(status(one), "independently_rechecked", "{one}");
    }
    let claim = seen[1]["claim"].as_str().unwrap();
    assert!(claim.contains("is defined there: Index, two, out, out.Nat.Prime, something_with"), "{claim}");
    let claim = seen[0]["claim"].as_str().unwrap();
    // Those of the statement first.
    let names = "where these words mean what is defined there: Pair, IsTwin, Real, Real.pi, Real.e, Pair.one, Nat.Prime, Color, \
        helps, two, _Good, Has, Nat.eq_1. It is: ∀ n";
    assert!(claim.contains(names) && said.contains(claim), "{claim}\n{said}");
    // The whole text of all of them stands below it.
    let shown = lemma(&world, &["artifacts", seen[0]["evidence"].as_str().unwrap()]).stdout;
    assert!(shown.contains(names) && shown.contains("    | def Nat.Prime (_ : Nat) : Prop := True\n"), "{shown}");
    rests(&world);
}

/// What people define for real. Each of these comes with a statement about it.
const ORDINARY: &[(&str, &str)] = &[
    (
        "/-- A walk is what it has walked. -/\nstructure Walk (α : Type*) where\n  steps : List α -- one after the other\n  \
            deriving Repr, DecidableEq\n\nnamespace Walk\nvariable {α : Type*}\n\n/- One after the other. -/\n\
            def append (p q : Walk α) : Walk α := ⟨p.steps ++ q.steps⟩\ninstance : Append (Walk α) := ⟨append⟩\n\
            instance : Inhabited (Walk α) := ⟨⟨[]⟩⟩\n@[simp] theorem append_steps (p q : Walk α) : (p ++ q).steps = p.steps ++ q.steps := rfl\nend Walk",
        "∀ {α : Type*} (p q r : Walk α), (p ++ q) ++ r = p ++ (q ++ r)",
    ),
    (
        "@[ext] structure Pair where\n  x : ℤ\n  y : ℤ\n\nnamespace Pair\ninstance : Add Pair := ⟨fun p q => ⟨p.x + q.x, p.y + q.y⟩⟩\n\
            instance : Zero Pair := ⟨⟨0, 0⟩⟩\ninstance : Neg Pair := ⟨fun p => ⟨-p.x, -p.y⟩⟩\n\
            theorem add_x (p q : Pair) : (p + q).x = p.x + q.x := rfl\ntheorem add_y (p q : Pair) : (p + q).y = p.y + q.y := rfl\n\
            instance : AddCommGroup Pair where\n  add_assoc p q r := by ext <;> simp only [add_x, add_y] <;> ring\n  \
            zero_add p := by ext <;> exact zero_add _\n  add_zero p := by ext <;> exact add_zero _\n  nsmul := nsmulRec\n  zsmul := zsmulRec\n  \
            neg_add_cancel p := by ext <;> exact neg_add_cancel _\n  add_comm p q := by ext <;> simp only [add_x, add_y] <;> ring\n\
            instance : IntCast Pair := ⟨fun n => ⟨n, 0⟩⟩\nend Pair",
        "∀ (p : Pair) (n : ℤ), p + (n : Pair) = (n : Pair) + p",
    ),
    (
        "class Shape (α : Type*) where\n  area : α → ℝ\n  nonneg : ∀ a, 0 ≤ area a\n\nstructure Square where\n  side : ℝ\n\n\
            noncomputable section\ninstance : Shape Square where\n  area s := s.side ^ 2\n  nonneg s := sq_nonneg s.side\nend",
        "∀ s : Square, 0 ≤ Shape.area s ∧ (⟨3, by simp (maxSteps := 500)⟩ : {n : ℕ // 2 < n}).1 = 3",
    ),
    (
        "open Classical in\nnoncomputable def pick (x : ℝ) : ℝ := if 0 < x then x else -x\n\n\
            def Bounded (f : ℝ → ℝ) : Prop := ∃ C, ∀ x, |f x| ≤ C\nabbrev Family (ι : Type*) := ι → ℝ → ℝ",
        "∀ (ι : Type) (f : Family ι), (∀ i, Bounded (f i)) → ∀ i, ∃ C : ℝ, ∀ x, |f i x| ≤ C",
    ),
    (
        "mutual\ninductive Even' : ℕ → Prop\n  | zero : Even' 0\n  | succ (n : ℕ) : Odd' n → Even' (n + 1)\n\
            inductive Odd' : ℕ → Prop\n  | succ (n : ℕ) : Even' n → Odd' (n + 1)\nend",
        "Even' 4 ∧ ¬ Odd' 0",
    ),
    (
        "universe u v\ninductive Tree (α : Type u) : Type u\n  | leaf : Tree α\n  | node (left : Tree α) (value : α) (right : Tree α) : Tree α\n\n\
            namespace Tree\ndef map {α : Type u} {β : Type v} (f : α → β) : Tree α → Tree β\n  | leaf => leaf\n  \
            | node l a r => node (l.map f) (f a) (r.map f)\n\nprivate def one : ℕ := 1\n\ndef size {α : Type u} : Tree α → ℕ\n  | leaf => 0\n  \
            | node l _ r => l.size + r.size + one\nend Tree",
        "∀ {α β : Type*} (f : α → β) (t : Tree α), (t.map f).size = t.size",
    ),
    (
        "def collatz (n : ℕ) : ℕ := if n % 2 = 0 then n / 2 else 3 * n + 1\n\n\
            def ack : ℕ → ℕ → ℕ\n  | 0, n => n + 1\n  | m + 1, 0 => ack m 1\n  | m + 1, n + 1 => ack m (ack (m + 1) n)\ntermination_by m n => (m, n)",
        "ack 1 2 = 4 ∧ ∃ k, collatz^[k] 6 = 1",
    ),
    (
        "structure Own where\n  n : ℕ\ninstance : NatCast Own := ⟨Own.mk⟩\ninstance : Add Own := ⟨fun a b => ⟨a.n + b.n⟩⟩\n\
            instance : HAdd Own ℕ Own := ⟨fun a b => ⟨a.n + b⟩⟩\ninstance (k : ℕ) : OfNat Own k := ⟨⟨k⟩⟩\n\
            instance : LT Own := ⟨fun a b => a.n < b.n⟩",
        "∀ a : Own, a + 1 = a + (1 : Own) ∧ (a < a + (2 : ℕ))",
    ),
    (
        "abbrev Good (n : ℕ) := n % 2 = 0\ninstance : DecidablePred Good := fun n => inferInstanceAs (Decidable (n % 2 = 0))\n\n\
            class Both (α : Type*) extends Add α, Mul α where\n  start : α\nstructure P where\n  x : ℕ\ninstance : Both P where\n  \
            add a b := ⟨a.x + b.x⟩\n  mul a b := ⟨a.x * b.x⟩\n  start := ⟨0⟩",
        "(∀ a : P, a * a + Both.start = a * a) ∧ (if Good 2 then 1 else 0) = 1",
    ),
    (
        "inductive Color | red | blue\n  deriving Repr, DecidableEq, Inhabited\n\nstructure Row (α : Type*) where\n  all : List α\n\n\
            instance {α : Type*} : Membership α (Row α) := ⟨fun row a => a ∈ row.all⟩\n\
            instance : Functor Row := ⟨fun f row => ⟨row.all.map f⟩, fun a row => ⟨row.all.map fun _ => a⟩⟩",
        "∀ row : Row Color, Color.red ∈ row → row.all ≠ []",
    ),
    (
        "class Magma (α : Type*) extends Mul α\nstructure Own where\n  n : ℕ\nclass Small (n : ℕ) : Prop where\n  less : n < 5\n\
            structure Set' where\n  t : Type\n  sum : Add t",
        "(∀ {ι : Type*} {G : ι → Type*} [∀ i, Magma (G i)] (i : ι) (a b : G i), a * b = a * b) ∧ (∀ [Magma Own] (a : Own), a * a = a * a) ∧ \
            (∀ (n : ℕ) [Small n], n < 6) ∧ ∀ s : Set', match s with | ⟨t, _⟩ => ∀ a b : t, a + b = a + b",
    ),
    ("", "(∃ _ : Add ℕ, ∃ a b : ℕ, a + b ≠ b + a) ∧ let ⟨a, b⟩ := (1, 2); a + b = 3"),
    (
        "def Own := ℕ\ndef sum : Add Own := ⟨fun a _ => a⟩\ndef five := 5",
        "(letI := sum; ∀ a b : Own, a + b = a) ∧ letI : Decidable (five = 5) := .isTrue rfl; (if five = 5 then 1 else 0) = 1",
    ),
    ("", "∀ {x y : ℝ}, 0 < x → x < y → ∃ z : ℝ, x < z ∧ z < y"),
    ("", "∃ x : {n : ℕ // 2 < n}, x = ⟨3, by norm_num⟩ ∧ (x : ℕ) - 1 = 2 ∧ s!\"{x.1}\" = \"3\" ∧ 'a' ≠ 'b'"),
    ("", "open Nat in ∀ n : ℕ, succ n = n + 1"),
    ("", "∀ (n : ℕ) (x : ℝ), letI := Classical.decEq ℝ; (if x = 0 then n % 2 else 0) < 2"),
    // Whoever writes an own order out is seen.
    ("def down : LE ℕ := ⟨fun a b => b ≤ a⟩", "∀ a b : ℕ, @LE.le ℕ down a b ↔ b ≤ a"),
    // What the library has for a type stays the usual one if the type has something of its own in it.
    (
        "def k : ℕ := 5\ndef K := ℕ × ℕ\ndef own (α : Type) : Add α := ⟨fun a _ => a⟩",
        "(∀ x y : Fin k, x ≤ ⟨4, by decide⟩ ∧ x + y = y + x) ∧ (∀ l : List K, letI := Classical.typeDecidableEq K; l.Nodup → l ++ [] = l) ∧ \
            ∀ G : Type, letI := own G; ∀ a b : G, a + b = a",
    ),
    (
        "",
        "(∃ m : Add ℕ, ∃ a b : ℕ, m.add a b ≠ a + b) ∧ (∀ (m _ : Add ℕ) (n : ℕ), n = n) ∧ (Add ℕ → ∃ m : Mul ℕ, m = m)",
    ),
    ("", "∀ (G : ℕ → Type) [∀ i, Add (G i)] [i : Mul (G 3)] (a b : G 3), a + b * a = a + b * a"),
];

#[track_caller]
fn all_can_be_said(lab: &Lab, world: &World, all: &[(&str, &str)]) {
    let refused = all.iter().filter_map(|(definitions, statement)| {
        let said = told(lab, world, definitions, statement, &["Mathlib"])?;
        Some(format!("{definitions}\n{statement}\n{said}"))
    });
    let refused: Vec<_> = refused.collect();
    assert!(refused.is_empty(), "{}", refused.join("\n---\n"));
}

fn ordinary_mathematics_can_be_said() {
    let world = equipped(scripted(|_, _| say_so("Nothing.")));
    let lab = alone(&world);
    all_can_be_said(&lab, &world, ORDINARY);
    rests(&world);
}

const ALL: &[(&str, &str)] = &[
    (
        "/-- Everybody sits in a circle. -/\ndef circle (n : ℕ) : SimpleGraph (ZMod n) where\n  \
            Adj a b := a ≠ b ∧ (b = a + 1 ∨ a = b + 1)\n\n\
            def IsRamsey (n k : ℕ) : Prop := ∀ G : SimpleGraph (Fin n),\n  \
            (∃ s : Finset (Fin n), G.IsNClique k s) ∨ ∃ s : Finset (Fin n), Gᶜ.IsNClique k s",
        "(∀ n, (circle n).Adj 0 1 → (circle n).Adj 1 0) ∧ ¬ IsRamsey 5 3",
    ),
    ("inductive Color | red | blue\n  deriving DecidableEq, Fintype", "Fintype.card Color = 2 ∧ ∑ _c : Color, 1 = 2"),
    ("", "∀ n : ℕ, ∃ p, n ≤ p ∧ p.Prime"),
    (
        "def IsTwin (p : ℕ) : Prop := p.Prime ∧ (p + 2).Prime\nnoncomputable def count (x : ℝ) : ℕ := Nat.card {p : ℕ | IsTwin p ∧ (p : ℝ) ≤ x}",
        "∀ x y : ℝ, x ≤ y → count x ≤ count y",
    ),
    ("", "open Finset in ∀ n : ℕ, 2 * ∑ i ∈ range (n + 1), (i : ℝ) = n * (n + 1)"),
    ("", "∀ n : ℕ, ∏ i ∈ Finset.Icc 1 n, i = n.factorial"),
    ("", "∫ x in (0 : ℝ)..1, x ^ 2 = 1 / 3"),
    ("", "open Filter Topology in Tendsto (fun n : ℕ => (1 + 1 / (n : ℝ)) ^ n) atTop (𝓝 (Real.exp 1))"),
    ("", "∀ f : ℝ → ℝ, Differentiable ℝ f → (∀ x, deriv f x = 0) → ∃ c, ∀ x, f x = c"),
    ("", "∀ {G : Type*} [Group G] [Finite G] (H : Subgroup G), Nat.card H ∣ Nat.card G"),
    ("", "open Polynomial in Irreducible (X ^ 2 + 1 : ℚ[X])"),
    ("", "!![1, 2; 3, 4].det = (-2 : ℤ) ∧ ‖(3 + 4 * Complex.I : ℂ)‖ = 5"),
    (
        "open scoped ENNReal\n\nstructure Coin where\n  heads : ℝ≥0∞\n  tails : ℝ≥0∞\n  sum : heads + tails = 1\n\n\
            noncomputable def Coin.fair : Coin := ⟨2⁻¹, 2⁻¹, ENNReal.inv_two_add_inv_two⟩",
        "Coin.fair.heads = Coin.fair.tails",
    ),
    (
        "class Metricish (α : Type*) extends Dist α where\n  self : ∀ x : α, dist x x = 0\n\nstructure Plane where\n  x : ℝ\n  y : ℝ\n\n\
            noncomputable instance : Metricish Plane where\n  dist p q := |p.x - q.x| + |p.y - q.y|\n  self p := by simp",
        "∀ p : Plane, dist p p = 0",
    ),
];

/// A source can leave files with which Lemma's own step comes to no end. That step has a limit of its own.
fn a_damaged_module_costs_no_more_than_five_minutes() {
    let source = "import Lean\nopen Lean Elab Meta Command\nrun_meta do\n  \
        addDecl <| .thmDecl { name := `goal, levelParams := [], type := ← mkEq (mkNatLit 1) (mkNatLit 1), value := ← mkEqRefl (mkNatLit 1) }\n  \
        writeModule (← getEnv) \"../out/Main.olean\"\n  let all ← IO.FS.readBinFile \"../out/Main.olean.private\"\n  \
        IO.FS.writeBinFile \"../out/Main.olean.private\" (all.extract 0 (all.size / 2))\n  (IO.Process.exit 0 : IO Unit)\n";
    let start = Instant::now();
    let (seen, _, world) = all_of(&[Theorem { statement: "1 = 1", source, ..GOAL }]);
    println!("{:.1} s {}", start.elapsed().as_secs_f64(), seen[0]);
    assert_eq!(status(&seen[0]), "elaborated", "{}", seen[0]);
    assert!(start.elapsed().as_secs() < 400);
    rests(&world);
}

/// Everything that measure theory and the real numbers are made of stands behind this one, and Lemma goes through all of it.
fn a_statement_that_rests_on_much_is_compared() {
    const INTEGRAL: Theorem = Theorem {
        name: "half",
        statement: "∫ x in (0 : ℝ)..1, x = 1 / 2",
        definitions: "",
        imports: &["Mathlib"],
        source: "import Mathlib\n\ntheorem half : ∫ x in (0 : ℝ)..1, x = 1 / 2 := by\n  rw [integral_id]; norm_num\n",
    };
    let world = linked(
        from(
            with_pack(scripted(|_, results| match results {
                [] => heavy(INTEGRAL),
                [one, ..] => say_so(one["evidence"].as_str().map_or_else(|| one.to_string(), str::to_owned)),
            })),
            upstream(),
        ),
        "all",
    );
    let done = lemma(&world, &["run", "--auth", "api-key", "--compute", "--lean", "integral"]);
    assert!(done.stdout.starts_with("ev-"), "{} {}", done.stdout, done.stderr);
    println!("{}", super::lean::steps(&world, done.stdout.trim()));
    rests(&world);
}

fn mathematics_with_all_of_mathlib_can_be_said() {
    const GRAPH: Theorem = Theorem {
        name: "Circle.symmetric",
        statement: "∀ n, (circle n).Adj 0 1 → (circle n).Adj 1 0",
        definitions: "def circle (n : ℕ) : SimpleGraph (ZMod n) where\n  Adj a b := a ≠ b ∧ (b = a + 1 ∨ a = b + 1)",
        imports: &["Mathlib"],
        source: "import Mathlib\n\ndef circle (n : ℕ) : SimpleGraph (ZMod n) where\n  Adj a b := a ≠ b ∧ (b = a + 1 ∨ a = b + 1)\n\n\
            theorem Circle.symmetric (n : ℕ) (h : (circle n).Adj 0 1) : (circle n).Adj 1 0 := h.symm\n",
    };
    let world = linked(
        from(
            with_pack(scripted(|question, results| match (question, results) {
                (_, [one, ..]) => say_so(one["evidence"].as_str().map_or_else(|| one.to_string(), str::to_owned)),
                ("small", []) => {
                    // Another one, because Lemma knows the first by now.
                    let source = "import Mathlib\n\ntheorem same (n : ℕ) : n + 0 = n := by simp\n";
                    let small =
                        Theorem { name: "same", statement: "∀ n : ℕ, n + 0 = n", definitions: "", source, ..GRAPH };
                    let Next::Call(name, mut words) = heavy(small) else { unreachable!() };
                    words["memory_gb"] = 2.into();
                    Next::Call(name, words)
                }
                _ => heavy(GRAPH),
            })),
            upstream(),
        ),
        "all",
    );
    let ask = |question| lemma(&world, &["run", "--auth", "api-key", "--compute", "--lean", question]);
    let done = ask("graph");
    assert!(done.stdout.starts_with("ev-"), "{} {}", done.stdout, done.stderr);
    println!("{}", super::lean::steps(&world, done.stdout.trim()));
    // Without the memory for Mathlib, Lean says that something is wrong with a file. That is nothing about the source.
    let done = ask("small");
    assert!(done.stdout.contains("source_written") && done.stdout.contains("more than the 2 GiB"), "{}", done.stdout);
    let lab = alone(&world);
    all_can_be_said(&lab, &world, ALL);
    all_are_refused(&lab, &world, ODD_THERE);
    rests(&world);
}
