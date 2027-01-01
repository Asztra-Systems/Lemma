//! What a program or public source code uses that gives other numbers here than on Linux, although it compiles without a word.

use std::collections::BTreeSet;

/// These take or return a `long`, or are one.
const LONG: [&str; 20] = [
    "lround",
    "lroundf",
    "lroundl",
    "lrint",
    "lrintf",
    "lrintl",
    "strtol",
    "strtoul",
    "stol",
    "stoul",
    "atol",
    "labs",
    "ldiv",
    "LONG_MAX",
    "LONG_MIN",
    "ULONG_MAX",
    "int_fast32_t",
    "uint_fast32_t",
    "get_si",
    "get_ui",
];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Odd {
    /// How it uses `long`, each way once.
    pub long: Vec<String>,
    pub has_rand: bool,
    /// Whether it takes a number from a std::mt19937 itself and does not leave that to a distribution.
    pub has_twister: bool,
}

impl Odd {
    pub fn of(text: &str) -> Self {
        let text = without_words(text);
        let words = split(&text);
        let word = |at: Option<usize>| at.and_then(|at| words.get(at)).copied().unwrap_or_default();
        let mut odd = Self::default();
        let (mut seen, mut twisters) = (BTreeSet::new(), BTreeSet::new());
        for (at, one) in words.iter().enumerate() {
            let (before, after) = (word(at.checked_sub(1)), word(Some(at + 1)));
            let is_it = match *one {
                "long" => ![before, after].iter().any(|word| matches!(*word, "long" | "double")),
                one => LONG.contains(&one) || is_long_number(one) || is_long_call(one),
            };
            if is_it && seen.insert(*one) {
                odd.long.push((*one).to_owned());
            }
            if before == "mt19937" || before == "&" && word(at.checked_sub(2)) == "mt19937" {
                twisters.insert(*one);
            }
            odd.has_twister |= twisters.contains(one) && after == "(" && word(Some(at + 2)) == ")";
            // Another name before it makes it something that the program has made itself.
            let is_other = before != "return" && before.ends_with(is_part) || matches!(before, "." | ">");
            odd.has_rand |= *one == "rand" && !is_other && matches!(after, "(" | ")" | ",");
        }
        odd
    }
}

fn is_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The words, the numbers and every other mark.
fn split(text: &str) -> Vec<&str> {
    let (mut all, mut left) = (Vec::new(), text.trim_start());
    while let Some(first) = left.chars().next() {
        let is_number = first.is_ascii_digit() || first == '.' && left[1..].starts_with(|c: char| c.is_ascii_digit());
        let mut before = first;
        let mut goes_on = |c: char| {
            let is_sign = matches!(c, '+' | '-') && matches!(before, 'e' | 'E' | 'p' | 'P');
            before = c;
            is_part(c) || is_number && (matches!(c, '.' | '\'') || is_sign)
        };
        let end = if is_number || is_part(first) {
            left.find(|c| !goes_on(c)).unwrap_or(left.len())
        } else {
            first.len_utf8()
        };
        all.push(&left[..end]);
        left = left[end..].trim_start();
    }
    all
}

/// Such as 1UL or 0x7fL, but neither 1ull nor 1.5L.
fn is_long_number(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    let digits = word.trim_end_matches(['u', 'l']);
    let exponent = if digits.starts_with("0x") { 'p' } else { 'e' };
    word.starts_with(|first: char| first.is_ascii_digit())
        && matches!(&word[digits.len()..], "l" | "ul" | "lu")
        && digits.ends_with(|last: char| last.is_ascii_hexdigit())
        && !digits.contains(['.', exponent])
}

/// Such as __builtin_popcountl, or mpz_set_ui of GMP.
fn is_long_call(word: &str) -> bool {
    if let Some(name) = word.strip_prefix("__builtin_") {
        let is_overflow = |name: &str| {
            let name = name.trim_start_matches(['s', 'u']);
            ["addl", "subl", "mull"].contains(&name)
        };
        return ["clzl", "ctzl", "ffsl", "clrsbl", "popcountl", "parityl"].contains(&name)
            || LONG.contains(&name)
            || name.strip_suffix("_overflow").is_some_and(is_overflow);
    }
    word.starts_with("mp") && word.split('_').skip(1).any(|part| matches!(part, "ui" | "si"))
}

/// A program without its comments and strings. It is good enough to look for a word in it, and for nothing else.
fn without_words(text: &str) -> String {
    let (mut kept, mut left) = (String::new(), text);
    while let Some(first) = left.chars().next() {
        let is_digit = first == '\'' && kept.ends_with(|before: char| before.is_ascii_alphanumeric());
        let end = |mark: &str, from: usize| left[from..].find(mark).map_or(left.len(), |at| from + at + mark.len());
        let skipped = match first {
            '/' if left.starts_with("//") => end("\n", 2),
            '/' if left.starts_with("/*") => end("*/", 2),
            '"' | '\'' if !is_digit => {
                let mut is_escaped = false;
                let is_end = |(_, one): &(usize, char)| {
                    let is_it = *one == first && !is_escaped || *one == '\n';
                    is_escaped = *one == '\\' && !is_escaped;
                    is_it
                };
                left.char_indices().skip(1).find(is_end).map_or(left.len(), |(at, _)| at + 1)
            }
            _ => {
                kept.push(first);
                left = &left[first.len_utf8()..];
                continue;
            }
        };
        kept.push(' ');
        left = &left[skipped..];
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_that_uses_long_hears_of_it() {
        for (text, long) in [
            ("long n = 1;", &["long"][..]),
            ("unsigned long f();", &["long"]),
            ("std::vector<long> a;", &["long"]),
            ("long long n;", &[]),
            ("long double x;", &[]),
            ("// how long this takes\nint a;", &[]),
            ("int a; /* as long as\nit is long */ int b;", &[]),
            ("puts(\"so \\\"long\\\" ago\");", &[]),
            ("char c = '\"'; long n; char d = '\"';", &["long"]),
            ("int n = 1'000'000; long m;", &["long"]),
            ("int a = 7 / 2; long b;", &["long"]),
            ("// \u{e4}\nlong a;", &["long"]),
            ("/* never ends long", &[]),
            ("belong(longer);", &[]),
            ("auto p = 1UL*a*b + 1L;", &["1UL", "1L"]),
            ("x = 0x1FuL + 0b1lu + 1'000ul;", &["0x1FuL", "0b1lu", "1'000ul"]),
            ("x = 1ull + 2LL + 3u + 0xfULL + 10_ul;", &[]),
            ("x = 1.0L + 1e10L + .5L + 1.e-5L + 0x1p3L + 2.L;", &[]),
            ("x = 0xeL;", &["0xeL"]),
            ("std::lround(5e9) + llround(x)", &["lround"]),
            ("lroundf(x), lroundl(x), lrintf(x), lrintl(x), llroundf(x)", &["lroundf", "lroundl", "lrintf", "lrintl"]),
            ("__builtin_lroundf(x), __builtin_llroundf(x)", &["__builtin_lroundf"]),
            (
                "lrint(x), strtol(a, b, 0), strtoul(a, b, 0), std::stol(s), stoul(s), stoll(s)",
                &["lrint", "strtol", "strtoul", "stol", "stoul"],
            ),
            (
                "__builtin_popcountl(x) + __builtin_ctzl(x) + __builtin_popcountll(x)",
                &["__builtin_popcountl", "__builtin_ctzl"],
            ),
            (
                "__builtin_umull_overflow(a, b, &c), __builtin_umulll_overflow(a, b, &c), __builtin_sinl(x)",
                &["__builtin_umull_overflow"],
            ),
            (
                "mpz_set_ui(x, n); mpz_mul(x, x, y); mpfr_set_si_2exp(z, 1, 2, r); a.get_ui();",
                &["mpz_set_ui", "mpfr_set_si_2exp", "get_ui"],
            ),
            ("std::uint_fast32_t a; std::uint_fast64_t b; long a, b;", &["uint_fast32_t", "long"]),
        ] {
            assert_eq!(Odd::of(text).long, long, "{text}");
        }
    }

    #[test]
    fn rand_is_noticed_where_it_is_the_one_of_the_library() {
        for (text, is_it) in [
            ("int a = rand() % 10;", true),
            ("return std::rand();", true),
            ("std::generate(a.begin(), a.end(), std::rand);", true),
            ("return rand ();", true),
            ("srand(1); int random = 2;", false),
            ("// rand()\nint a;", false),
            ("std::mt19937 rand(7);", false),
            ("generator.rand(), one->rand()", false),
        ] {
            assert_eq!(Odd::of(text).has_rand, is_it, "{text}");
        }
    }

    #[test]
    fn a_twister_is_noticed_if_the_program_takes_its_numbers_itself() {
        for (text, is_it) in [
            ("std::mt19937 g(7); auto a = g() * g();", true),
            ("std::mt19937 rng{std::random_device{}()}; long long x = rng() % 201 - 100;", true),
            ("int pick(std::mt19937 &g) { return g() % 6; }", true),
            ("std::mt19937 g(7); std::uniform_int_distribution<int> d(0, 9); int a = d(g);", false),
            ("std::mt19937 g(7); std::shuffle(a.begin(), a.end(), g);", false),
            ("std::mt19937_64 g(7); auto a = g() * g();", false),
            ("int g(); int a = g();", false),
        ] {
            assert_eq!(Odd::of(text).has_twister, is_it, "{text}");
        }
    }
}
