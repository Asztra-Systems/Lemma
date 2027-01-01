//! What is in a file, as a model reads and changes it: always with plain line ends, whatever the file has. Every byte that nobody
//! has changed stays as it is.

use std::borrow::Cow;
use std::fmt;

/// How the letters of a file are written down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// With the three bytes at the beginning that say so.
    Utf8Marked,
    Utf16Little,
    Utf16Big,
    /// One byte for each letter, as Windows did it for a long time. Nothing in a file says so. This is what is left.
    Latin,
}

impl Encoding {
    pub fn word(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf8Marked => "utf-8 with a byte order mark",
            Self::Utf16Little | Self::Utf16Big => "utf-16",
            Self::Latin => "windows-1252",
        }
    }
}

/// The letters of `windows-1252` from 0x80 to 0x9f. Five of these have none, and they stand for themselves.
const LATIN: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’',
    '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// A text file, as it is on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    encoding: Encoding,
    /// With the line ends that it has.
    raw: String,
    /// How a new line in it ends.
    is_windows: bool,
}

/// Why a text did not become another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Absent,
    Ambiguous,
    /// Two of the changes are about the same place.
    Crossed,
    /// The encoding of the file has no such letter.
    Letter(char),
}

/// A part of the earlier text, as the model reads it, and how long what replaces it is.
pub type Splice = (u64, u64, u64);

impl Content {
    /// Nothing if this is no text.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let units = |pair: fn([u8; 2]) -> u16| {
            let (pairs, rest) = bytes[2..].as_chunks::<2>();
            let text = String::from_utf16(&pairs.iter().copied().map(pair).collect::<Vec<_>>()).ok();
            text.filter(|text| rest.is_empty() && !text.contains('\0'))
        };
        let (encoding, raw) = match bytes {
            [0xff, 0xfe, ..] => (Encoding::Utf16Little, units(u16::from_le_bytes)?),
            [0xfe, 0xff, ..] => (Encoding::Utf16Big, units(u16::from_be_bytes)?),
            _ if bytes.contains(&0) => return None,
            [0xef, 0xbb, 0xbf, rest @ ..] => (Encoding::Utf8Marked, String::from_utf8(rest.to_vec()).ok()?),
            _ => match std::str::from_utf8(bytes) {
                Ok(text) => (Encoding::Utf8, text.to_owned()),
                // Something that is no text has signs in it that no text has.
                Err(_) if bytes.iter().any(|byte| *byte < 9 || (14..27).contains(byte)) => return None,
                Err(_) => (Encoding::Latin, bytes.iter().map(|byte| letter(*byte)).collect()),
            },
        };
        let all = raw.matches('\n').count();
        let is_windows = raw.matches("\r\n").count() * 2 > all;
        Some(Self { encoding, raw, is_windows })
    }

    /// A new file.
    pub fn new(text: &str) -> Self {
        Self { encoding: Encoding::Utf8, raw: text.to_owned(), is_windows: false }
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// As the model reads it.
    pub fn text(&self) -> Cow<'_, str> {
        if self.raw.contains("\r\n") { self.raw.replace("\r\n", "\n").into() } else { Cow::Borrowed(&self.raw) }
    }

    pub fn bytes(&self) -> Result<Vec<u8>, Trouble> {
        let units = |bytes: fn(u16) -> [u8; 2]| {
            std::iter::once(0xfeff).chain(self.raw.encode_utf16()).flat_map(bytes).collect::<Vec<_>>()
        };
        Ok(match self.encoding {
            Encoding::Utf8 => self.raw.clone().into_bytes(),
            Encoding::Utf8Marked => [b"\xef\xbb\xbf", self.raw.as_bytes()].concat(),
            Encoding::Utf16Little => units(u16::to_le_bytes),
            Encoding::Utf16Big => units(u16::to_be_bytes),
            Encoding::Latin => {
                self.raw.chars().map(|letter| byte(letter).ok_or(Trouble::Letter(letter))).collect::<Result<_, _>>()?
            }
        })
    }

    /// The same file with another text in it: its encoding and its line ends stay.
    pub fn with(&self, text: &str) -> Self {
        Self { raw: self.ended(text), ..self.clone() }
    }

    fn ended(&self, text: &str) -> String {
        let plain = text.replace("\r\n", "\n");
        if self.is_windows { plain.replace('\n', "\r\n") } else { plain }
    }

    /// Replaces each old text, which occurs exactly once, or nothing at all. Also says where that was.
    pub fn changed(&self, changes: &[(&str, &str)]) -> Result<(Self, Vec<Splice>), (usize, Trouble)> {
        let text = self.text();
        let mut places = Vec::new();
        for (index, (old, new)) in changes.iter().enumerate() {
            let old = old.replace("\r\n", "\n");
            let start = match text.find(&old) {
                // An empty file has one place, and everything else has many.
                Some(start) if !old.is_empty() || text.is_empty() => start,
                Some(_) => return Err((index, Trouble::Ambiguous)),
                None => return Err((index, Trouble::Absent)),
            };
            // The same can begin again within itself.
            let next = start + text[start..].chars().next().map_or(0, char::len_utf8);
            if !old.is_empty() && text[next..].contains(&old) {
                return Err((index, Trouble::Ambiguous));
            }
            places.push((start, start + old.len(), new.replace("\r\n", "\n"), index));
        }
        places.sort_by_key(|(start, end, ..)| (*start, *end));
        if let Some(two) = places.windows(2).find(|two| two[0].1 > two[1].0 || two[0].0 == two[1].0) {
            return Err((two[1].3, Trouble::Crossed));
        }
        let (mut raw, mut splices) = (String::with_capacity(self.raw.len()), Vec::new());
        // Every line end of Windows has one byte that the model does not see.
        let hidden: Vec<usize> =
            self.raw.match_indices("\r\n").enumerate().map(|(before, (at, _))| at - before).collect();
        let real = |at: usize| at + hidden.partition_point(|hidden| *hidden < at);
        let mut done = 0;
        for (start, end, new, _) in &places {
            raw += &self.raw[done..real(*start)];
            raw += &self.ended(new);
            done = real(*end);
            splices.push((*start as u64, *end as u64, new.len() as u64));
        }
        raw += &self.raw[done..];
        Ok((Self { raw, ..self.clone() }, splices))
    }
}

fn letter(byte: u8) -> char {
    match byte {
        0x80..=0x9f => LATIN[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn byte(letter: char) -> Option<u8> {
    let found = LATIN.iter().position(|one| *one == letter).map(|at| 0x80 + at as u8);
    found.or_else(|| u8::try_from(u32::from(letter)).ok().filter(|byte| !(0x80..=0x9f).contains(byte)))
}

/// What a file is, if it is no text.
pub fn kind(name: &str, bytes: &[u8]) -> &'static str {
    let begins = [
        (&b"%PDF"[..], "a PDF"),
        (b"\x89PNG", "a PNG image"),
        (b"\xff\xd8\xff", "a JPEG image"),
        (b"GIF8", "a GIF image"),
        (b"SQLite format 3", "an SQLite database"),
        (b"\x93NUMPY", "a NumPy array"),
        (b"\x1f\x8b", "a gzip archive"),
        (b"7z\xbc\xaf", "a 7z archive"),
        (b"MZ", "a program or library for Windows"),
        (b"\x7fELF", "a program or library for Linux"),
    ];
    if let Some((_, what)) = begins.iter().find(|(first, _)| bytes.starts_with(first)) {
        return what;
    }
    let end = name.rsplit_once('.').map(|(_, end)| end.to_ascii_lowercase()).unwrap_or_default();
    match &*end {
        "docx" | "docm" => "a Word document",
        "xlsx" | "xlsm" => "an Excel workbook",
        "pptx" => "a PowerPoint presentation",
        "npz" => "an archive of NumPy arrays",
        _ if bytes.starts_with(b"PK\x03\x04") => "a ZIP archive",
        "pkl" | "pickle" => "a Python pickle",
        "olean" => "compiled Lean",
        _ => "a file that is no text",
    }
}

/// What has become of a text, line by line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Same(&'a str),
    Gone(&'a str),
    New(&'a str),
    /// So many lines that are the same are left out here.
    Skipped(usize),
}

/// So many lines that are the same are shown around a change.
const AROUND: usize = 2;
/// Two texts with more lines than this are not compared line by line. What is between the first and the last change is one change then.
const COMPARED: usize = 4_000_000;

/// What is different between two texts.
pub fn compare<'a>(old: &'a str, new: &'a str) -> Vec<Line<'a>> {
    let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    let first = old.iter().zip(&new).take_while(|(one, other)| one == other).count();
    let rest = old[first..].iter().rev().zip(new[first..].iter().rev());
    let last = rest.take_while(|(one, other)| one == other).count();
    let (a, b) = (&old[first..old.len() - last], &new[first..new.len() - last]);
    let mut all: Vec<Line<'_>> = old[..first].iter().map(|line| Line::Same(line)).collect();
    if a.len().saturating_mul(b.len()) > COMPARED {
        all.extend(a.iter().map(|line| Line::Gone(line)));
        all.extend(b.iter().map(|line| Line::New(line)));
    } else {
        // How many lines the rests of both have in common.
        let width = b.len() + 1;
        let mut common = vec![0_u32; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                common[i * width + j] = match a[i] == b[j] {
                    true => common[(i + 1) * width + j + 1] + 1,
                    false => common[(i + 1) * width + j].max(common[i * width + j + 1]),
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                all.push(Line::Same(a[i]));
                (i, j) = (i + 1, j + 1);
            } else if j == b.len() || i < a.len() && common[(i + 1) * width + j] >= common[i * width + j + 1] {
                all.push(Line::Gone(a[i]));
                i += 1;
            } else {
                all.push(Line::New(b[j]));
                j += 1;
            }
        }
    }
    all.extend(old[old.len() - last..].iter().map(|line| Line::Same(line)));
    shortened(all)
}

fn shortened(all: Vec<Line<'_>>) -> Vec<Line<'_>> {
    let is_near: Vec<bool> = {
        let changed: Vec<_> =
            all.iter().enumerate().filter(|(_, line)| !matches!(line, Line::Same(_))).map(|(at, _)| at).collect();
        let near = |at: usize| {
            let next = changed.partition_point(|one| *one < at);
            let after = changed.get(next).is_some_and(|one| one - at <= AROUND);
            after || next > 0 && at - changed[next - 1] <= AROUND
        };
        (0..all.len()).map(near).collect()
    };
    let mut short = Vec::new();
    for (line, is_near) in all.into_iter().zip(is_near) {
        match (is_near, short.last_mut()) {
            (true, _) => short.push(line),
            (false, Some(Line::Skipped(count))) => *count += 1,
            (false, _) => short.push(Line::Skipped(1)),
        }
    }
    short
}

/// How many lines are new and how many are gone.
pub fn count(lines: &[Line<'_>]) -> (usize, usize) {
    let of = |is: fn(&&Line<'_>) -> bool| lines.iter().filter(is).count();
    (of(|line| matches!(line, Line::New(_))), of(|line| matches!(line, Line::Gone(_))))
}

/// So many lines of a change are shown while the model goes on working.
const SHOWN: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Same,
    Gone,
    New,
    /// So many lines that are the same are left out here.
    Skipped,
}

/// A line of a change. Its number is the one in the new text, or in the old one if it is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbered {
    pub number: usize,
    pub what: What,
    pub text: String,
}

/// What has become of a file, for people.
#[derive(Clone, Debug)]
pub struct Change {
    pub path: String,
    pub lines: Vec<Numbered>,
    /// So many more are not among them.
    pub left: usize,
}

impl Change {
    /// All of it.
    pub fn new(path: &str, lines: &[Line<'_>]) -> Self {
        Self::of(path, lines, usize::MAX)
    }

    /// No more than what somebody can look at in passing.
    pub fn short(path: &str, lines: &[Line<'_>]) -> Self {
        Self::of(path, lines, SHOWN)
    }

    fn of(path: &str, lines: &[Line<'_>], most: usize) -> Self {
        let (mut old, mut new) = (0, 0);
        let numbered = lines.iter().take(most).map(|line| {
            let (number, what, text) = match *line {
                Line::Same(text) => {
                    (old, new) = (old + 1, new + 1);
                    (new, What::Same, text)
                }
                Line::Gone(text) => {
                    old += 1;
                    (old, What::Gone, text)
                }
                Line::New(text) => {
                    new += 1;
                    (new, What::New, text)
                }
                Line::Skipped(count) => {
                    (old, new) = (old + count, new + count);
                    (count, What::Skipped, "")
                }
            };
            Numbered { number, what, text: text.to_owned() }
        });
        let left = lines.iter().skip(most).filter(|line| !matches!(line, Line::Skipped(_))).count();
        Self { path: path.to_owned(), lines: numbered.collect(), left }
    }
}

/// The same where there are only lines.
impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for Numbered { number, what, text } in &self.lines {
            match what {
                What::Same => writeln!(f, "  {text}")?,
                What::Gone => writeln!(f, "- {text}")?,
                What::New => writeln!(f, "+ {text}")?,
                What::Skipped if *number == 1 => writeln!(f, "  … 1 line that is the same")?,
                What::Skipped => writeln!(f, "  … {number} lines that are the same")?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_shown_is_counted() {
        let old = (0..600).map(|line| format!("{line}\n")).collect::<String>();
        let new = (0..50).map(|line| format!("new {line}\n")).collect::<String>() + &old;
        let change = Change::short("a", &compare(&old, &new));
        // Ten new ones and the two around them that are the same. Nobody misses the other 598.
        assert_eq!((change.lines.len(), change.left), (SHOWN, 12));
    }

    #[test]
    fn what_nobody_changes_keeps_every_byte() {
        let files: [&[u8]; 8] = [
            b"",
            b"a\r\nb\nc\rd\r\n",
            "ü = ∫\n".as_bytes(),
            b"\xef\xbb\xbfa\r\n",
            b"\xff\xfea\0\r\0\n\0",
            b"\xfe\xff\0a\0\n",
            b"caf\xe9 \x93q\x94 \x81\r\n",
            b"no end",
        ];
        for bytes in files {
            let content = Content::read(bytes).unwrap();
            assert_eq!(content.bytes().unwrap(), bytes, "{bytes:?}");
            assert!(!content.text().contains("\r\n"));
        }
        for bytes in [&b"\x89PNG\r\n\x1a\n\0\0"[..], b"\xff\xfea", b"\x01\x02\xff"] {
            assert_eq!(Content::read(bytes), None, "{bytes:?}");
        }
        assert_eq!(Content::read(b"caf\xe9 \x93q\x94").unwrap().text(), "café “q”");
    }

    #[test]
    fn a_change_keeps_the_line_ends_and_the_letters_of_its_file() {
        // Most lines end as on Windows, and one does not.
        let content = Content::read(b"one\r\ntwo\nthree\r\nfour\r\n").unwrap();
        let (new, splices) = content.changed(&[("three\nfour", "3\n3.5\n4"), ("one", "1")]).unwrap();
        assert_eq!(new.bytes().unwrap(), b"1\r\ntwo\n3\r\n3.5\r\n4\r\n");
        assert_eq!(splices, [(0, 3, 1), (8, 18, 7)]);
        let (new, _) = Content::read(b"caf\xe9").unwrap().changed(&[("é", "è – à")]).unwrap();
        assert_eq!(new.bytes().unwrap(), b"caf\xe8 \x96 \xe0");
        let (new, _) = Content::read(b"caf\xe9").unwrap().changed(&[("é", "∫")]).unwrap();
        assert_eq!(new.bytes(), Err(Trouble::Letter('∫')));
        assert_eq!(Content::read(b"\xff\xfea\0").unwrap().with("∫\n").bytes().unwrap(), b"\xff\xfe\x2b\x22\n\0");
    }

    #[test]
    fn what_is_replaced_occurs_once() {
        let content = Content::new("aaa b b c");
        for (changes, trouble) in [
            (&[("x", "y")][..], (0, Trouble::Absent)),
            (&[("aa", "y")], (0, Trouble::Ambiguous)),
            (&[("c", "y"), ("b", "y")], (1, Trouble::Ambiguous)),
            (&[("", "y")], (0, Trouble::Ambiguous)),
            (&[("b c", "y"), ("c", "z")], (1, Trouble::Crossed)),
        ] {
            assert_eq!(content.changed(changes).unwrap_err(), trouble, "{changes:?}");
        }
        assert_eq!(Content::new("").changed(&[("", "new\n")]).unwrap().0.text(), "new\n");
    }

    #[test]
    fn a_comparison_shows_what_has_changed_and_little_else() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n";
        let lines = compare(old, new);
        assert_eq!(
            Change::new("a", &lines).to_string(),
            "  … 2 lines that are the same\n  3\n  4\n- 5\n+ five\n  6\n  7\n  8\n  9\n+ 10\n"
        );
        assert_eq!(count(&lines), (2, 1));
        assert!(compare("a\n", "a\n").iter().all(|line| matches!(line, Line::Skipped(_))));
    }
}
