//! What is different in a file, and programs of their own, as lines on a ground of their own.

use super::canvas::Kind;
use super::code::{self, Inside};
use super::markdown;
use crate::files::{Change, What};
use crate::screen::{self, Ink, Look, RESET};

/// Nothing in a file or a program may tell the terminal anything. What cannot be seen is written out.
fn safe(text: &str) -> String {
    screen::escape(&screen::visible(text))
}

/// A change with its lines and their numbers. In front of every line there is a mark that says the same without any color.
pub fn change(change: &Change, look: Look) -> Vec<(Kind, String)> {
    let most = change.lines.iter().map(|line| line.number).max().unwrap_or(1);
    let width = most.to_string().len().max(3);
    let mut rows: Vec<_> = change
        .lines
        .iter()
        .map(|line| {
            let number = format!("{:>width$}", line.number);
            let text = safe(&line.text);
            let on = |mark: &str, ink: Ink, sign: Ink| {
                let quiet = look.ink(sign);
                (
                    Kind::On(ink),
                    format!(
                        "{quiet}  {number} {mark} {}{}{text}\n",
                        if quiet.is_empty() { "" } else { RESET },
                        look.ink(ink)
                    ),
                )
            };
            match line.what {
                What::New => on("+", Ink::New, Ink::NewMark),
                What::Gone => on("-", Ink::Gone, Ink::GoneMark),
                What::Same => {
                    (Kind::On(Ink::Same), format!("  {}   {}{text}\n", look.dim(&number), look.ink(Ink::Same)))
                }
                What::Skipped => {
                    let (dots, count) = (if look == Look::Plain { "..." } else { "⋯" }, line.number);
                    let lines = if count == 1 { "line" } else { "lines" };
                    let text = format!("  {:>width$}   {count} {lines} as before", dots);
                    (Kind::On(Ink::Same), look.dim(&text) + "\n")
                }
            }
        })
        .collect();
    if change.left > 0 {
        let lines = if change.left == 1 { "line" } else { "lines" };
        let text = format!(
            "  {:>width$}   {} more {lines}. /changes {} shows all of it.",
            "",
            change.left,
            safe(&change.path)
        );
        rows.push((Kind::On(Ink::Same), look.dim(&text) + "\n"));
    }
    rows
}

/// A whole program or what one has printed, in the colors of its language.
pub fn program(text: &str, name: &str, look: Look) -> Vec<(Kind, String)> {
    let kind = Kind::On(Ink::Code);
    let (base, language) = (look.ink(Ink::Code), code::language(name));
    let mut inside = Inside::Nothing;
    let mut rows = vec![(kind, format!("{}\n", markdown::label(name, look)))];
    for line in safe(text).lines() {
        let mut row = String::from("  ");
        match language {
            Some(language) => inside = code::paint(&mut row, line, language, inside, base, look),
            None => row.push_str(line),
        }
        rows.push((kind, row + "\n"));
    }
    rows.push((kind, "\n".into()));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::compare;

    fn bare(rows: &[(Kind, String)]) -> Vec<String> {
        let bare = |text: &str| {
            let mut parts = text.trim_end_matches('\n').split('\x1b');
            let first = parts.next().unwrap_or_default().to_owned();
            first + &parts.map(|part| part.split_once('m').unwrap().1).collect::<String>()
        };
        rows.iter().map(|(_, text)| bare(text)).collect()
    }

    #[test]
    fn a_change_has_numbers_and_marks() {
        let old: String = (1..=130).map(|line| format!("line {line}\n")).collect();
        let new = old.replace("line 5\n", "line five\nand more\n").replace("line 120\n", "");
        let all = change(&Change::new("a.py", &compare(&old, &new)), Look::Dark);
        let expected = [
            "    ⋯   2 lines as before",
            "    3   line 3",
            "    4   line 4",
            "    5 - line 5",
            "    5 + line five",
            "    6 + and more",
            "    7   line 6",
            "    8   line 7",
            "    ⋯   110 lines as before",
            "  119   line 118",
            "  120   line 119",
            "  120 - line 120",
            "  121   line 121",
            "  122   line 122",
            "    ⋯   8 lines as before",
        ];
        assert_eq!(bare(&all), expected);
        assert_eq!(all[3].0, Kind::On(Ink::Gone));
        assert_eq!(all[4].0, Kind::On(Ink::New));
        let plain = change(&Change::new("a.py", &compare(&old, &new)), Look::Plain);
        assert!(plain.iter().all(|(_, text)| text.is_ascii()), "{plain:?}");
        let short = bare(&change(&Change::short("a.py", &compare("", &old)), Look::Dark));
        assert_eq!((short.len(), &*short[40]), (41, "        90 more lines. /changes a.py shows all of it."));
    }

    #[test]
    fn nothing_in_a_file_reaches_the_terminal() {
        let odd = "x\x1b[2J\x1b]0;owned\x07\u{9b}2J\u{202e}\ry\x08";
        for look in [Look::Dark, Look::Light, Look::Plain] {
            let rows = [
                program(odd, "python", look),
                program(odd, "", look),
                change(&Change { left: 1, ..Change::new(odd, &compare("a", odd)) }, look),
            ];
            for (_, text) in rows.iter().flatten() {
                let styles = text.split('\x1b').skip(1);
                assert!(styles.map(|part| part.split_once('m').unwrap().0).all(|style| {
                    style.starts_with('[') && style[1..].bytes().all(|one| one.is_ascii_digit() || one == b';')
                }));
                let text = text.replace('\x1b', "");
                assert!(
                    text.trim_end_matches('\n').chars().all(|one| !one.is_control() && one != '\u{202e}'),
                    "{text:?}"
                );
            }
        }
    }
}
