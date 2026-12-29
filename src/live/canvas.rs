//! What the screen shows, and the few bytes that change it.
//!
//! The conversation begins at the top and pushes its own beginning out of the screen with ordinary line feeds, so the
//! terminal keeps it, scrolls through it and copies from it like any other output. The panel stays at the bottom. This
//! knows only what is still on the screen, and it never does any I/O.

use std::borrow::Cow;
use std::fmt::Write;

use unicode_width::UnicodeWidthChar;

use super::edit::{clusters, width};
use crate::screen::Look;

/// The terminal shows everything between these at once, if it can.
const BEGIN: &str = "\x1b[?2026h\x1b[?25l";
const END: &str = "\x1b[?2026l";
const RESET: &str = "\x1b[0m";
/// How many marks without any width can follow each other.
const MARKS: usize = 32;

/// What a line of the conversation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Lemma's own words, or those of the person.
    Own,
    /// The words of a model.
    Answer,
}

/// The place at the bottom where somebody types.
#[derive(Clone, Default, PartialEq)]
pub struct Panel {
    pub rows: Vec<String>,
    /// How many of these lie over the conversation. It moves up for the others.
    pub over: usize,
    /// The row and the column of the cursor. Without one it is hidden.
    pub cursor: Option<(usize, usize)>,
}

struct Line {
    /// Tells it from every other one, whatever comes before it.
    id: u64,
    text: String,
    kind: Kind,
    /// Its rows end anywhere, because every blank counts in it.
    is_code: bool,
    /// The beginning of the line has left the screen. How many blanks the rest begins with, and the rows after it.
    rest: Option<(usize, usize)>,
    /// Empty until somebody needs them.
    rows: Vec<Row>,
}

#[derive(Clone, Default)]
struct Row {
    shown: Shown,
    /// Where it begins in the text, and in which style.
    start: usize,
    style: String,
}

/// What stands in one line of the screen.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    text: String,
    width: usize,
    /// The row above is full, and the terminal goes on here by itself. Then it also copies both as one line.
    joins: bool,
}

pub struct Canvas {
    columns: usize,
    height: usize,
    lines: Vec<Line>,
    /// The last line can still grow.
    is_open: bool,
    /// How many marks without any width have come one after the other.
    marks: usize,
    /// The model is between two fences.
    is_fenced: bool,
    /// How many lines have been made so far.
    made: u64,
    /// How many lines at the top are the header. That is over once a part of it has left the screen.
    headed: Option<usize>,
    shown: Vec<Shown>,
    /// Which parts of the conversation the first rows on the screen are: the line, the row in it, and how long its text
    /// was then. What has been added since, or lies below a panel, is not among them.
    painted: Vec<(u64, usize, usize)>,
    cursor: Option<(usize, usize)>,
    is_cursor_shown: bool,
    pub is_dim: bool,
    /// There are no styles, not even bold.
    look: Look,
}

impl Canvas {
    pub fn new(columns: usize, height: usize, look: Look) -> Self {
        Self {
            columns: columns.max(2),
            height: height.max(1),
            lines: Vec::new(),
            is_open: false,
            marks: 0,
            is_fenced: false,
            made: 0,
            headed: Some(0),
            shown: vec![Shown::default(); height.max(1)],
            painted: Vec::new(),
            cursor: None,
            is_cursor_shown: false,
            is_dim: false,
            look,
        }
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Puts these lines at the top, or in the place of the earlier ones there. That is over once they have left.
    pub fn set_header(&mut self, lines: &[String]) {
        let Some(headed) = self.headed else { return };
        if headed == lines.len() {
            for (line, text) in self.lines.iter_mut().zip(lines).filter(|(line, text)| line.text != **text) {
                line.text.clone_from(text);
                line.rows.clear();
            }
        } else if self.lines.is_empty() {
            lines.iter().for_each(|line| self.begin(line.clone(), Kind::Own, false));
            self.headed = Some(lines.len());
        }
    }

    fn begin(&mut self, text: String, kind: Kind, is_code: bool) {
        self.made += 1;
        self.lines.push(Line { id: self.made, text, kind, is_code, rest: None, rows: Vec::new() });
    }

    /// Adds text to the end. A line stays open until it ends.
    pub fn push(&mut self, text: &str, kind: Kind) {
        let text = self.within_reason(text);
        for piece in text.split_inclusive('\n') {
            let (piece, ends) = piece.strip_suffix('\n').map_or((piece, false), |piece| (piece, true));
            match self.lines.last_mut().filter(|_| self.is_open) {
                Some(line) => {
                    line.text.push_str(piece);
                    line.rows.clear();
                }
                None => {
                    // One speaks after the other.
                    if self.lines.last().is_some_and(|line| line.kind != kind && !line.text.is_empty()) {
                        self.begin(String::new(), Kind::Own, false);
                    }
                    self.begin(piece.to_owned(), kind, self.is_fenced && kind == Kind::Answer);
                }
            }
            self.is_open = !ends;
            if ends {
                self.fence();
            }
        }
    }

    /// No writing puts more than a few marks on one letter. A line of nothing else would never be full, so the rest is
    /// not shown.
    fn within_reason<'a>(&mut self, text: &'a str) -> Cow<'a, str> {
        if text.is_ascii() {
            self.marks = 0;
            return text.into();
        }
        let is_shown = |character: &char| {
            self.marks = if character.width() == Some(0) { self.marks + 1 } else { 0 };
            self.marks <= MARKS
        };
        text.chars().filter(is_shown).collect::<String>().into()
    }

    /// Notes whether what follows the line that has just ended is code.
    fn fence(&mut self) {
        if let Some(line) = self.lines.last()
            && line.kind == Kind::Answer
            && line.rest.is_none()
            && is_fence(&line.text)
        {
            self.is_fenced = !self.is_fenced;
        }
    }

    /// Ends the last line if there is something in it. Whatever the model says next begins outside of any code.
    pub fn end(&mut self) {
        (self.is_open, self.is_fenced) = (false, false);
    }

    /// Leaves one blank line before whatever comes next.
    pub fn gap(&mut self) {
        self.end();
        if self.lines.last().is_some_and(|line| !line.text.is_empty()) {
            self.begin(String::new(), Kind::Own, false);
        }
    }

    /// Says something while a line is still growing, above that line. Its words stay together.
    pub fn insert(&mut self, text: &str) {
        let is_whole = self.lines.last().is_some_and(|line| line.rest.is_none());
        if !self.is_open || !is_whole {
            self.is_open = false;
            return self.push(text, Kind::Own);
        }
        let last = self.lines.pop();
        let is_fenced = self.is_fenced;
        self.is_open = false;
        self.push(text, Kind::Own);
        self.gap();
        self.lines.extend(last);
        (self.is_open, self.is_fenced) = (true, is_fenced);
    }

    fn lay(&mut self) {
        for line in self.lines.iter_mut().filter(|line| line.rows.is_empty()) {
            line.rows = line.lay(self.columns, self.look);
        }
    }

    /// How many lines of the screen the conversation takes.
    fn total(&self) -> usize {
        self.lines.iter().map(|line| line.rows.len()).sum()
    }

    /// Returns what the terminal has to be told so that it shows the conversation with this panel below. That is
    /// nothing if it does already.
    pub fn paint(&mut self, panel: &Panel) -> String {
        self.lay();
        let panel = panel.clipped(self.height - 1);
        let mut out = String::new();
        let room = self.height - (panel.rows.len() - panel.over);
        let off = self.total().saturating_sub(room);
        if off > 0 {
            self.scroll(off, room, &mut out);
            self.lay();
        }
        let first = self.height - panel.rows.len();
        let mut wanted: Vec<Shown> = self.rows().take(first).map(|row| self.dimmed(&row.shown)).collect();
        wanted.resize(first, Shown::default());
        wanted.extend(panel.rows.into_iter().map(|text| Shown { text, width: usize::MAX, joins: false }));
        let mut at = 0;
        while at < self.height {
            if self.shown[at] == wanted[at] {
                at += 1;
                continue;
            }
            // The terminal only joins two rows if it gets from one to the other by itself.
            let mut from = at;
            while from > 0 && wanted[from].joins {
                from -= 1;
            }
            let mut end = at + 1;
            while end < self.height && wanted[end].joins {
                end += 1;
            }
            for row in from..end {
                let _ = write!(out, "\x1b[{};1H\x1b[K", row + 1);
            }
            let _ = write!(out, "\x1b[{};1H", from + 1);
            wanted[from..end].iter().for_each(|row| out.push_str(&row.text));
            at = end;
        }
        self.shown = wanted;
        let rows = self.lines.iter().flat_map(|line| (0..line.rows.len()).map(|row| (line.id, row, line.text.len())));
        self.painted = rows.take(first).collect();
        // Its place matters even if nobody sees it, because that is what a new size can be measured by.
        let is_shown = panel.cursor.is_some();
        let (row, column) = panel.cursor.map_or((self.height - 1, 0), |(row, column)| (first + row, column));
        if out.is_empty() && (self.cursor, self.is_cursor_shown) == (Some((row, column)), is_shown) {
            return out;
        }
        (self.cursor, self.is_cursor_shown) = (Some((row, column)), is_shown);
        let show = if is_shown { "\x1b[?25h" } else { "" };
        format!("{BEGIN}{out}\x1b[{};{}H{show}{END}", row + 1, column + 1)
    }

    /// Returns what clears the screen, so that all of it is painted again.
    pub fn redraw(&mut self) -> String {
        self.shown = vec![Shown::default(); self.height];
        self.painted.clear();
        self.cursor = None;
        "\x1b[H\x1b[J".into()
    }

    /// Lets this many lines leave at the top.
    fn scroll(&mut self, off: usize, room: usize, out: &mut String) {
        let rows: Vec<&Shown> = self.lines.iter().flat_map(|line| &line.rows).map(|row| &row.shown).collect();
        let kept = rows.iter().zip(&self.shown).take_while(|(row, shown)| **row == *shown).count();
        if kept >= off {
            // Everything that leaves is on the screen already.
            let _ = write!(out, "\x1b[{};1H{}", self.height, "\n".repeat(off));
            self.shown.drain(..off);
        } else {
            let mut from = kept;
            while from > 0 && rows[from].joins {
                from -= 1;
            }
            let _ = write!(out, "\x1b[{};1H\x1b[J", from + 1);
            for (at, row) in rows.iter().enumerate().skip(from) {
                if at > from && !row.joins {
                    out.push_str("\r\n");
                }
                out.push_str(&row.text);
            }
            // Below the last one there has to be room for the panel.
            let left = rows.len().min(self.height) - room;
            let _ = write!(out, "\x1b[{};1H{}", self.height, "\n".repeat(left));
            self.shown = rows[off..].iter().map(|row| (*row).clone()).collect();
        }
        self.shown.resize(self.height, Shown::default());
        self.forget(off);
    }

    /// Drops this many rows from the beginning.
    fn forget(&mut self, mut rows: usize) {
        let whole = self.lines.iter().take_while(|line| {
            let fits = line.rows.len() <= rows;
            rows -= if fits { line.rows.len() } else { 0 };
            fits && !line.rows.is_empty()
        });
        let whole = whole.count();
        self.lines.drain(..whole);
        self.lines.shrink_to(64);
        if self.lines.is_empty() {
            self.is_open = false;
        }
        self.headed = None;
        if let Some(line) = self.lines.first_mut().filter(|_| rows > 0) {
            line.cut(rows, 0, self.columns);
        }
    }

    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.lines.iter().flat_map(|line| &line.rows)
    }

    fn dimmed(&self, shown: &Shown) -> Shown {
        if !self.is_dim || self.look == Look::Plain || shown.text.is_empty() {
            return shown.clone();
        }
        Shown { text: dim(&shown.text, self.look), ..*shown }
    }

    /// The window has another size, and the terminal has moved everything on its own. Where the cursor is now says how
    /// much of it has left at the top. Returns what clears the rest, so that it can be painted again.
    pub fn resize(&mut self, columns: usize, height: usize, cursor: Option<usize>) -> String {
        let (columns, height) = (columns.max(2), height.max(1));
        self.lay();
        let mut out = String::new();
        if let (Some(now), Some((row, column))) = (cursor, self.cursor) {
            // How many lines the rows above the cursor take in the new width.
            let row = row.min(self.shown.len());
            let (mut above, mut at) = (column / columns, 0);
            while at < row {
                let (next, width) = self.chain(at, row);
                above += lines_of(width, columns);
                at = next;
            }
            // A console that somebody has scrolled up says something else.
            let now = now.min(height - 1);
            if let Some(earlier) = now.checked_sub(above) {
                // The terminal has brought something back that does not belong to this. It goes back up.
                let _ = write!(out, "\x1b[{height};1H{}", "\n".repeat(earlier));
            } else {
                self.leave(above - now, columns);
            }
        }
        (self.columns, self.height) = (columns, height);
        self.lines.iter_mut().for_each(|line| line.rows.clear());
        out + &self.redraw()
    }

    /// The rows from here that the terminal takes for one line, at most until `end`, and how wide that is. Blanks at the
    /// end of a line take no room when the width changes.
    fn chain(&self, at: usize, end: usize) -> (usize, usize) {
        let next = (at + 1..end).find(|row| !self.shown[*row].joins).unwrap_or(end);
        let width = |shown: &Shown| if shown.width == usize::MAX { plain_width(&shown.text) } else { shown.width };
        let text = self.shown[next - 1].text.trim_end_matches(RESET);
        let blanks = text.len() - text.trim_end_matches(' ').len();
        (next, self.shown[at..next].iter().map(width).sum::<usize>().saturating_sub(blanks))
    }

    /// This many lines, counted in the new width, are in the scrollback already. Only what was on the screen can be
    /// there.
    fn leave(&mut self, mut gone: usize, columns: usize) {
        let painted = std::mem::take(&mut self.painted);
        let (mut at, mut passed) = (0, 0);
        while gone > 0 && at < painted.len() {
            let (next, width) = self.chain(at, painted.len());
            let lines = lines_of(width, columns);
            if lines > gone {
                // Only a part of this one has left.
                passed = gone * columns;
                while at + 1 < next && passed >= self.shown[at].width {
                    passed -= self.shown[at].width;
                    at += 1;
                }
                break;
            }
            gone -= lines;
            at = next;
        }
        if at == 0 && passed == 0 {
            return;
        }
        self.headed = None;
        let last = self.lines.last().map(|line| line.id);
        let rest = painted.get(at).filter(|(_, row, _)| *row > 0 || passed > 0);
        if let Some(&(id, row, _)) = rest
            && let Some(line) = self.lines.iter_mut().find(|line| line.id == id)
        {
            line.cut(row, passed, self.columns);
        }
        let rest = rest.map(|(id, ..)| *id);
        for (index, &(id, row, length)) in painted[..at].iter().enumerate() {
            if Some(id) == rest || painted.get(index + 1).is_some_and(|next| next.0 == id) {
                continue;
            }
            // All that was there of this line is gone. There can be more of it by now, or below a panel.
            let Some(place) = self.lines.iter().position(|line| line.id == id) else { continue };
            let line = &mut self.lines[place];
            if line.text.len() > length {
                line.cut(row, self.shown[index].width, self.columns);
                if !line.is_code && line.text.starts_with(' ') {
                    line.text.remove(0);
                }
            } else if row + 1 < line.rows.len() {
                line.cut(row + 1, 0, self.columns);
            } else {
                self.lines.remove(place);
            }
        }
        self.is_open &= self.lines.last().map(|line| line.id) == last;
    }

    /// Leaves the conversation on the screen and nothing else, with the cursor below it.
    pub fn close(&mut self) -> String {
        self.is_dim = false;
        let mut out = self.paint(&Panel::default());
        let rows = self.total().min(self.height);
        let _ = write!(out, "\x1b[{};1H{}\x1b[?25h", rows.max(1), if rows > 0 { "\r\n" } else { "" });
        out
    }
}

/// How many lines of a screen something takes.
fn lines_of(width: usize, columns: usize) -> usize {
    width.div_ceil(columns).max(1)
}

impl Panel {
    /// The last rows are what matters most.
    fn clipped(&self, most: usize) -> Self {
        let gone = self.rows.len().saturating_sub(most);
        Self {
            rows: self.rows[gone..].to_vec(),
            over: self.over.saturating_sub(gone),
            cursor: self.cursor.and_then(|(row, column)| Some((row.checked_sub(gone)?, column))),
        }
    }
}

/// Whether this begins or ends a block of code.
fn is_fence(text: &str) -> bool {
    text.trim_start().starts_with("```")
}

/// The styling that a text begins with, if it begins with one.
fn styling(text: &str) -> Option<&str> {
    text.starts_with("\x1b[").then(|| &text[..text.find('m').map_or(text.len(), |end| end + 1)])
}

/// How wide a row is without its styling.
fn plain_width(text: &str) -> usize {
    let (mut rest, mut used) = (text, 0);
    while !rest.is_empty() {
        if let Some(style) = styling(rest) {
            rest = &rest[style.len()..];
            continue;
        }
        let (_, cluster) = clusters(rest).next().unwrap_or((0, rest));
        used += width(cluster);
        rest = &rest[cluster.len()..];
    }
    used
}

/// The same row, but quiet. Colors get closer to the background, and nothing stands out.
fn dim(text: &str, look: Look) -> String {
    let (quiet, background) = (look.quiet(), if look == Look::Light { 255 } else { 0 });
    let (mut out, mut rest) = (format!("\x1b[{quiet}m"), text);
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        let style = styling(&rest[at..]).unwrap_or(&rest[at..=at]);
        rest = &rest[at + style.len()..];
        if style == RESET {
            let _ = write!(out, "\x1b[0;{quiet}m");
        } else if style.contains(";2;") {
            // Only what fills a cell needs that on a dark background, where the terminal darkens letters by itself.
            let numbers = style.trim_start_matches("\x1b[").trim_end_matches('m').split(';').collect::<Vec<_>>();
            let halved = numbers.iter().enumerate().map(|(at, number)| match number.parse::<u32>() {
                Ok(value) if at % 5 >= 2 => u32::midpoint(value, background).to_string(),
                _ => (*number).to_owned(),
            });
            let _ = write!(out, "\x1b[{}m", halved.collect::<Vec<_>>().join(";"));
        }
    }
    out + rest + RESET
}

impl Line {
    /// Whether a blank may end a row. In code and tables every one of them counts.
    fn has_words(&self) -> bool {
        !(self.is_code || self.kind == Kind::Answer && self.text.starts_with('|'))
    }

    /// How far the rows after the first one are indented: to where the text of the first one begins.
    fn hang(&self, columns: usize) -> usize {
        let mut text = self.text.as_str();
        while let Some(style) = styling(text) {
            text = &text[style.len()..];
        }
        let words = text.trim_start_matches(' ');
        let blanks = text.len() - words.len();
        let mark = words.split(' ').next().unwrap_or_default();
        let is_number =
            |mark: &str| mark.len() < 5 && mark.trim_end_matches(['.', ')']).bytes().all(|c| c.is_ascii_digit());
        let is_mark =
            matches!(mark, "-" | "*" | "+" | "•" | "›" | ">") || mark.ends_with(['.', ')']) && is_number(mark);
        let hang = blanks + if is_mark && words.len() > mark.len() { width_of(mark) + 1 } else { 0 };
        if hang <= columns / 2 && columns > 7 { hang } else { 0 }
    }

    fn lay(&self, columns: usize, look: Look) -> Vec<Row> {
        struct Break {
            /// How much of the row is before it.
            end: usize,
            width: usize,
            /// Where the text goes on, and in which style.
            start: usize,
            style: String,
        }
        let (lead, hang) = self.rest.unwrap_or_else(|| (0, self.hang(columns)));
        let has_words = self.has_words();
        let mut style = String::new();
        if self.kind == Kind::Answer && self.rest.is_none() && look != Look::Plain {
            if is_fence(&self.text) {
                let _ = write!(style, "\x1b[{}m", look.quiet());
            } else if self.text.starts_with('#') && !self.is_code {
                style.push_str("\x1b[1m");
            }
        }
        let begin = |start: usize, style: &str, indent: usize, joins: bool| Row {
            shown: Shown { text: " ".repeat(indent) + style, width: indent, joins },
            start,
            style: style.to_owned(),
        };
        let mut rows = Vec::new();
        let mut row = begin(0, &style, lead, false);
        let mut last: Option<Break> = None;
        // The blanks that a line begins with are no place to break it. How far a row is indented counts as nothing.
        let (mut has_text, mut indent) = (self.rest.is_some(), lead);
        let mut at = 0;
        let finish = |mut row: Row| {
            if row.shown.text.contains('\x1b') {
                row.shown.text.push_str(RESET);
            }
            row
        };
        while at < self.text.len() {
            let rest = &self.text[at..];
            if let Some(found) = styling(rest) {
                if found == RESET {
                    style.clear()
                } else {
                    style.push_str(found)
                }
                row.shown.text.push_str(found);
                at += found.len();
                continue;
            }
            let (_, cluster) = clusters(rest).next().expect("something is left");
            let is_blank = matches!(cluster, " " | "\t");
            let wide = wide(cluster, row.shown.width, columns, has_words);
            if row.shown.width + wide > columns && row.shown.width > indent {
                indent = hang;
                if is_blank && has_words {
                    // It ends with the row.
                    rows.push(finish(std::mem::replace(&mut row, begin(at + 1, &style, hang, false))));
                    (last, has_text) = (None, true);
                    at += 1;
                    continue;
                }
                match last.take().filter(|_| has_words) {
                    Some(found) => {
                        row.shown.text.truncate(found.end);
                        row.shown.width = found.width;
                        rows.push(finish(std::mem::replace(&mut row, begin(found.start, &found.style, hang, false))));
                        (at, style) = (found.start, found.style);
                    }
                    None => {
                        rows.push(finish(std::mem::replace(&mut row, begin(at, &style, 0, true))));
                        indent = 0;
                    }
                }
                has_text = true;
                continue;
            }
            let (end, before) = (row.shown.text.len(), row.shown.width);
            // A tab can be wider than what a very narrow window has left.
            let wide = wide.min(columns - before.min(columns));
            if cluster == "\t" {
                row.shown.text.push_str(&" ".repeat(wide));
            } else {
                row.shown.text.push_str(cluster);
            }
            row.shown.width += wide;
            at += cluster.len();
            if is_blank && has_text {
                let earlier = last.take().filter(|found| found.start == at - 1);
                let (end, width) = earlier.map_or((end, before), |found| (found.end, found.width));
                last = Some(Break { end, width, start: at, style: style.clone() });
            } else if wide == 2 {
                let (end, width) = (row.shown.text.len(), row.shown.width);
                last = Some(Break { end, width, start: at, style: style.clone() });
            }
            has_text |= !is_blank;
        }
        rows.push(finish(row));
        rows
    }

    /// Drops everything before this row, and this many columns of it, in a line that was laid out for a certain width.
    fn cut(&mut self, row: usize, gone: usize, columns: usize) {
        let hang = self.rest.map_or_else(|| self.hang(columns), |(_, hang)| hang);
        let Some(row) = self.rows.get(row) else { return };
        let (mut start, mut style, mut lead) = (row.start, row.style.clone(), if row.shown.joins { 0 } else { hang });
        if row.start == 0 {
            lead = self.rest.map_or(0, |(lead, _)| lead);
        }
        let (mut passed, mut column) = (gone, lead);
        let has_words = self.has_words();
        if passed > 0 {
            passed = passed.saturating_sub(std::mem::take(&mut lead));
        }
        while passed > 0 && start < self.text.len() {
            let rest = &self.text[start..];
            if let Some(found) = styling(rest) {
                if found == RESET {
                    style.clear()
                } else {
                    style.push_str(found)
                }
                start += found.len();
                continue;
            }
            let (_, cluster) = clusters(rest).next().expect("something is left");
            let wide = wide(cluster, column, columns, has_words).min(columns.saturating_sub(column));
            (passed, column) = (passed.saturating_sub(wide), column + wide);
            start += cluster.len();
        }
        self.is_code = !self.has_words();
        self.text = style + &self.text[start..];
        self.rest = Some((lead, hang));
        self.rows.clear();
    }
}

/// How far a character reaches from this column on.
fn wide(cluster: &str, column: usize, columns: usize, has_words: bool) -> usize {
    match cluster {
        // The terminal goes on in the next row only once this one is full.
        "\t" if !has_words => (8 - column % 8).min(columns.saturating_sub(column)).max(1),
        "\t" => 8 - column % 8,
        cluster => width(cluster),
    }
}

fn width_of(text: &str) -> usize {
    clusters(text).map(|(_, cluster)| width(cluster)).sum()
}

#[cfg(test)]
mod tests {
    use std::num::NonZero;

    use super::*;

    /// A terminal that keeps everything that leaves it.
    struct Screen {
        canvas: Canvas,
        terminal: vt100::Parser,
        panel: Panel,
        written: usize,
    }

    fn size(number: usize) -> NonZero<u16> {
        NonZero::new(number as u16).unwrap()
    }

    fn panel(rows: &[&str]) -> Panel {
        let rows: Vec<String> = rows.iter().map(|row| (*row).to_owned()).collect();
        Panel { cursor: Some((rows.len() - 1, 2)), rows, over: 0 }
    }

    impl Screen {
        fn new(columns: usize, height: usize) -> Self {
            Self {
                canvas: Canvas::new(columns, height, Look::Dark),
                terminal: vt100::Parser::new(size(height), size(columns), 10_000),
                panel: panel(&["----", "> "]),
                written: 0,
            }
        }

        fn paint(&mut self) {
            let out = self.canvas.paint(&self.panel);
            self.written = out.len();
            self.terminal.process(out.as_bytes());
        }

        fn rows(&self) -> Vec<String> {
            let screen = self.terminal.screen();
            screen.rows(0, screen.size().1.get()).map(|row| row.trim_end().to_owned()).collect()
        }

        /// Everything that a person can scroll to, without the panel and what is blank above it.
        fn all(&mut self) -> Vec<String> {
            let (height, _) = self.terminal.screen().size();
            let mut all = Vec::new();
            self.terminal.screen_mut().set_scrollback(usize::MAX);
            let kept = self.terminal.screen().scrollback();
            for back in (1..=kept).rev() {
                self.terminal.screen_mut().set_scrollback(back);
                all.push(self.rows()[0].clone());
            }
            self.terminal.screen_mut().set_scrollback(0);
            all.extend(self.rows().into_iter().take(usize::from(height.get()) - self.panel.rows.len()));
            while all.last().is_some_and(String::is_empty) {
                all.pop();
            }
            all
        }

        fn say(&mut self, text: &str) {
            self.canvas.push(text, Kind::Answer);
            self.paint();
        }
    }

    #[test]
    fn the_panel_is_at_the_bottom_and_the_conversation_at_the_top() {
        let mut screen = Screen::new(20, 6);
        screen.say("one\ntwo\n");
        assert_eq!(screen.rows(), ["one", "two", "", "", "----", ">"]);
        assert_eq!(screen.terminal.screen().cursor_position(), (5, 2));
        screen.paint();
        assert_eq!(screen.written, 0, "nothing has changed");
        screen.say("three");
        // Only the new line and the cursor.
        assert!(screen.written < 80, "{}", screen.written);
        screen.say("\nfour\nfive\nsix");
        assert_eq!(screen.rows(), ["three", "four", "five", "six", "----", ">"]);
        assert_eq!(screen.all(), ["one", "two", "three", "four", "five", "six"]);
    }

    /// Nothing is missing and nothing is there twice, however much comes at once.
    #[test]
    fn everything_that_leaves_the_screen_can_be_scrolled_to() {
        for pieces in [1, 3, 7, 40, 200] {
            let mut screen = Screen::new(30, 9);
            let lines: Vec<String> = (0..200).map(|number| format!("line {number}")).collect();
            for piece in lines.chunks(pieces) {
                screen.panel = panel(&["----", "> "][..1 + pieces % 2]);
                screen.say(&(piece.join("\n") + "\n"));
            }
            assert_eq!(screen.all(), lines, "{pieces} at once");
        }
    }

    #[test]
    fn a_menu_gives_back_what_it_covers() {
        let mut screen = Screen::new(20, 6);
        screen.say("one\ntwo\nthree\nfour");
        let before = screen.rows();
        let small = std::mem::replace(&mut screen.panel, Panel { over: 2, ..panel(&["/a", "/b", "----", "> "]) });
        screen.paint();
        assert_eq!(screen.rows(), ["one", "two", "/a", "/b", "----", ">"]);
        screen.panel = small.clone();
        screen.paint();
        assert_eq!(screen.rows(), before);
        // A longer message moves the conversation up instead.
        screen.panel = panel(&["----", "> a", "  b", "  c"]);
        screen.paint();
        assert_eq!(screen.rows(), ["three", "four", "----", "> a", "  b", "  c"]);
        screen.panel = small;
        screen.paint();
        assert_eq!(screen.rows(), ["three", "four", "", "", "----", ">"]);
        assert_eq!(screen.all(), ["one", "two", "three", "four"]);
    }

    #[test]
    fn a_line_that_grows_keeps_its_words() {
        let mut screen = Screen::new(12, 7);
        for piece in ["  let ", "x be nil", "potent", " in ℚ[x]", "/(x²)", "\n- a poi", "nt or two of it"] {
            screen.say(piece);
        }
        assert_eq!(screen.all(), ["  let x be", "  nilpotent", "  in", "  ℚ[x]/(x²)", "- a point or", "  two of it"]);
    }

    #[test]
    fn code_and_tables_keep_every_blank() {
        let mut screen = Screen::new(12, 12);
        screen.say("```\nfor x in  range(3):\n    y\n```\nwords that wrap\n| a |     b |\n");
        let all = screen.all();
        assert_eq!(all[1..4], ["for x in  ra", "nge(3):", "    y"]);
        assert_eq!(all[5..], ["words that", "wrap", "| a |     b", "|"]);
        assert!(screen.terminal.screen().row_wrapped(1), "it has to copy as one line");
        assert!(!screen.terminal.screen().row_wrapped(5));
    }

    #[test]
    fn a_long_address_stays_one_line_for_the_terminal() {
        let address = "https://example.com/authorize?with=a&long=query&and=more";
        let mut screen = Screen::new(20, 12);
        screen.say(&format!("Open this: {address}\nor not"));
        let text = screen.terminal.screen().contents();
        assert!(text.contains(address), "{text}");
        // The same after a part of it has left and come again.
        for _ in 0..4 {
            screen.say("\nmore");
        }
        assert!(screen.all().concat().contains(address));
    }

    #[test]
    fn a_remark_does_not_split_a_line() {
        let mut screen = Screen::new(30, 8);
        screen.say("The answer is");
        screen.canvas.insert("  Queued.\n");
        screen.say(" x.");
        assert_eq!(screen.all(), ["  Queued.", "", "The answer is x."]);
        screen.say("\n");
        screen.canvas.push("  Done.\n", Kind::Own);
        screen.paint();
        assert_eq!(screen.all()[2..], ["The answer is x.", "", "  Done."]);
    }

    #[test]
    fn a_quiet_conversation_leaves_the_screen_as_it_was() {
        let mut screen = Screen::new(20, 6);
        screen.say("one\n\x1b[1mtwo\x1b[0m\nthree\nfour");
        screen.canvas.is_dim = true;
        screen.paint();
        assert!(screen.terminal.screen().cell(1, 0).unwrap().dim());
        screen.say("\nfive\nsix");
        assert!(screen.terminal.screen().cell(0, 0).unwrap().dim());
        screen.terminal.screen_mut().set_scrollback(1);
        let row = screen.terminal.screen().cell(0, 0).unwrap();
        assert!(row.contents() == "t" && !row.dim() && row.bold());
        assert_eq!(dim("\x1b[38;2;199;184;247mx\x1b[0my", Look::Dark), "\x1b[2m\x1b[38;2;99;92;123mx\x1b[0;2my\x1b[0m");
        let light = dim("\x1b[48;2;155;55;5mx\x1b[0my", Look::Light);
        assert_eq!(light, "\x1b[38;2;110;110;118m\x1b[48;2;205;155;130mx\x1b[0;38;2;110;110;118my\x1b[0m");
        assert_eq!(
            dim("\x1b[38;2;12;12;13;48;2;199;184;247mx", Look::Dark),
            "\x1b[2m\x1b[38;2;6;6;6;48;2;99;92;123mx\x1b[0m"
        );
    }

    #[test]
    fn the_header_changes_as_long_as_it_is_there() {
        let mut screen = Screen::new(20, 6);
        screen.canvas.set_header(&["Lemma".into(), "Not connected".into()]);
        screen.say("one\n");
        screen.canvas.set_header(&["Lemma".into(), "Astra".into()]);
        screen.paint();
        assert_eq!(screen.rows()[..4], ["Lemma", "Astra", "", "one"]);
        screen.say("two\nthree\nfour\n");
        assert_eq!(screen.canvas.headed, None);
        screen.canvas.set_header(&["Lemma".into(), "Sol".into()]);
        screen.paint();
        assert_eq!(screen.all(), ["Lemma", "Astra", "", "one", "two", "three", "four"]);
    }

    /// What Windows Terminal does with its lines when it gets another width, as seen there.
    fn reflow(rows: &[(String, bool)], columns: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for (row, joins) in rows {
            if *joins { lines.last_mut().unwrap().push_str(row) } else { lines.push(row.clone()) }
        }
        let broken = lines.iter().flat_map(|line| {
            let characters: Vec<char> = line.trim_end().chars().collect();
            if characters.is_empty() {
                vec![String::new()]
            } else {
                characters.chunks(columns).map(String::from_iter).collect()
            }
        });
        broken.collect()
    }

    impl Screen {
        /// What a terminal does when somebody drags its edge: it breaks every line again, and what has no room leaves at
        /// the top. Returns everything that has left so far.
        fn drag(&mut self, columns: usize, height: usize, above: &mut Vec<String>) {
            let (old, _) = self.terminal.screen().size();
            self.terminal.screen_mut().set_scrollback(usize::MAX);
            for back in (1..=self.terminal.screen().scrollback()).rev() {
                self.terminal.screen_mut().set_scrollback(back);
                above.push(self.rows()[0].clone());
            }
            self.terminal.screen_mut().set_scrollback(0);
            let shown = &self.canvas.shown;
            let rows = self.rows().into_iter().enumerate().map(|(index, mut row)| {
                // A row that is full has its blanks up to the end.
                if shown.get(index + 1).is_some_and(|next| next.joins) {
                    row.extend(std::iter::repeat_n(' ', self.canvas.columns - row.chars().count()));
                }
                (row, shown[index].joins)
            });
            let rows: Vec<(String, bool)> = rows.collect();
            let row = usize::from(self.terminal.screen().cursor_position().0);
            assert_eq!(rows.len(), usize::from(old.get()));
            let lines = reflow(&rows[..=row], columns);
            let cursor = lines.len() - 1;
            let gone = (cursor + 1).saturating_sub(height);
            above.extend_from_slice(&lines[..gone]);
            let out = self.canvas.resize(columns, height, Some(cursor - gone));
            self.terminal = vt100::Parser::new(size(height), size(columns), 10_000);
            self.terminal.process(lines[gone..].join("\r\n").as_bytes());
            self.terminal.process(out.as_bytes());
        }
    }

    #[test]
    fn another_size_neither_loses_nor_repeats_anything() {
        let bare = |text: &str| text.replace([' ', '\n'], "");
        for (from, to) in [(40, 23), (23, 40), (40, 11), (12, 80), (30, 29)] {
            for height in [6, 9, 14] {
                let mut screen = Screen::new(from, 8);
                let words = |line: usize| format!("{line}: {}", "abc ".repeat(line * 7 % 17));
                let text: String = (0..12).map(|line| words(line) + "\n").collect();
                screen.panel = panel(&["-".repeat(from).as_str(), "> "]);
                screen.say(&text);
                let mut above = Vec::new();
                screen.drag(to, height, &mut above);
                screen.panel = panel(&["-".repeat(to).as_str(), "> "]);
                screen.paint();
                let whole = above.concat() + &screen.all().concat();
                assert_eq!(bare(&whole), bare(&text), "{from} to {to}, {height} high");
            }
        }
    }

    /// The same with everything that can happen meanwhile: words that nobody has seen yet, a panel that lies over some
    /// of them, and a line that is still growing.
    #[test]
    fn another_size_at_any_time_loses_nothing() {
        let mut state = 5_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        let bare = |text: &str| text.replace([' ', '\n', '\t'], "");
        for round in 0..600 {
            let mut screen = Screen::new(12 + next(50), 5 + next(30));
            let (mut said, mut above, mut count) = (String::new(), Vec::new(), 0);
            for _ in 0..3 {
                for step in 0..1 + next(4) {
                    let mut text = String::new();
                    for _ in 0..next(30) {
                        count += 1;
                        text += &format!("w{count}{}", ["\n", " ", " ", "\t", " ", "\n\n", "\n```\n"][next(7)]);
                    }
                    said += &text;
                    screen.canvas.push(&text, Kind::Answer);
                    let rows = 2 + next(12);
                    if step == 0 || next(3) > 0 {
                        screen.panel = Panel { over: next(rows), ..panel(&vec!["=="; rows]) };
                        screen.paint();
                    }
                }
                screen.drag(12 + next(50), 3 + next(30), &mut above);
                screen.panel = panel(&["=="]);
                screen.paint();
            }
            // The panel can have left with the rest.
            let all = (above.concat() + &screen.all().concat()).replace('=', "");
            assert_eq!(bare(&all), bare(&said), "round {round}");
        }
    }

    #[test]
    fn a_header_that_has_left_does_not_come_back() {
        let mut screen = Screen::new(30, 12);
        screen.canvas.set_header(&["Lemma".into(), "Not connected".into()]);
        screen.paint();
        let mut above = Vec::new();
        screen.drag(30, 4, &mut above);
        screen.paint();
        screen.canvas.set_header(&["Lemma".into(), "Astra".into()]);
        screen.paint();
        let all = above.concat() + &screen.all().concat();
        assert_eq!(all.matches("Lemma").count(), 1, "{all}");
    }

    #[test]
    fn a_mark_that_never_ends_does_no_harm() {
        let mut screen = Screen::new(20, 8);
        for _ in 0..100 {
            screen.say(&"\u{301}".repeat(1000));
        }
        assert!(screen.canvas.lines[0].text.len() <= 2 * MARKS);
        screen.say("a\u{301} is a letter");
        assert!(screen.rows()[0].contains("a\u{301} is a letter"), "{:?}", screen.rows());
    }

    #[test]
    fn a_tab_fills_a_row_to_its_end() {
        let mut screen = Screen::new(20, 8);
        screen.say(&format!("```\n{}\t{}\nafter", "a".repeat(17), "b".repeat(18)));
        assert_eq!(screen.rows()[..4], ["```", &"a".repeat(17), &"b".repeat(18), "after"]);
        let rows: Vec<_> = screen.canvas.rows().map(|row| (row.shown.width, row.shown.joins)).collect();
        assert_eq!(rows[1..3], [(20, false), (18, true)]);
    }

    #[test]
    fn leaving_keeps_the_conversation_and_nothing_else() {
        let mut screen = Screen::new(20, 6);
        screen.say("one\ntwo");
        let out = screen.canvas.close();
        screen.terminal.process(out.as_bytes());
        assert_eq!(screen.rows(), ["one", "two", "", "", "", ""]);
        assert_eq!(screen.terminal.screen().cursor_position(), (2, 0));
        assert!(!screen.terminal.screen().hide_cursor());
    }

    /// Any text, any size, any panel: what can be scrolled to is what was said.
    #[test]
    fn no_order_of_things_loses_a_word() {
        let mut state = 11_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        for round in 0..400 {
            let mut screen = Screen::new(6 + next(40), 4 + next(12));
            let mut said = String::new();
            for _ in 0..150 {
                let words =
                    ["x ", "lemma ", "数学 ", "e\u{301}tale ", "\n", "- ", "    ", "averyveryverylongword ", "\t"];
                let text: String = (0..next(6)).map(|_| words[next(words.len())]).collect();
                said += &text;
                let count = 1 + next(5);
                screen.panel = Panel { over: next(count), ..panel(&vec!["=="; count]) };
                screen.canvas.is_dim = next(4) == 0;
                screen.say(&text);
            }
            let bare = |text: &str| text.replace([' ', '\n', '\t'], "");
            (screen.panel, screen.canvas.is_dim) = (panel(&["=="]), false);
            screen.paint();
            assert_eq!(bare(&screen.all().concat()), bare(&said), "round {round}");
        }
    }
}
