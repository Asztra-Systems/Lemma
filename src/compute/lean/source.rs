//! What a model writes for Lean, as text: what it imports, whether a statement is one, and what Lean has said about it.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::screen::visible;

/// What the theorem is called that has the statement and nothing else. The checkers look for it.
pub const CHECKED: &str = "lemma_check";

/// Where the next word begins after blanks and comments. Nothing if a comment has no end.
fn skip(text: &str, mut at: usize) -> Option<usize> {
    let mut depth = 0;
    loop {
        let rest = &text[at..];
        let Some(next) = rest.chars().next() else { return (depth == 0).then_some(at) };
        if depth == 0 && ["/--", "/-!"].iter().any(|start| rest.starts_with(start)) {
            // Lean takes these three signs together, so in `/--/` nothing ends.
            (depth, at) = (1, at + 3);
        } else if rest.starts_with("/-") {
            (depth, at) = (depth + 1, at + 2);
        } else if depth > 0 && rest.starts_with("-/") {
            (depth, at) = (depth - 1, at + 2);
        } else if depth == 0 && rest.starts_with("--") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if depth > 0 || next.is_whitespace() {
            at += next.len_utf8();
        } else {
            return Some(at);
        }
    }
}

/// Whether every reader takes this part of a name for the same.
pub fn is_plain(part: &str) -> bool {
    part.bytes().next().is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_'!?".contains(&byte))
}

/// This part of a name so that no two different names look the same, for people and in what Lemma compares. Without these marks
/// a dot in it would look like its end.
pub fn written(part: &str) -> String {
    if is_plain(part) {
        return part.to_owned();
    }
    format!("«{}»", part.escape_debug().to_string().replace('»', "\\u{bb}"))
}

/// Whether Lean can take this for the name of a theorem, and nothing for anything else.
pub fn is_theorem_name(name: &str) -> bool {
    let is_part = |part: &str| {
        part.chars().next().is_some_and(|first| first.is_alphabetic() || first == '_')
            && part.chars().all(|one| one.is_alphanumeric() || "_'!?".contains(one) || ('₀'..='₉').contains(&one))
    };
    name.len() <= 200 && name.split('.').all(is_part) && name.split('.').next() != Some(CHECKED)
}

pub fn is_module_name(name: &str) -> bool {
    let is_part =
        |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    name.len() <= 200 && name.split('.').all(is_part)
}

/// A source without what stands at its top, which is about other modules.
#[derive(Debug, PartialEq, Eq)]
pub struct Source {
    pub imports: Vec<String>,
    /// It also wants to run what is in them.
    pub is_meta: bool,
    /// Every line is where it was.
    pub body: String,
}

impl Source {
    pub fn read(text: &str) -> Option<Self> {
        let word = |at: usize| text[at..].split(|one: char| one.is_whitespace()).next().unwrap_or_default();
        let (mut imports, mut is_meta) = (Vec::new(), false);
        let mut at = skip(text, 0)?;
        if word(at) == "module" {
            at = skip(text, at + "module".len())?;
        }
        loop {
            // These two can also belong to what comes after the imports, and then they stay there.
            let (mut next, mut is_run) = (at, false);
            while let own @ ("public" | "meta") = word(next) {
                is_run |= own == "meta";
                next = skip(text, next + own.len())?;
            }
            if word(next) != "import" {
                break;
            }
            next = skip(text, next + "import".len())?;
            if word(next) == "all" {
                next = skip(text, next + "all".len())?;
            }
            let name = word(next);
            if !is_module_name(name) {
                return None;
            }
            imports.push(name.to_owned());
            is_meta |= is_run;
            at = skip(text, next + name.len())?;
        }
        let lines = text[..at].matches('\n').count();
        // What follows in the same line keeps its place in it.
        let before = text[..at].rsplit('\n').next().unwrap_or_default().chars().map(|_| ' ');
        Some(Self { imports, is_meta, body: "\n".repeat(lines) + &before.collect::<String>() + &text[at..] })
    }
}

/// Everything at the top of a file. Lean reads public parts of modules only like this, which takes a fraction of the memory, and
/// everything in the file can be used from outside. It is one line, so the lines after it are those of the source and one more.
pub fn header(imports: &[String], is_meta: bool) -> String {
    let mut text = "module".to_owned();
    for name in imports {
        text += &format!(" public import {name}");
        if is_meta {
            text += &format!(" public meta import {name}");
        }
    }
    text + " @[expose] public section\n"
}

/// These have no place in a statement, nor in what it needs: they leave something open, change what other words mean, or run
/// something. Whoever reads a statement should not have to think of them.
const ODD: &str = "admit axiom binder_predicate builtin_initialize by_elab command_elab declare_syntax_cat dsimproc elab \
    elab_rules extern implemented_by include_str infix infixl infixr initialize macro macro_rules meta native native_decide \
    notation notation3 opaque partial postfix prefix run_cmd run_elab run_meta run_tac set_option simproc simproc_decl \
    sorry sorryAx syntax term_elab unsafe";

const WORD: &str = "Not run. `statement` or `definitions` has a word that has no place there, or a command such as #eval. No word that \
    leaves something open, runs something or changes what others mean can be in them: sorry, admit, axiom, opaque, partial, \
    unsafe, notation, infix, macro, syntax, elab, simproc, initialize, run_cmd, by_elab, include_str, set_option, native_decide, \
    implemented_by and others like them.";
const COMMENT: &str = "Not run. `statement` has no comments, and nothing that reads like one, so write `- -1` and `// -1` with a space. \
    `meaning` is the place for words. In `definitions` a comment begins after a space, has an end, and is not `/-/` or `/--/`.";
const TEXT: &str = "Not run. A text in quotes in `statement` or `definitions` has no clear end. It cannot be a raw one, and it cannot have \
    `--` or `/-` in it.";
const GAP: &str = "Not run. `statement` has a long gap in it, so somebody could miss what comes after that. Close it.";
const BLANKS: &str = "Not run. `statement` has a tab, or a text in quotes with a line end or two blanks in a row. Where Lemma shows it \
    in one line, each of these looks like one blank. Write \\t, \\n or \\x20 in a text.";
const ALIKE: &str = "Not run. `statement` or `definitions` has a letter that looks like another one, such as a Greek or Cyrillic A, so somebody could take two \
    names or two texts in it for the same. Write a usual letter, or \\u0410 in a text, and Set.uIoc for the Greek I of Mathlib.";
const HIDDEN: &str = "Not run. `statement` or `definitions` has a sign that nobody can see. Leave it out.";

/// Letters of other alphabets that nobody can tell from a Latin one, and the signs for ohm, kelvin and ångström, which are letters for
/// Lean and look like others. With one of these, `∃ K K : ℕ, K < K` is true. Lean takes Cyrillic ones only in quotes and in « ».
/// What Unicode has for old Greek has no place either, because it has some of the usual letters a second time.
const DOUBLES: &str = "\u{391}\u{392}\u{395}\u{396}\u{397}\u{399}\u{39a}\u{39c}\u{39d}\u{39f}\u{3a1}\u{3a4}\u{3a5}\u{3a7}\
    \u{3bf}\u{3dc}\u{3f2}\u{3f3}\u{3f4}\u{3f9}\u{2126}\u{212a}\u{212b}\
    \u{405}\u{406}\u{408}\u{410}\u{412}\u{415}\u{41a}\u{41c}\u{41d}\u{41e}\u{420}\u{421}\u{422}\u{425}\
    \u{430}\u{435}\u{43e}\u{440}\u{441}\u{443}\u{445}\u{455}\u{456}\u{458}\u{4bb}\u{501}\u{51b}\u{51d}\
    \u{110}\u{131}\u{132}\u{133}\u{138}\u{13f}\u{140}\u{149}\u{17f}";

/// Besides those: accented and old Greek with the Coptic letters beside it, accents that belong to the letter before them, and wide
/// letters.
fn is_alike(one: char) -> bool {
    DOUBLES.contains(one)
        || matches!(one, '\u{3ca}'..='\u{3d0}' | '\u{3d2}'..='\u{3d4}' | '\u{3d7}'..='\u{3ef}' | '\u{3f7}'..='\u{3fb}'
            | '\u{1f00}'..='\u{1fff}' | '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}' | '\u{ff00}'..='\u{ffef}')
}

/// What is wrong with a statement or with the definitions for one, as far as their words show that. This is only a quick look with an
/// answer that helps. Lean itself decides about every part of both later, so nothing rests on it that this finds everything. Where it
/// cannot know how Lean reads something, it says no.
pub fn odd(text: &str, is_statement: bool) -> Option<&'static str> {
    let is_word = |one: char| one.is_ascii_alphanumeric() || "_'!?".contains(one);
    if visible(text) != text || text.chars().any(|one| one.is_whitespace() && !one.is_ascii()) {
        return Some(HIDDEN);
    }
    if is_statement && text.contains(is_alike) {
        return Some(ALIKE);
    }
    if is_statement && text.split(|one: char| !one.is_whitespace()).any(|gap| gap.len() > 40) {
        return Some(GAP);
    }
    // A sign in quotes can be a line end as well, and a name between « and » can have blanks in it.
    let is_quoted = |part: &str| part.contains(['\n', '\r']) || part.contains("  ");
    let names = || text.split('«').skip(1).filter_map(|name| name.split('»').next());
    if is_statement && (text.contains('\t') || text.contains("'\n'") || names().any(is_quoted)) {
        return Some(BLANKS);
    }
    if is_statement && ["--", "/-", "-/"].iter().any(|sign| text.contains(sign)) {
        return Some(COMMENT);
    }
    let (mut at, mut before) = (0, "");
    while let Some(first) = text[at..].chars().next() {
        let rest = &text[at..];
        let mut length = first.len_utf8();
        let is_comment = rest.starts_with("--") || rest.starts_with("/-");
        if ["--", "/-", "-/"].iter().any(|sign| rest.starts_with(sign)) {
            // People and Lean do not always see the same end in these.
            let is_clear = !["/-/", "/--/", "-/"].iter().any(|sign| rest.starts_with(sign))
                && text[..at].chars().next_back().is_none_or(char::is_whitespace);
            match skip(text, at).filter(|_| is_clear) {
                Some(next) => length = next - at,
                None => return Some(COMMENT),
            }
        } else if first == '"' {
            // After an r a backslash means nothing.
            let end = end_of_text(rest).filter(|_| before != "r" && before != "#");
            match end.filter(|end| !["--", "/-", "-/"].iter().any(|sign| rest[..*end].contains(sign))) {
                // There can be more of Lean between braces, as in s!"{x}".
                Some(end) if rest[..end].contains('{') && odd(&rest[1..end - 1], is_statement).is_some() => {
                    return Some(WORD);
                }
                Some(end) if is_statement && is_quoted(&rest[..end]) => return Some(BLANKS),
                Some(end) => length = end,
                None => return Some(TEXT),
            }
        } else if first == '#' {
            // The number of elements of s is #s. Every longer word is a command, or can be one.
            let word = rest[1..].split(|one| !is_word(one)).next().unwrap_or_default();
            if word.len() > 2 && word.starts_with(|one: char| one.is_ascii_lowercase()) {
                return Some(WORD);
            }
        } else if is_word(first) {
            let word = rest.split(|one| !is_word(one)).next().unwrap_or_default();
            length = word.len();
            // Lean ends a number where a letter comes, and signs such as ! can stand before a word.
            let mut own =
                word.split(['\'', '!', '?']).map(|one| one.trim_start_matches(|one: char| one.is_ascii_digit()));
            // After a single dot it is a part of a name, if there is a name before the dot.
            let is_part = before == "." && {
                let name = &text[..at - 1];
                let last = name.rsplit(|one| !is_word(one)).next().unwrap_or_default();
                name.ends_with([')', '»']) || last.starts_with(|one: char| one.is_ascii_alphabetic() || one == '_')
            };
            if !is_part && own.any(|own| ODD.split(' ').any(|odd| odd == own)) {
                return Some(WORD);
            }
        }
        // A definition says as much as the statement that needs it. Only its comments can be in any language.
        if !is_comment && rest[..length].contains(is_alike) {
            return Some(ALIKE);
        }
        before = if rest[..length].chars().next().is_some_and(char::is_whitespace) { "" } else { &rest[..length] };
        at += length;
    }
    None
}

fn end_of_text(rest: &str) -> Option<usize> {
    let mut is_escaped = false;
    for (at, one) in rest.char_indices().skip(1) {
        match one {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return Some(at + 1),
            _ => {}
        }
    }
    None
}

/// The statement as a theorem, with this in the place of its proof.
pub fn answer(header: &str, statement: &str, proof: &str) -> String {
    format!("{header}theorem {CHECKED} : (\n{statement}\n) := {proof}\n")
}

/// One thing that Lean has said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub severity: String,
    pub kind: String,
    /// The line in the source and the column, both from 1 and 0 like in Lean.
    pub line: u64,
    pub column: u64,
    pub text: String,
}

impl Message {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    /// Nothing is wrong with what is there. It is not all yet.
    pub fn is_open_goal(&self) -> bool {
        self.kind == "Tactic.unsolvedGoals"
    }

    pub fn is_sorry(&self) -> bool {
        self.kind == "hasSorry"
    }
}

/// Reads what Lean prints with `--json`. Whatever is no message is left out: a program in the source can print as well.
/// `before` lines at the top are not the model's.
pub fn messages(printed: &[u8], before: u64) -> Vec<Message> {
    #[derive(Deserialize)]
    struct Place {
        line: u64,
        column: u64,
    }
    #[derive(Deserialize)]
    struct Said {
        severity: String,
        kind: String,
        data: String,
        pos: Place,
    }
    let read = |line: &str| {
        let Said { severity, kind, data, pos } = serde_json::from_str(line).ok()?;
        let line = pos.line.saturating_sub(before);
        Some(Message { severity, kind, line, column: pos.column, text: data.trim_end().to_owned() })
    };
    // What Lean thinks of the first line is nothing for whoever has not written it, unless nothing works because of that.
    let is_theirs = |one: &Message| one.line > 0 || one.is_error();
    String::from_utf8_lossy(printed).lines().filter_map(read).filter(is_theirs).collect()
}

/// So many messages go to the model, each no longer than this, and together no longer than that.
const MOST: usize = 12;
const LONGEST: usize = 2_000;
const ALL: usize = 12_000;

/// The messages for the model, what is wrong first, and how many are left out. Advice about style is none of its business now.
pub fn told(messages: &[Message]) -> (Value, usize) {
    let mut sorted: Vec<_> = messages.iter().filter(|one| !one.kind.starts_with("linter.")).collect();
    sorted.sort_by_key(|one| match &*one.severity {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    });
    let (mut left, mut told) = (ALL, Vec::new());
    for one in sorted.iter().take(MOST) {
        let end = one.text.floor_char_boundary(LONGEST.min(left));
        if end == 0 {
            break;
        }
        left -= end;
        let text = if end < one.text.len() { format!("{} [...]", &one.text[..end]) } else { one.text.clone() };
        told.push(json!({"line": one.line, "column": one.column, "severity": one.severity, "text": text}));
    }
    let count = sorted.len() - told.len();
    (told.into(), count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> (Vec<String>, bool, String) {
        let Source { imports, is_meta, body } = Source::read(text).unwrap();
        (imports, is_meta, body)
    }

    #[test]
    fn what_a_source_imports_is_taken_out_and_every_line_stays_where_it_is() {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        let usual = "import Mathlib\nimport Std.Data.HashMap -- why\n\nopen Nat\n";
        assert_eq!(read(usual), (names(&["Mathlib", "Std.Data.HashMap"]), false, "\n\n\nopen Nat\n".into()));
        // What runs while Lean reads the file stays what it is.
        let first = "module\npublic meta import Lean\npublic meta def five : Nat := 5\n";
        assert_eq!(read(first), (names(&["Lean"]), true, "\n\npublic meta def five : Nat := 5\n".into()));
        assert_eq!(read("import A\nmeta def x := 1"), (names(&["A"]), false, "\nmeta def x := 1".into()));
        let new = "/- a /- b -/ -/ module\npublic meta import Lean\npublic import all Init.Core\npublic theorem x : True := trivial\n";
        let (imports, is_meta, body) = read(new);
        assert_eq!((imports, is_meta), (names(&["Lean", "Init.Core"]), true));
        assert_eq!(body, "\n\n\npublic theorem x : True := trivial\n");
        assert_eq!(read("theorem x : True := trivial"), (vec![], false, "theorem x : True := trivial".into()));
        assert_eq!(read("import A theorem x"), (names(&["A"]), false, "         theorem x".into()));
        assert_eq!(read(""), (vec![], false, String::new()));
        for odd in ["import", "import a;b", "import ../x", "/- import A", "/--/ import A", "import «A B»"] {
            assert_eq!(Source::read(odd), None, "{odd}");
        }
    }

    #[test]
    fn names_are_written_so_that_no_two_look_the_same() {
        let names = ["x_1'", "a.b", "", "1", "∀", "\u{430}", "a\u{200b}", "a».«b"];
        let looks = ["x_1'", "«a.b»", "«»", "«1»", "«∀»", "«\u{430}»", "«a\\u{200b}»", "«a\\u{bb}.«b»"];
        assert_eq!(names.map(written), looks);
    }

    #[test]
    fn what_has_no_place_is_named_before_lean_begins() {
        for good in [
            "∀ n : ℕ, 0 < n → n ≠ 0",
            "∃ f : ℕ → ℕ, (∀ x, f x = x) ∧ f 1 = ({1} : Finset ℕ).card",
            "∀ s : String, s ≠ \") := trivial\" ∨ s.front = ')'",
            "∀ (s : Finset ℕ) (a : Lean.Syntax), #s ≥ 0 ∧ a.prefix = (f a).prefix ∧ #(s.image f) ≤ #s",
            "∀ h' : Char, p h' ')' ∧ α' ⊆ f '' s ∧ xs[0]'h = 1 - -1 ∧ {x // x < 1} = t",
            "x ∈ 1...n ∧ n! = 0x1f",
        ] {
            assert_eq!(odd(good, true), None, "{good}");
        }
        let fine = "/-- Not a macro. -/\ndef a := 1 -- no notation /- here\n/- one /- in -/ syntax -/\ntheorem b : a = 1 := by simp [a]";
        assert_eq!(odd(fine, false), None);
        for word in [
            "(sorry : Prop)",
            "True\n#eval 1",
            "s!\"{by_elab run}\" = t",
            "x²sorry",
            // Lean reads each of these in another way than it looks.
            "def one : Nat := 1macro_rules | `($a) => `(1)",
            "1run_cmd x",
            "!sorry",
            "x ∈ 1...by_elab run",
            "by .sorry",
            "f 1.sorry",
            "f 'a'sorry",
            "h ?sorry",
        ] {
            assert_eq!(odd(word, false), Some(WORD), "{word}");
        }
        for comment in [
            "/--/ def a := 1\n-/ def a := 2",
            "/-/ def a := 1 -/",
            "{x : Int //-1 = x} -- -/",
            "let x <--n",
            "a -/",
            "/- a",
            "a--b",
        ] {
            assert_eq!(odd(comment, false), Some(COMMENT), "{comment}");
        }
        for quoted in ["\"a", "r\"\\\" sorry \"", "r#\"\"#", "\" -- \"", "'\"' -- a\"b\""] {
            assert_eq!(odd(quoted, false), Some(TEXT), "{quoted}");
        }
        for hidden in ["def a\u{200b} := 1", "def a := 1 -- so\u{2028}def b := 2", "\"a\u{a0}b\"", "\"\u{2800}\""] {
            assert_eq!(odd(hidden, false), Some(HIDDEN), "{hidden}");
        }
        for alike in [
            "∃ K \u{212a} : ℕ, K < \u{212a}",
            "∀ n, \u{39d}at.Prime n",
            "\"a\" ≠ \"\u{430}\"",
            "\u{2126} = \u{3a9}",
            "\u{3cc} < \u{1f79}",
            "∃ ό ó : ℕ, ό < ó",
            "∃ M \u{3fa} : ℕ, M < \u{3fa}",
            "∃ ι \u{131} : ℕ, ι < \u{131}",
            "∃ \u{d0} \u{110} : ℕ, \u{d0} < \u{110}",
            "\"\u{e9}\" ≠ \"e\u{301}\"",
        ] {
            assert_eq!(odd(alike, true), Some(ALIKE), "{alike}");
        }
        assert_eq!(
            odd("∀ (Ω : Type) (Γ Δ : Set Ω) (α β ε κ ν ρ χ : ℝ), 0 < 𝕜 ∧ ℂ = 𝓞 ∧ \"a\" ≠ \"\\u0430\"", true),
            None
        );
        // Whoever writes Greek can do so beside a definition.
        assert_eq!(odd("def a := 1 -- \u{391}\u{3c5}\u{3c4}\u{3cc}", false), None);
        assert_eq!(odd("def Bad : Prop := ∃ K \u{212a} : ℕ, K < \u{212a}", false), Some(ALIKE));
        assert_eq!(odd("def a := \"\u{430}\" -- \u{430}", false), Some(ALIKE));
        assert_eq!(odd(&format!("n = 0{}∨ True", "\n".repeat(41)), true), Some(GAP));
        assert_eq!(odd(&format!("n = 0{}∨ True", " ".repeat(40)), true), None);
        // With one blank in the place of each of these, it would say something else.
        for text in
            ["\"a  b\".length = 4", "\"a\nb\" ≠ t", "\"\t\".length = 1", "c ≠ '\n'", "«a  b» = 1", "True ∧\tTrue"]
        {
            assert_eq!(odd(text, true), Some(BLANKS), "{text}");
        }
        assert_eq!(odd("\"a b\\n\\t\\x20 c\" ≠ s ∧\n  True  ∧ «a b» = ' '", true), None);
        assert_eq!(odd("def a := \"b  c\"", false), None);
        // A statement has none at all, wherever Lean would see one.
        for text in ["True -- so", "n = 0 /-/- for every number -/ ∨ True -- -/", "s ≠ \"--\"", "x --1 = 1"] {
            assert_eq!(odd(text, true), Some(COMMENT), "{text}");
        }
    }

    #[test]
    fn only_names_get_into_what_lemma_writes() {
        for name in ["goal", "Nat.add_comm'", "A.B.x₁", "höhe", "_x", "is_ok?"] {
            assert!(is_theorem_name(name), "{name}");
        }
        assert!(
            !is_theorem_name("lemma_check") && !is_theorem_name("lemma_check.x") && is_theorem_name("a.lemma_check")
        );
        for name in ["", "a b", "a.", ".a", "1a", "a:b", "(a)", "a\nb", "a;b", "by", "«a b»"] {
            assert!(!is_theorem_name(name) || name == "by", "{name}");
        }
        assert!(is_module_name("Mathlib.Data.Nat.Prime.Basic") && !is_module_name("A/B") && !is_module_name("A..B"));
    }

    #[test]
    fn what_lean_says_is_read_and_cut_short() {
        let said = |severity: &str, kind: &str, line: u64, data: &str| {
            json!({"severity": severity, "kind": kind, "data": data, "pos": {"line": line, "column": 2}, "fileName": "x"})
                .to_string()
        };
        let printed = [
            said("warning", "linter.unusedVariables", 3, "unused"),
            said("information", "[anonymous]", 3, "10"),
            "what the source has printed".into(),
            said("error", "Tactic.unsolvedGoals", 4, "unsolved goals\n⊢ 1 = 2\n"),
            said("error", "[anonymous]", 5, &"ä".repeat(3_000)),
        ];
        let all = messages(printed.join("\r\n").as_bytes(), 1);
        assert_eq!(all.len(), 4);
        assert!(all[2].is_error() && all[2].is_open_goal() && !all[3].is_open_goal() && all[2].line == 3);
        let (told, left) = told(&all);
        assert_eq!((told.as_array().unwrap().len(), left), (3, 0));
        assert_eq!(
            (told[0]["text"].as_str().unwrap(), &told[2]["severity"]),
            ("unsolved goals\n⊢ 1 = 2", &json!("information"))
        );
        assert!(told[1]["text"].as_str().unwrap().len() < 2_010);
        let many: Vec<_> = (0..30).map(|_| all[2].clone()).collect();
        assert_eq!(super::told(&many).1, 18);
    }
}
