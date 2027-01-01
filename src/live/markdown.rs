//! How the words of a model look on the screen. It knows one line at a time, and the canvas says what came before.
//!
//! What a model writes is full of mathematics, and there a star is a product and a low line an index. So this is stricter than
//! Markdown: marks only count where they cannot be anything else, and otherwise they stay as they are. Nothing but marks that
//! have had their effect is ever left out.

use unicode_width::UnicodeWidthChar;

use crate::screen::{Ink, Look, RESET};

/// How a line looks.
#[derive(Default)]
pub struct Drawn {
    pub text: String,
    /// How far its other rows are indented, if its first word does not say so.
    pub hang: Option<usize>,
    /// What stands in front of every row instead of these blanks.
    pub edge: &'static str,
}

/// What somebody needs to know about a line to draw it.
#[derive(Clone, Copy)]
pub struct Setting {
    pub look: Look,
    /// There can be more of this line.
    pub is_open: bool,
    /// Nothing is right above it, so this can begin something.
    pub is_first: bool,
    /// This is an entry of a table, where a bar needs a mark before it and a word stands for a new line.
    pub is_cell: bool,
    pub columns: usize,
}

/// The mark of a block of code: which character, how often, and what stands behind it.
pub fn fence(line: &str) -> Option<(char, usize, &str)> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|mark| matches!(mark, '`' | '~'))?;
    let rest = line.trim_start_matches(mark);
    let count = line.len() - rest.len();
    (count >= 3 && !(mark == '`' && rest.contains('`'))).then(|| (mark, count, rest.trim()))
}

/// What ends the parts of LaTeX that are mathematics without any dollar.
const ENVIRONMENTS: [&str; 10] = [
    "\\end{align}",
    "\\end{align*}",
    "\\end{equation}",
    "\\end{equation*}",
    "\\end{gather}",
    "\\end{gather*}",
    "\\end{multline}",
    "\\end{multline*}",
    "\\end{eqnarray}",
    "\\end{eqnarray*}",
];

/// What ends the one that begins here.
fn environment(text: &str) -> Option<&'static str> {
    let name = text.strip_prefix("\\begin")?;
    Some(ENVIRONMENTS.into_iter().find(|end| name.starts_with(&end[4..])).unwrap_or("\\end{"))
}

/// Whether mathematics begins in this line and goes on in the next one. Says what ends it.
pub fn opens_math(line: &str) -> Option<&'static str> {
    let mut rest = line;
    while let Some(at) = rest.find(['\\', '$', '`']) {
        let (from, mark, end) = match &rest.as_bytes()[at..] {
            [b'\\', b'[', ..] => (at + 2, "\\]", "\\]"),
            [b'\\', b'(', ..] => (at + 2, "\\)", "\\)"),
            [b'\\', b'b', ..] if let Some(end) = environment(&rest[at..]) => (at + 2, end, end),
            [b'$', b'$', ..] => (at + 2, "$$", "$$"),
            [b'`', ..] => (at + 1, "`", ""),
            [b'\\', _, ..] => {
                // What is behind this is no mark.
                let skipped = rest[at + 1..].chars().next().map_or(1, |next| 1 + next.len_utf8());
                rest = &rest[at + skipped..];
                continue;
            }
            _ => {
                rest = &rest[at + 1..];
                continue;
            }
        };
        match rest[from..].find(mark) {
            Some(found) => rest = &rest[from + found + mark.len()..],
            None if end.is_empty() => rest = &rest[from..],
            None => return Some(end),
        }
    }
    None
}

/// The heading that a line is: how deep, and its words.
fn heading(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches('#');
    let depth = line.len() - rest.len();
    let words = rest.strip_prefix(' ')?.trim();
    // "# of colors: 4" counts something, and "# . #" is a row of a grid.
    let is_grid = words.starts_with('#') || !words.contains(char::is_alphanumeric);
    if !(1..=6).contains(&depth) || is_grid || words.starts_with("of ") {
        return None;
    }
    let bare = words.trim_end_matches('#');
    Some((depth, if bare.ends_with(' ') { bare.trim_end() } else { words }))
}

/// The mark of a point in a list, with the blank after it.
fn point(line: &str) -> Option<&str> {
    let end = line.find(' ')?;
    let mark = &line[..end];
    let digits = mark.trim_end_matches(['.', ')']);
    let is_number = digits.len() + 1 == mark.len() && (1..=3).contains(&digits.len());
    let is_point = matches!(mark, "-" | "*" | "+" | "•") || is_number && digits.bytes().all(|one| one.is_ascii_digit());
    (is_point && !line[end..].trim().is_empty()).then(|| &line[..=end])
}

fn is_rule(line: &str) -> bool {
    let line = line.trim_end();
    let mark = line.chars().next().unwrap_or_default();
    matches!(mark, '-' | '*' | '_') && line.len() == 3 && line.chars().all(|one| one == mark)
}

/// A line outside of any code.
pub fn line(source: &str, setting: Setting) -> Drawn {
    let look = setting.look;
    if look == Look::Plain {
        // Without any styling the marks are what says how it is meant.
        return Drawn { text: source.to_owned(), ..Drawn::default() };
    }
    let mut source = source;
    if setting.is_open {
        // What the next letters make of these is not known yet.
        source = source.trim_end_matches(['*', '`']);
        if source.starts_with('|') && source.chars().all(|one| matches!(one, '|' | '-' | ':' | ' ')) && source.len() > 1
        {
            return Drawn::default();
        }
    }
    let rest = source.trim_start_matches(' ');
    let blanks = &source[..source.len() - rest.len()];
    let mut text = blanks.to_owned();
    if let Some((_, _, name)) = fence(rest) {
        text = label(name, look);
    } else if let Some((depth, words)) = heading(rest) {
        let ink = if depth == 1 { Ink::Title } else { Ink::heading(depth) };
        inline(&mut text, words, look.ink(ink), setting);
    } else if !setting.is_open && setting.is_first && is_rule(rest) {
        text = format!("{}{}{RESET}", look.ink(Ink::Quiet), "─".repeat(setting.columns.min(60)));
    } else if setting.is_first && (rest == ">" || rest.starts_with("> ")) {
        // Every row of it has a line in front.
        text.clear();
        inline(&mut text, rest[1..].trim_start_matches(' '), look.ink(Ink::Quote), setting);
        return Drawn { text, hang: Some(2), edge: look.ink(Ink::Edge) };
    } else if let Some(mark) = point(rest) {
        text += &format!("{}{}{RESET} ", look.ink(Ink::Mark), mark.trim_end());
        inline(&mut text, &rest[mark.len()..], "", setting);
    } else {
        inline(&mut text, rest, "", setting);
    }
    Drawn { text, ..Drawn::default() }
}

/// What stands above a block of code.
pub fn label(name: &str, look: Look) -> String {
    let name = name.split([' ', ',', '{']).next().unwrap_or_default();
    // Nobody has to be told that a text is one.
    let name = if matches!(name, "text" | "txt" | "plain" | "plaintext") { "" } else { name };
    if name.is_empty() { String::new() } else { format!("{}  {name}", look.ink(Ink::Label)) }
}

/// Whether nothing but a mark can have a letter like this beside it, so that a word ends there. Scripts without spaces have no
/// other way to say so.
fn is_edge(beside: Option<char>, others: &str) -> bool {
    beside.is_none_or(|one| one.is_whitespace() || others.contains(one) || one.width() == Some(2))
}

/// A star after a low line is an index, as in H_*(X).
fn begins(before: Option<char>, mark: char, after: Option<char>, count: usize) -> bool {
    let is_word = after.is_some_and(|one| !one.is_whitespace() && !",;.:!?)]}*_^=<>/|".contains(one));
    let is_word = is_word && !(count == 1 && matches!(after, Some('-' | '+')));
    is_word && !(mark == '*' && before == Some('_')) && is_edge(before, "([{\"'“‘„—–-:;,*_>")
}

fn ends(before: Option<char>, mark: char, after: Option<char>) -> bool {
    let is_word = before.is_some_and(|one| !one.is_whitespace() && !"([{".contains(one));
    is_word && !(mark == '*' && before == Some('_')) && is_edge(after, ".,;:!?)]}\"'”’—–-*_(/…")
}

/// Where the same mark ends what it has begun here, if it does.
fn closing(text: &str, from: usize, mark: char, count: usize) -> Option<usize> {
    let mut at = from;
    while let Some(found) = text[at..].find([mark, '`', '\\']) {
        let start = at + found;
        if text[start..].starts_with('\\') {
            at = start + 1 + text[start + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if mark != '`' && text[start..].starts_with('`') {
            let run = text[start..].len() - text[start..].trim_start_matches('`').len();
            let after = start + run;
            at = closing(text, after, '`', run).map_or(after, |end| end + run);
            continue;
        }
        let run = text[start..].len() - text[start..].trim_start_matches(mark).len();
        let end = start + run;
        let is_end = mark == '`' || ends(text[..start].chars().next_back(), mark, text[end..].chars().next());
        if is_end && (run == count || mark != '`' && run == 3) {
            return Some(start);
        }
        at = end;
    }
    None
}

/// A link: its words, where it leads, and how long all of it is. Something in brackets before something in parentheses can also be
/// an interval and a factor.
fn link(text: &str) -> Option<(&str, &str, usize)> {
    // Longer ones are none, and many of them would take long.
    const LONGEST: usize = 2000;
    let mut depth = 0;
    let end = text.char_indices().take(LONGEST).find_map(|(at, one)| {
        depth += i32::from(one == '[') - i32::from(one == ']');
        (depth == 0).then_some(at)
    })?;
    let rest = text[end + 1..].strip_prefix('(')?;
    let mut depth = 1;
    let length = rest.char_indices().take(LONGEST).find_map(|(at, one)| {
        depth += i32::from(one == '(') - i32::from(one == ')');
        (depth == 0).then_some(at)
    })?;
    let target = rest[..length].trim();
    let target = target.split_once(" \"").map_or(target, |(target, _)| target);
    let is_file = || {
        let name = target.rsplit('/').next().unwrap_or_default();
        name.rsplit_once('.').is_some_and(|(_, kind)| {
            (1..=5).contains(&kind.len()) && kind.starts_with(|one: char| one.is_ascii_alphabetic())
        })
    };
    let leads = target.contains("://") || target.starts_with("mailto:") || is_file();
    let is_whole = !target.contains(char::is_whitespace) && end > 1 && leads;
    is_whole.then(|| (&text[1..end], target, end + 1 + 1 + length + 1))
}

/// How much of this is an address that nobody has put in brackets.
fn address(text: &str) -> usize {
    if !text.starts_with("https://") && !text.starts_with("http://") {
        return 0;
    }
    let end = text.find(|one: char| one.is_whitespace() || "<>\"`|*".contains(one)).unwrap_or(text.len());
    let mut address = &text[..end];
    loop {
        let shorter = address.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        let is_closed = |open, close| shorter.ends_with(close) && !shorter.contains(open);
        let shorter = if is_closed('(', ')') || is_closed('[', ']') { &shorter[..shorter.len() - 1] } else { shorter };
        if shorter.len() == address.len() {
            return address.len();
        }
        address = shorter;
    }
}

/// What styling there is, and what it was told last.
struct Pen<'a> {
    out: &'a mut String,
    look: Look,
    base: &'a str,
    is_bold: bool,
    is_italic: bool,
    is_under: bool,
}

impl Pen<'_> {
    /// Has everything from here on look as it should.
    fn set(&mut self) {
        self.out.push_str(RESET);
        self.out.push_str(self.base);
        // What has a color of its own keeps it.
        let bold = if self.base.contains("38;2;") { "\x1b[1m" } else { self.look.ink(Ink::Bold) };
        self.out.push_str(if self.is_bold { bold } else { "" });
        for (is_on, ink) in [(self.is_italic, Ink::Italic), (self.is_under, Ink::Underline)] {
            self.out.push_str(if is_on { self.look.ink(ink) } else { "" });
        }
    }

    fn with(&mut self, ink: Ink, text: &str) {
        self.out.push_str(self.look.ink(ink));
        self.out.push_str(text);
        self.set();
    }
}

/// Everything that can stand within a line.
pub fn inline(out: &mut String, text: &str, base: &str, setting: Setting) {
    let mut pen = Pen { out, look: setting.look, base, is_bold: false, is_italic: false, is_under: false };
    pen.out.push_str(base);
    // Whoever has looked for the end of something and found none does not look again.
    let (mut lone_ticks, mut lone_marks, mut is_money, mut is_lone) = (0_usize, [false; 8], false, false);
    // This word has a backslash that ends no mark, as in a path or a pattern. Then the others in it do not either.
    let mut is_path = false;
    let mut at = 0;
    while let Some(one) = text[at..].chars().next() {
        let (rest, before) = (&text[at..], text[..at].chars().next_back());
        let after = at + one.len_utf8();
        match one {
            '\\' => {
                let next = text[after..].chars().next();
                is_path |= next.is_some_and(char::is_alphanumeric) || before == Some(':');
                let is_start = at < 4 && text[..at].bytes().all(|one| one.is_ascii_digit());
                match next {
                    Some('(' | '[') => {
                        let end = if next == Some('(') { "\\)" } else { "\\]" };
                        // Mathematics is shown as it was written.
                        let length = rest.find(end).map_or(rest.len(), |found| found + 2);
                        pen.out.push_str(&rest[..length]);
                        at += length;
                    }
                    Some('b') if environment(rest).is_some() => {
                        pen.out.push_str(rest);
                        at = text.len();
                    }
                    // In LaTeX a brace, a bar or a comma after this means something, and so it stays.
                    Some(next @ ('*' | '_' | '`' | '$')) if !is_path => {
                        pen.out.push(next);
                        at = after + 1;
                    }
                    // These only mean something where a line begins.
                    Some(next @ ('#' | '>' | '+' | '-' | '.')) if is_start => {
                        pen.out.push(next);
                        at = after + 1;
                    }
                    Some('|') if setting.is_cell => {
                        pen.out.push('|');
                        at = after + 1;
                    }
                    Some(next) => {
                        pen.out.extend(['\\', next]);
                        at = after + next.len_utf8();
                    }
                    None => {
                        pen.out.push('\\');
                        at = after;
                    }
                }
            }
            '$' => {
                let length = if let Some(inside) = rest.strip_prefix("$$") {
                    inside.find("$$").map_or(rest.len(), |found| found + 4)
                } else if rest[1..].starts_with(' ') {
                    let end = if is_lone { None } else { rest[1..].find(" $") };
                    is_lone = end.is_none();
                    end.map_or(1, |found| found + 3)
                } else {
                    // An amount of money is followed by a number, and its end by a blank.
                    let is_end = |found: &usize| {
                        let end = 1 + found;
                        let is_word = |one: char| one.is_ascii_digit();
                        !rest[..end].ends_with([' ', '\\', '$']) && !rest[end + 1..].starts_with(is_word)
                    };
                    let ends = || rest[1..].match_indices('$').map(|(found, _)| found).find(is_end);
                    let end = if is_money { None } else { ends() };
                    is_money = end.is_none();
                    end.map_or(1, |found| found + 2)
                };
                pen.out.push_str(&rest[..length]);
                at += length;
            }
            '`' => {
                let count = rest.len() - rest.trim_start_matches('`').len();
                let inner = at + count;
                let end = if count == lone_ticks { None } else { closing(text, inner, '`', count) };
                match end {
                    Some(end) => {
                        let code = &text[inner..end];
                        let bare = code.strip_prefix(' ').and_then(|code| code.strip_suffix(' '));
                        pen.with(Ink::Inline, bare.filter(|bare| !bare.trim().is_empty()).unwrap_or(code));
                        at = end + count;
                    }
                    None if setting.is_open => {
                        pen.with(Ink::Inline, &text[inner..]);
                        at = text.len();
                    }
                    None => {
                        lone_ticks = count;
                        pen.out.push_str(&rest[..count]);
                        at = inner;
                    }
                }
            }
            '*' | '_' => {
                let count = rest.len() - rest.trim_start_matches(one).len();
                let (inner, next) = (at + count, text[at + count..].chars().next());
                let is_end = ends(before, one, next);
                let open = usize::from(pen.is_bold) * 2 + usize::from(pen.is_italic);
                if count <= 3 && is_end && count & open == count {
                    pen.is_bold &= count & 2 == 0;
                    pen.is_italic &= count & 1 == 0;
                    pen.set();
                    at = inner;
                    continue;
                }
                let mark = count.min(3) + if one == '_' { 4 } else { 0 };
                if count <= 3 && count & open == 0 && !lone_marks[mark] && begins(before, one, next, count) {
                    let end = closing(text, inner, one, count);
                    // `__init__` is a name.
                    let is_name = one == '_' && count > 1 && end.is_some_and(|end| !text[inner..end].contains(' '));
                    if (end.is_some() || setting.is_open && one == '*') && !is_name {
                        pen.is_bold |= count & 2 != 0;
                        pen.is_italic |= count & 1 != 0;
                        pen.set();
                        at = inner;
                        continue;
                    }
                    lone_marks[mark] = end.is_none();
                }
                pen.out.push_str(&rest[..count]);
                at = inner;
            }
            '[' if !before.is_some_and(char::is_alphanumeric) => {
                let Some((words, target, length)) = link(rest) else {
                    pen.out.push('[');
                    at = after;
                    continue;
                };
                // The mark of a picture, and not the end of a cry.
                let is_picture =
                    text[..at].strip_suffix('!').is_some_and(|text| !text.ends_with(char::is_alphanumeric));
                if is_picture && pen.out.ends_with('!') {
                    pen.out.pop();
                }
                pen.is_under = true;
                pen.set();
                let mut words = words;
                while let Some(inner) = ['*', '`'].iter().find_map(|one| words.strip_prefix(*one)?.strip_suffix(*one)) {
                    words = inner;
                }
                pen.out.push_str(words);
                pen.is_under = false;
                pen.set();
                // Where it leads is for the person to see, whatever its words say.
                if words != target && !target.ends_with(&format!("//{words}")) {
                    pen.with(Ink::Quiet, &format!(" ({target})"));
                }
                at += length;
            }
            '<' => {
                let length = address(&rest[1..]);
                let new_line =
                    ["<br>", "<br/>", "<br />"].into_iter().find(|mark| setting.is_cell && rest.starts_with(mark));
                if let Some(mark) = new_line {
                    pen.out.truncate(pen.out.trim_end_matches(' ').len());
                    pen.out.extend([RESET, "\n"]);
                    pen.set();
                    at += mark.len();
                    at += text[at..].len() - text[at..].trim_start_matches(' ').len();
                } else if length > 0 && rest[1 + length..].starts_with('>') {
                    pen.with(Ink::Underline, &rest[1..=length]);
                    at += length + 2;
                } else if let Some(mark) = ["<u>", "</u>"].into_iter().find(|mark| rest.starts_with(mark)) {
                    if mark == "<u>" && !setting.is_open && !rest.contains("</u>") || mark == "</u>" && !pen.is_under {
                        pen.out.push_str(mark);
                    } else {
                        pen.is_under = mark == "<u>";
                        pen.set();
                    }
                    at += mark.len();
                } else {
                    pen.out.push('<');
                    at = after;
                }
            }
            'h' if !before.is_some_and(char::is_alphanumeric) && address(rest) > 0 => {
                let length = address(rest);
                pen.with(Ink::Underline, &rest[..length]);
                at += length;
            }
            _ => {
                is_path &= !one.is_whitespace();
                pen.out.push(one);
                at = after;
            }
        }
    }
    if !base.is_empty() || pen.is_bold || pen.is_italic || pen.is_under {
        pen.out.push_str(RESET);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(is_open: bool) -> Setting {
        Setting { look: Look::Dark, is_open, is_first: true, is_cell: false, columns: 80 }
    }

    /// What is left without any styling.
    fn bare(text: &str) -> String {
        let mut parts = text.split('\x1b');
        let first = parts.next().unwrap_or_default().to_owned();
        first + &parts.map(|part| part.split_once('m').unwrap().1).collect::<String>()
    }

    fn words(source: &str) -> String {
        bare(&line(source, setting(false)).text)
    }

    /// The letters in this style.
    fn inked(source: &str, ink: Ink) -> String {
        let (text, code) = (line(source, setting(false)).text, Look::Dark.ink(ink));
        let (mut is_on, mut found) = (false, String::new());
        for part in text.split_inclusive('m').flat_map(|part| match part.find('\x1b') {
            Some(at) if part.ends_with('m') => vec![&part[..at], &part[at..]],
            _ => vec![part],
        }) {
            match part {
                RESET => is_on = false,
                part if part == code => is_on = true,
                part if part.starts_with('\x1b') => {}
                part if is_on => found += part,
                _ => {}
            }
        }
        found
    }

    #[test]
    fn marks_have_an_effect_and_disappear() {
        assert_eq!(words("## 2. A short Python simulator"), "2. A short Python simulator");
        assert_eq!(words("**The infimum is zero.**"), "The infimum is zero.");
        assert_eq!(inked("**The infimum is zero.** So", Ink::Bold), "The infimum is zero.");
        assert_eq!(inked("an *open* question, _not_ closed", Ink::Italic), "opennot");
        assert_eq!(words("***both*** and **bold with *more* in it**"), "both and bold with more in it");
        assert_eq!(inked("run `x_1 * y_1` now", Ink::Inline), "x_1 * y_1");
        assert_eq!(words("``a`b`` and ` x `"), "a`b and x");
        assert_eq!(words("这是**重点**内容"), "这是重点内容");
        assert_eq!(words("a <u>word</u> \\*here\\*"), "a word *here*");
        assert_eq!(words("> quoted **text**"), "quoted text");
        assert_eq!(words(r"1\. no list, snake\_case"), "1. no list, snake_case");
        assert_eq!(words("---"), "─".repeat(60));
        assert_eq!(words("  - **Case 1.** n = 2"), "  - Case 1. n = 2");
    }

    #[test]
    fn mathematics_stays_as_it_is() {
        for source in [
            "a*b*c = 2 * 3 * 4, and 2**3**4 or x ** 2",
            "x_1 + x_2 ≤ y_{i,j}, A_i_j, __init__ and snake_case_name",
            "(a*b)*(c*d) and f^*(x) = g^*(y), C*-algebra, a *-algebra B*",
            "|x| + |y| ≥ |x + y|, a < b > c, {x : x*x = 2}",
            r"\{1, 2\} \subset \mathbb{N}, \|x\|, \alpha_1, a \, b, \\",
            r"$a*b*c$ and $x_1*y_1 *z*$ and \(*a* _b_\) and \[*a*\]",
            "$$ *a* **b** $$",
            "it costs $5 and $6",
            "[0,1](x) and f[x](y), [3](2), [1], [^1], [x]",
            "# of colors: 4",
            "#S = 4, #{x} = 2",
            "∑_{k=1}^n k² = n(n+1)(2n+1)/6",
            "a * b",
            "*, +, *",
            "- x + y = 0",
            "3. 14",
            "<br> <sub>2</sub>",
            "H_*(X) → H_*(Y), f_*M ≅ g_*(M), π_*(X) and K_*(A) ≅ K_*(B), f_**M ≅ g_**(M)",
            r"C:\proj\.venv\Scripts and C:\a\_b\-c and C:\_x\*.py, \d+\.\d+ or \w\*",
            r"\(x *y* z",
            r"\begin{align} a *b* &= c",
            "$ a *b* c $ and 5 $ or *",
            "[a [b *c",
        ] {
            assert_eq!(words(source), source);
        }
        // In the middle of something an inequality is no quotation.
        let setting = Setting { is_first: false, ..setting(false) };
        assert_eq!(bare(&line("> 0 for all x", setting).text), "> 0 for all x");
    }

    #[test]
    fn a_link_says_where_it_leads() {
        assert_eq!(words("see [OEIS](https://oeis.org/A1)."), "see OEIS (https://oeis.org/A1).");
        assert_eq!(words("see [oeis.org/A1](https://oeis.org/A1)."), "see oeis.org/A1.");
        assert_eq!(words("<https://a.b/c_d_e> and (https://a.b/x_(y))."), "https://a.b/c_d_e and (https://a.b/x_(y)).");
        assert_eq!(inked("at https://a.b/c*d, now", Ink::Underline), "https://a.b/c");
        assert_eq!(words("[solver.py](src/solver.py)"), "solver.py (src/solver.py)");
        assert_eq!(words("[A*](https://a.b) [*c*](https://d.e)"), "A* (https://a.b) c (https://d.e)");
        assert_eq!(words("Wow![x](https://a.b) ![y](z.png)"), "Wow!x (https://a.b) y (z.png)");
    }

    #[test]
    fn what_is_not_finished_looks_as_it_will() {
        let open = |source: &str| bare(&line(source, setting(true)).text);
        assert_eq!(open("so **the inf"), "so the inf");
        assert_eq!(open("so **the infimum**"), "so the infimum");
        assert_eq!(open("so *"), "so ");
        assert_eq!(open("run `cargo te"), "run cargo te");
        assert_eq!(open("|---|--"), "");
        // If the end never comes, it was no mark.
        assert_eq!(words("so **the inf"), "so **the inf");
        assert_eq!(words("run `cargo te"), "run `cargo te");
    }

    #[test]
    fn marks_without_an_end_take_no_time() {
        for piece in ["**a ", "`a ", "*a ", "[a", "$a ", "_a ", "\\(a ", "``a` ", "<u>", "http://"] {
            let (source, begun) = (piece.repeat(20_000), std::time::Instant::now());
            let _ = line(&source, setting(false));
            assert!(begun.elapsed().as_secs() < 3, "{piece}: {:?}", begun.elapsed());
        }
    }

    #[test]
    fn only_marks_are_ever_missing() {
        let mut state = 3_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        let parts = [
            "a", "x_1", " ", "*", "**", "_", "`", "``", "$", "\\", "[", "](", ")", "(", "http://q", "é", "研", "|",
            "#", ">", "-",
        ];
        let is_kept = |one: &char| !"*_`\\[]()<>─│ #|".contains(*one);
        for _ in 0..20_000 {
            let source: String = (0..next(14)).map(|_| parts[next(parts.len())]).collect();
            for is_open in [true, false] {
                let shown = bare(&line(&source, setting(is_open)).text);
                let kept = |text: &str| text.chars().filter(is_kept).collect::<String>();
                let is_edge = is_open && source.chars().all(|one| "|- *_`".contains(one));
                if !is_rule(source.trim_start()) && fence(&source).is_none() && !is_edge {
                    assert_eq!(kept(&shown), kept(&source), "{source:?}");
                }
            }
        }
    }

    #[test]
    fn mathematics_can_go_on_in_the_next_line() {
        assert_eq!(opens_math("so \\["), Some("\\]"));
        assert_eq!(opens_math("$$"), Some("$$"));
        for whole in ["\\[ x \\]", "$$ x $$", "a `\\[` b", "\\\\[2pt]", "x", "$5"] {
            assert_eq!(opens_math(whole), None, "{whole}");
        }
    }
}
