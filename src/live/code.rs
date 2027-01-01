//! Colors for programs: words of the language, text, numbers and remarks, and nothing else. This reads one line at a time and
//! understands no grammar. Where it is wrong, a color is wrong, and never a letter.

use crate::screen::{Ink, Look, RESET};

#[derive(Debug)]
pub struct Language {
    words: &'static str,
    /// What begins a remark that ends with the line.
    remark: &'static [&'static str],
    /// What begins and ends a longer one.
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    /// Three quotes begin a text that can have several lines.
    has_long_text: bool,
}

const C: &str = " alignas alignof auto bool break case catch char class co_await co_return co_yield concept const const_cast consteval \
    constexpr constinit continue decltype default delete do double dynamic_cast else enum explicit export extern false float for \
    friend goto if inline int long mutable namespace new noexcept nullptr operator private protected public register \
    reinterpret_cast requires return short signed sizeof static static_assert static_cast struct switch template this throw true \
    try typedef typename union unsigned using virtual void volatile while ";

static PYTHON: Language = Language {
    words: " False None True and as assert async await break case class continue def del elif else except finally for from global \
        if import in is lambda match nonlocal not or pass raise return try while with yield self ",
    remark: &["#"],
    block: None,
    quotes: "\"'",
    has_long_text: true,
};
static RUST: Language = Language {
    words: " Self as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut \
        pub ref return self static struct super trait true type unsafe use where while bool char f32 f64 i8 i16 i32 i64 i128 isize \
        str u8 u16 u32 u64 u128 usize ",
    remark: &["//"],
    block: Some(("/*", "*/")),
    quotes: "\"'",
    has_long_text: false,
};
static CPP: Language =
    Language { words: C, remark: &["//"], block: Some(("/*", "*/")), quotes: "\"'", has_long_text: false };
static LEAN: Language = Language {
    words: " Prop Sort Type abbrev axiom by calc case class constructor def deriving do else end example exact from fun have if import \
        in inductive instance intro intros lemma let macro match mutual namespace noncomputable obtain of open partial private \
        protected rcases refine return rfl rw section show simp sorry structure suffices syntax then theorem universe unsafe \
        variable where with omega decide norm_num ring linarith induction cases apply ",
    remark: &["--"],
    block: Some(("/-", "-/")),
    quotes: "\"",
    has_long_text: false,
};
static JSON: Language =
    Language { words: " true false null ", remark: &["//"], block: None, quotes: "\"", has_long_text: false };
static POWERSHELL: Language = Language {
    words: " begin break catch class continue data do dynamicparam else elseif end enum exit filter finally for foreach function if \
        in param process return switch throw trap try until using while ",
    remark: &["#"],
    block: Some(("<#", "#>")),
    quotes: "\"'",
    has_long_text: false,
};
static BASH: Language = Language {
    words: " case do done elif else esac export fi for function if in local readonly return select set shift then unset until while ",
    remark: &["#"],
    block: None,
    quotes: "\"'",
    has_long_text: false,
};

/// The language with this name or this end of a file name. Others are shown as they are.
pub fn language(name: &str) -> Option<&'static Language> {
    Some(match &*name.split([' ', ',', '{']).next()?.to_ascii_lowercase() {
        "python" | "py" | "python3" | "sage" => &PYTHON,
        "rust" | "rs" => &RUST,
        "c" | "cpp" | "c++" | "cc" | "cxx" | "h" | "hpp" => &CPP,
        "lean" | "lean4" => &LEAN,
        "json" | "jsonc" | "jsonl" => &JSON,
        "powershell" | "ps1" | "pwsh" | "ps" => &POWERSHELL,
        "bash" | "sh" | "shell" | "zsh" => &BASH,
        _ => return None,
    })
}

/// What a line begins in the middle of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Inside {
    #[default]
    Nothing,
    /// A remark with so many others around it.
    Remark(usize),
    /// A text that ends with three of these.
    Text(char),
}

fn is_word(one: char) -> bool {
    one.is_alphanumeric() || one == '_'
}

/// Adds a line in color to `out`, on this ground, and says what the next one begins in.
pub fn paint(out: &mut String, text: &str, language: &Language, inside: Inside, base: &str, look: Look) -> Inside {
    let mut inside = inside;
    let mut at = 0;
    let mut put = |ink: Option<Ink>, text: &str| match ink.map(|ink| look.ink(ink)).filter(|ink| !ink.is_empty()) {
        Some(ink) => out.extend([ink, text, RESET, base]),
        None => out.push_str(text),
    };
    while at < text.len() {
        let rest = &text[at..];
        let length = match inside {
            Inside::Remark(depth) => {
                let (open, close) = language.block.unwrap_or(("\n", "\n"));
                // Only some languages have one remark in another, and nobody writes the first mark twice in the others.
                let (end, depth) = match (rest.find(close), rest.find(open)) {
                    (Some(end), other) if other.is_none_or(|other| end < other) => (end + close.len(), depth - 1),
                    (_, Some(other)) => (other + open.len(), depth + 1),
                    _ => (rest.len(), depth),
                };
                inside = if depth == 0 { Inside::Nothing } else { Inside::Remark(depth) };
                put(Some(Ink::Remark), &rest[..end]);
                end
            }
            Inside::Text(quote) => {
                let end = rest.find(&String::from_iter([quote; 3])).map(|end| end + 3);
                inside = if end.is_some() { Inside::Nothing } else { inside };
                let end = end.unwrap_or(rest.len());
                put(Some(Ink::Text), &rest[..end]);
                end
            }
            Inside::Nothing => {
                let one = rest.chars().next().unwrap_or_default();
                let before = text[..at].chars().next_back();
                if let Some((open, _)) = language.block.filter(|(open, _)| rest.starts_with(open)) {
                    inside = Inside::Remark(1);
                    put(Some(Ink::Remark), open);
                    open.len()
                } else if language.remark.iter().any(|mark| rest.starts_with(mark))
                    && !(one == '#' && before.is_some_and(|before| is_word(before) || "$&{".contains(before)))
                {
                    put(Some(Ink::Remark), rest);
                    rest.len()
                } else if language.quotes.contains(one) {
                    let three = String::from_iter([one; 3]);
                    if language.has_long_text && rest.starts_with(&three) {
                        inside = Inside::Text(one);
                        put(Some(Ink::Text), &three);
                        three.len()
                    } else {
                        let end = string(rest, one);
                        // In Rust this can be a lifetime, and in C++ a part of a number.
                        let is_letter = |text: &str| text.starts_with('\\') || text.chars().count() == 1;
                        let is_text = end > 1 && !(one == '\'' && before.is_some_and(is_word));
                        let is_text =
                            is_text && (one != '\'' || !std::ptr::eq(language, &RUST) || is_letter(&rest[1..end - 1]));
                        let is_key = std::ptr::eq(language, &JSON) && rest[end..].trim_start().starts_with(':');
                        let ink = if is_key { Ink::Keyword } else { Ink::Text };
                        put(is_text.then_some(ink), &rest[..if is_text { end } else { 1 }]);
                        if is_text { end } else { 1 }
                    }
                } else if one == '#' && std::ptr::eq(language, &CPP) && text[..at].trim().is_empty() {
                    let end = rest[1..].trim_start().find(|one: char| !is_word(one));
                    let end = end.map_or(rest.len(), |end| end + rest.len() - rest[1..].trim_start().len());
                    put(Some(Ink::Keyword), &rest[..end]);
                    end
                } else if one.is_ascii_digit() {
                    let is_part = |one: char| is_word(one) || one == '.';
                    let end = rest.find(|one| !is_part(one)).unwrap_or(rest.len());
                    // The end of 1..n belongs to the dots.
                    let end = rest[..end].find("..").unwrap_or(end);
                    put(Some(Ink::Number), &rest[..end]);
                    end
                } else if is_word(one) {
                    let end = rest.find(|one| !(is_word(one) || one == '\'')).filter(|_| std::ptr::eq(language, &LEAN));
                    let end = end.unwrap_or_else(|| rest.find(|one| !is_word(one)).unwrap_or(rest.len()));
                    let word = &rest[..end];
                    let is_known =
                        language.words.contains(&format!(" {word} ")) && !matches!(before, Some('.' | '$' | '-'));
                    put(is_known.then_some(Ink::Keyword), word);
                    end
                } else {
                    put(None, &rest[..one.len_utf8()]);
                    one.len_utf8()
                }
            }
        };
        at += length;
    }
    inside
}

/// How long a text in quotes is that ends in this line, or 1.
fn string(text: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (at, one) in text.char_indices().skip(1) {
        if is_escaped {
            is_escaped = false;
        } else if one == '\\' {
            is_escaped = true;
        } else if one == quote {
            return at + 1;
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What has which color, for everything that has one.
    fn inks(name: &str, text: &str) -> Vec<(Ink, String)> {
        let (language, mut inside, mut found) = (language(name).unwrap(), Inside::Nothing, Vec::new());
        for line in text.lines() {
            let mut out = String::new();
            inside = paint(&mut out, line, language, inside, "", Look::Dark);
            let mut plain = String::new();
            for (at, part) in out.split('\x1b').enumerate() {
                let (style, text) = if at == 0 { ("", part) } else { part.split_once('m').unwrap() };
                plain += text;
                let style = format!("\x1b{style}m");
                let ink = [Ink::Keyword, Ink::Text, Ink::Number, Ink::Remark]
                    .into_iter()
                    .find(|ink| Look::Dark.ink(*ink) == style);
                found.extend(ink.map(|ink| (ink, text.to_owned())));
            }
            assert_eq!(plain, line);
        }
        found
    }

    fn of(ink: Ink, name: &str, text: &str) -> String {
        inks(name, text).into_iter().filter(|(one, _)| *one == ink).map(|(_, text)| text + "|").collect()
    }

    #[test]
    fn a_program_has_colors_where_it_should() {
        let python = "def f(n):  # a remark\n    \"\"\"Long\n    text\"\"\"\n    return 'it''s' if n > 1.5 else \"#\"";
        assert_eq!(of(Ink::Keyword, "python", python), "def|return|if|else|");
        assert_eq!(of(Ink::Remark, "python", python), "# a remark|");
        assert_eq!(of(Ink::Text, "python", python), "\"\"\"|Long|    text\"\"\"|'it'|'s'|\"#\"|");
        assert_eq!(of(Ink::Number, "python", python), "1.5|");
        let rust = "fn f<'a>(x: &'a str) -> char { 'x' } /* one /* two */\nstill */ let y = 1..n; // end";
        assert_eq!(of(Ink::Keyword, "rust", rust), "fn|str|char|let|");
        assert_eq!(of(Ink::Text, "rust", rust), "'x'|");
        assert_eq!(of(Ink::Remark, "rust", rust), "/*| one /*| two */|still */|// end|");
        assert_eq!(of(Ink::Keyword, "cpp", "#include <gmp.h>\nint main() { return 1'000; }"), "#include|int|return|");
        let lean = "theorem h' (n : ℕ) : n + 0 = n := by simp -- done";
        assert_eq!(of(Ink::Keyword, "lean", lean), "theorem|by|simp|");
        assert_eq!(of(Ink::Keyword, "json", "{\"a\": [1, true, \"b\"]}"), "\"a\"|true|");
        assert_eq!(of(Ink::Keyword, "ps1", "foreach ($in in $all) { $x }"), "foreach|in|");
        assert_eq!(of(Ink::Remark, "bash", "echo ${#x} $# # so"), "# so|");
        assert!(language("text").is_none() && language("").is_none());
    }

    #[test]
    fn no_letter_ever_changes() {
        let mut state = 9_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        let parts = [
            "def", " ", "\"", "'", "\"\"\"", "#", "/*", "*/", "/-", "-/", "--", "//", "\\", "1", ".", "é", "研", "x",
            "<#", "#>", "\n",
        ];
        for name in ["python", "rust", "cpp", "lean", "json", "ps1", "bash"] {
            for _ in 0..3_000 {
                inks(name, &(0..next(16)).map(|_| parts[next(parts.len())]).collect::<String>());
            }
        }
    }
}
