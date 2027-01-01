//! What the screen shows, and the few bytes that change it.
//!
//! The conversation begins at the top and pushes its own beginning out of the screen with ordinary line feeds, so the
//! terminal keeps it, scrolls through it and copies from it like any other output. The panel stays at the bottom. This
//! knows only what is still on the screen, and it never does any I/O.

use std::borrow::Cow;
use std::fmt::Write;

use unicode_width::UnicodeWidthChar;

use super::code::{self, Inside, Language};
use super::edit::{clusters, width};
use super::markdown::{self, Setting};
use super::table::Table;
use crate::screen::{Ink, Look, RESET};

/// The terminal shows everything between these at once, if it can.
const BEGIN: &str = "\x1b[?2026h\x1b[?25l";
const END: &str = "\x1b[?2026l";
/// What every line of a program begins with.
const CODE: &str = "  ";
/// How many marks without any width can follow each other.
const MARKS: usize = 32;

/// What a line of the conversation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Lemma's own words.
    #[default]
    Own,
    /// The same on a ground of its own, which reaches to the edge of the window. Every blank of a program or a change counts.
    On(Ink),
    /// The words of a model, as it has written them.
    Answer,
}

/// What the model is in the middle of.
#[derive(Clone, Copy, Default)]
enum Block {
    #[default]
    Words,
    Code {
        mark: char,
        count: usize,
        language: Option<&'static Language>,
        inside: Inside,
    },
    /// Mathematics, until this ends it.
    Math(&'static str),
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

#[derive(Default)]
struct Line {
    /// Tells it from every other one, whatever comes before it.
    id: u64,
    /// What can be seen of it, with its styling.
    text: String,
    /// What the model has written. The text is made of that whenever there is more of it.
    source: Option<String>,
    is_drawn: bool,
    /// What can no longer be seen of the text, without its styling.
    gone: String,
    /// What the line is in the middle of, and whether it can begin something.
    block: Block,
    is_first: bool,
    kind: Kind,
    /// The line is a whole table.
    table: Option<Table>,
    ground: &'static str,
    /// What stands in front of every row.
    edge: &'static str,
    hang: Option<usize>,
    /// Its rows end anywhere, because every blank counts in it.
    is_code: bool,
    /// The beginning of the line has left the screen. How many blanks the rest begins with, and the rows after it.
    rest: Option<(usize, usize)>,
    /// Empty until somebody needs them.
    rows: Vec<Row>,
}

#[derive(Clone, Default)]
pub(super) struct Row {
    pub shown: Shown,
    /// Where it begins in the text, and in which style. In a table this is a line of it.
    pub start: usize,
    pub style: String,
}

/// What stands in one line of the screen.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Shown {
    pub text: String,
    pub width: usize,
    /// The row above is full, and the terminal goes on here by itself. Then it also copies both as one line.
    pub joins: bool,
    /// What the rest of the row is filled with.
    pub ground: String,
}

impl Shown {
    /// A full row has no rest, and there the terminal would take its last letter.
    fn write(&self, out: &mut String, columns: usize) {
        out.push_str(&self.text);
        if !self.ground.is_empty() && self.width < columns {
            out.extend([&*self.ground, "\x1b[K", RESET]);
        }
    }
}

pub struct Canvas {
    columns: usize,
    height: usize,
    lines: Vec<Line>,
    /// The last line can still grow.
    is_open: bool,
    /// How many marks without any width have come one after the other.
    marks: usize,
    /// What the model is in the middle of.
    block: Block,
    /// The last line is a table that can have more lines.
    is_table: bool,
    /// The last line of the model leaves room for something new.
    is_apart: bool,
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
            block: Block::Words,
            is_table: false,
            is_apart: true,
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
            lines.iter().for_each(|line| self.begin(line, Kind::Own));
            self.headed = Some(lines.len());
        }
    }

    fn begin(&mut self, text: &str, kind: Kind) {
        self.made += 1;
        self.is_table = false;
        let mut line = Line { id: self.made, kind, is_first: self.is_apart, ..Line::default() };
        match kind {
            Kind::Answer => (line.source, line.block) = (Some(text.to_owned()), self.block),
            Kind::On(ink) => {
                line.text = text.to_owned();
                (line.ground, line.is_code) = (self.look.ink(ink), ink != Ink::Said);
            }
            Kind::Own => line.text = text.to_owned(),
        }
        self.lines.push(line);
    }

    /// Adds text to the end. A line stays open until it ends.
    pub fn push(&mut self, text: &str, kind: Kind) {
        let text = self.within_reason(text);
        for piece in text.split_inclusive('\n') {
            let (piece, ends) = piece.strip_suffix('\n').map_or((piece, false), |piece| (piece, true));
            let is_more = self.is_open;
            let is_table = self.is_table && kind == Kind::Answer;
            match self.lines.last_mut() {
                Some(line) if is_more => line.extend(piece),
                Some(Line { table: Some(table), .. }) if is_table && table.takes(piece) => table.begin(piece),
                last => {
                    // One speaks after the other.
                    let is_other = |line: &Line| (line.kind == Kind::Answer) != (kind == Kind::Answer);
                    if last.is_some_and(|line| is_other(line) && !line.is_blank()) {
                        self.begin("", Kind::Own);
                    }
                    self.begin(piece, kind);
                }
            }
            if ends {
                self.settle();
            }
            self.is_open = !ends;
        }
    }

    /// The last line is complete. What does that mean for the next one?
    fn settle(&mut self) {
        let Some(line) = self.lines.last_mut().filter(|line| line.kind == Kind::Answer) else { return };
        line.rows.clear();
        line.is_drawn = false;
        if let Some(table) = &mut line.table {
            if let Some(text) = table.settle() {
                self.begin(&text, Kind::Answer);
                self.settle();
            }
            return;
        }
        let source = line.source.as_deref().unwrap_or_default();
        let is_blank = source.trim().is_empty();
        let is_quote = line.is_first && source.trim_start().starts_with('>');
        self.is_apart = is_blank || is_quote;
        match &mut self.block {
            Block::Words => {
                if let Some((mark, count, name)) = markdown::fence(source) {
                    let language = code::language(name);
                    self.block = Block::Code { mark, count, language, inside: Inside::Nothing };
                } else if let Some(end) = markdown::opens_math(source) {
                    self.block = Block::Math(end);
                } else if let [.., heads, below] = &mut self.lines[..]
                    && heads.kind == Kind::Answer
                    && heads.rest.is_none()
                    && matches!((heads.block, &heads.source), (Block::Words, Some(_)))
                    && let Some(table) = Table::new(
                        heads.source.as_deref().unwrap_or_default(),
                        below.source.as_deref().unwrap_or_default(),
                    )
                {
                    (heads.table, heads.source) = (Some(table), None);
                    heads.text.clear();
                    heads.rows.clear();
                    self.lines.pop();
                    self.is_table = true;
                }
            }
            Block::Code { mark, count, .. } if is_end(source, *mark, *count) => {
                (self.block, self.is_apart) = (Block::Words, true);
            }
            Block::Code { language: Some(language), inside, .. } => {
                *inside = code::paint(&mut String::new(), source, language, *inside, "", Look::Plain);
            }
            Block::Code { .. } => {}
            // Whoever forgets the end does not mean all of the answer.
            Block::Math(_) if is_blank => self.block = Block::Words,
            Block::Math(end) => {
                if let Some((_, rest)) = source.split_once(*end) {
                    self.block = markdown::opens_math(rest).map_or(Block::Words, Block::Math);
                }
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

    /// Ends the last line if there is something in it. Whatever the model says next begins outside of any code.
    pub fn end(&mut self) {
        if self.is_open {
            self.settle();
        }
        (self.is_open, self.is_table, self.is_apart, self.block) = (false, false, true, Block::Words);
    }

    /// Leaves one blank line before whatever comes next.
    pub fn gap(&mut self) {
        self.end();
        if self.lines.last().is_some_and(|line| !line.is_blank()) {
            self.begin("", Kind::Own);
        }
    }

    /// Says something while a line or a table is still growing, above that. Its words stay together.
    pub fn insert(&mut self, text: &str, kind: Kind) {
        let is_whole = self.lines.last().is_some_and(Line::is_whole);
        let before = (self.is_open, self.is_table, self.is_apart, self.block);
        if let Some(Line { table: Some(table), .. }) = self.lines.last_mut().filter(|_| self.is_table && !is_whole) {
            // A part of it has left the screen, so the rest goes on below.
            let table = table.rest();
            self.is_open = false;
            self.push(text, kind);
            self.gap();
            self.begin("", Kind::Answer);
            if let Some(line) = self.lines.last_mut() {
                (line.source, line.table) = (None, Some(table));
            }
            (self.is_open, self.is_table, self.is_apart, self.block) = before;
            return;
        }
        if !(self.is_open || self.is_table) || !is_whole {
            if let Some(line) = self.lines.last_mut().filter(|_| self.is_open) {
                line.extend("");
            }
            self.is_open = false;
            return self.push(text, kind);
        }
        let last = self.lines.pop();
        self.is_open = false;
        self.push(text, kind);
        self.gap();
        self.lines.extend(last);
        (self.is_open, self.is_table, self.is_apart, self.block) = before;
    }

    fn lay(&mut self) {
        let last = self.lines.len().saturating_sub(1);
        for (at, line) in self.lines.iter_mut().enumerate().filter(|(_, line)| line.rows.is_empty()) {
            if !line.is_drawn && line.source.is_some() {
                line.draw(self.look, self.columns, self.is_open && at == last);
            }
            line.rows = match &mut line.table {
                Some(table) => table.lay(self.columns, self.look),
                None => line.lay(self.columns),
            };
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
        wanted.extend(panel.rows.into_iter().map(|text| Shown { text, width: usize::MAX, ..Shown::default() }));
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
            wanted[from..end].iter().for_each(|row| row.write(&mut out, self.columns));
            at = end;
        }
        self.shown = wanted;
        let rows = self.lines.iter().flat_map(|line| (0..line.rows.len()).map(|row| (line.id, row, line.length())));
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
                row.write(out, self.columns);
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
            line.cut(rows, 0, self.columns, self.look);
        }
    }

    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.lines.iter().flat_map(|line| &line.rows)
    }

    fn dimmed(&self, shown: &Shown) -> Shown {
        if !self.is_dim || self.look == Look::Plain || shown.text.is_empty() {
            return shown.clone();
        }
        let ground = if shown.ground.is_empty() { String::new() } else { hushed(&shown.ground, self.look) };
        Shown { text: dim(&shown.text, self.look), ground, ..*shown }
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
        for line in &mut self.lines {
            line.rows.clear();
            line.is_drawn = false;
            line.table.iter_mut().for_each(Table::forget_plan);
        }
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
            line.cut_for_good(row, passed, self.columns, self.look);
        }
        let rest = rest.map(|(id, ..)| *id);
        for (index, &(id, row, length)) in painted[..at].iter().enumerate() {
            if Some(id) == rest || painted.get(index + 1).is_some_and(|next| next.0 == id) {
                continue;
            }
            // All that was there of this line is gone. There can be more of it by now, or below a panel.
            let Some(place) = self.lines.iter().position(|line| line.id == id) else { continue };
            let line = &mut self.lines[place];
            if line.length() > length {
                line.cut_for_good(row, self.shown[index].width, self.columns, self.look);
                line.drop_blank();
            } else if row + 1 < line.rows.len() {
                line.cut_for_good(row + 1, 0, self.columns, self.look);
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

/// Whether this ends a block of code that began with so many of these marks.
fn is_end(source: &str, mark: char, count: usize) -> bool {
    let source = source.trim();
    source.len() >= count && source.chars().all(|one| one == mark)
}

/// The text as rows of this width, outside of any line.
pub(super) fn broken(text: &str, columns: usize) -> Vec<Shown> {
    let line = Line { text: text.to_owned(), ..Line::default() };
    line.lay(columns).into_iter().map(|row| row.shown).collect()
}

/// What is left of a text once all of this has been seen. Its marks can mean something else by now and be gone or be there again,
/// so then only the letters count.
fn after(text: &str, gone: &str) -> String {
    let find = |is_exact: bool| {
        let counts = |one: &char| is_exact || !one.is_whitespace() && !"*_`\\[]()<>".contains(*one);
        let mut gone = gone.chars().filter(counts).peekable();
        let (mut style, mut at) = (String::new(), 0);
        while gone.peek().is_some() {
            let rest = &text[at..];
            if let Some(found) = styling(rest) {
                follow(&mut style, found);
                at += found.len();
                continue;
            }
            let Some(one) = rest.chars().next() else { break };
            if counts(&one) && gone.next() != Some(one) && is_exact {
                return None;
            }
            at += one.len_utf8();
        }
        Some(style + &text[at..])
    };
    find(true).or_else(|| find(false)).unwrap_or_default()
}

/// Keeps track of the style that a text is in.
fn follow(style: &mut String, found: &str) {
    if found == RESET { style.clear() } else { style.push_str(found) }
}

/// The styling that a text begins with, if it begins with one.
fn styling(text: &str) -> Option<&str> {
    text.starts_with("\x1b[").then(|| &text[..text.find('m').map_or(text.len(), |end| end + 1)])
}

/// How wide a row is without its styling.
pub(super) fn plain_width(text: &str) -> usize {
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
    let quiet = look.quiet();
    let (mut out, mut rest) = (format!("\x1b[{quiet}m"), text);
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        let style = styling(&rest[at..]).unwrap_or(&rest[at..=at]);
        rest = &rest[at + style.len()..];
        if style == RESET {
            let _ = write!(out, "\x1b[0;{quiet}m");
        } else if style.contains(";2;") {
            out += &hushed(style, look);
        }
    }
    out + rest + RESET
}

/// The same colors closer to the background. Only what fills a cell needs that on a dark one, where the terminal darkens letters by
/// itself.
fn hushed(style: &str, look: Look) -> String {
    let background = if look == Look::Light { 255 } else { 0 };
    // Nothing is bold or underlined here. Only the colors are left.
    let numbers = style.trim_start_matches("\x1b[").trim_end_matches('m');
    let colors = numbers.find("38;2;").or_else(|| numbers.find("48;2;")).map_or("", |at| &numbers[at..]);
    let halved = colors.split(';').enumerate().map(|(at, number)| match number.parse::<u32>() {
        Ok(value) if at % 5 >= 2 => u32::midpoint(value, background).to_string(),
        _ => number.to_owned(),
    });
    format!("\x1b[{}m", halved.collect::<Vec<_>>().join(";"))
}

impl Line {
    fn is_blank(&self) -> bool {
        self.table.is_none() && self.source.as_ref().unwrap_or(&self.text).is_empty()
    }

    /// Nothing of it has left the screen.
    fn is_whole(&self) -> bool {
        self.rest.is_none() && self.table.as_ref().is_none_or(Table::is_whole)
    }

    /// Gets larger with everything that is added.
    fn length(&self) -> usize {
        self.table.as_ref().map_or_else(|| self.source.as_ref().unwrap_or(&self.text).len(), Table::length)
    }

    fn extend(&mut self, piece: &str) {
        match (&mut self.table, &mut self.source) {
            // That shows once the line is complete.
            (Some(table), _) => return table.extend(piece),
            (_, Some(source)) => source.push_str(piece),
            _ => self.text.push_str(piece),
        }
        self.is_drawn = false;
        self.rows.clear();
    }

    /// Makes what can be seen from what was written.
    fn draw(&mut self, look: Look, columns: usize, is_open: bool) {
        let source = self.source.as_deref().unwrap_or_default();
        let setting = Setting { look, is_open, is_first: self.is_first, is_cell: false, columns };
        let mut text = match self.block {
            _ if look == Look::Plain => {
                self.is_code = matches!(self.block, Block::Code { .. });
                source.to_owned()
            }
            Block::Words => {
                let drawn = markdown::line(source, setting);
                (self.hang, self.edge) = (drawn.hang, drawn.edge);
                let is_fence = markdown::fence(source).is_some();
                self.ground = if is_fence { look.ink(Ink::Code) } else { "" };
                drawn.text
            }
            Block::Math(_) => source.to_owned(),
            Block::Code { mark, count, language, inside } => {
                (self.is_code, self.ground) = (true, look.ink(Ink::Code));
                let bare = source.trim();
                // It can be that the end is not complete.
                let may_end = is_open && !bare.is_empty() && bare.chars().all(|one| one == mark);
                let mut text = format!("{}{CODE}", self.ground);
                match language {
                    // A blank line has no blanks.
                    _ if may_end || bare.is_empty() || is_end(source, mark, count) => text.clear(),
                    Some(language) => {
                        code::paint(&mut text, source, language, inside, self.ground, look);
                    }
                    None => text.push_str(source),
                }
                text
            }
        };
        if !self.gone.is_empty() {
            text = after(&text, &self.gone);
        }
        (self.text, self.is_drawn) = (text, true);
    }

    /// Whether a blank may end a row. In code and tables every one of them counts.
    fn has_words(&self) -> bool {
        !(self.is_code || self.source.as_ref().is_some_and(|source| source.starts_with('|')))
    }

    /// How far the rows after the first one are indented: to where the text of the first one begins.
    fn hang(&self, columns: usize) -> usize {
        let mut text = String::new();
        let mut rest = self.text.as_str();
        // The first word is enough.
        while !rest.is_empty() && !text.trim_start().contains(' ') {
            if let Some(style) = styling(rest) {
                rest = &rest[style.len()..];
                continue;
            }
            let end = rest.find(' ').map_or(rest.len(), |end| end + 1);
            let end = rest[..end].find('\x1b').unwrap_or(end).max(1);
            text.push_str(&rest[..end]);
            rest = &rest[end..];
        }
        let words = text.trim_start_matches(' ');
        let blanks = text.len() - words.len();
        let mark = words.split(' ').next().unwrap_or_default();
        let is_number =
            |mark: &str| mark.len() < 5 && mark.trim_end_matches(['.', ')']).bytes().all(|c| c.is_ascii_digit());
        let is_mark =
            matches!(mark, "-" | "*" | "+" | "•" | "›" | ">") || mark.ends_with(['.', ')']) && is_number(mark);
        let own = blanks + if is_mark && words.len() > mark.len() { width_of(mark) + 1 } else { 0 };
        let hang = self.hang.unwrap_or(own);
        if hang <= columns / 2 && columns > 7 { hang } else { 0 }
    }

    fn lay(&self, columns: usize) -> Vec<Row> {
        struct Break {
            /// How much of the row is before it.
            end: usize,
            width: usize,
            /// Where the text goes on, and in which style.
            start: usize,
            style: String,
        }
        let (lead, hang) = self.rest.unwrap_or_else(|| self.indents(columns));
        let has_words = self.has_words();
        let mut style = String::new();
        let begin = |start: usize, style: &str, indent: usize, joins: bool| {
            let edge = if indent >= 2 { self.edge } else { "" };
            let blanks = if edge.is_empty() { indent } else { indent - 2 };
            let text = format!("{}{edge}{}{style}", self.ground, " ".repeat(blanks));
            let shown = Shown { text, width: indent, joins, ground: self.ground.to_owned() };
            Row { shown, start, style: style.to_owned() }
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
                follow(&mut style, found);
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

    /// How many blanks the first row and the others begin with.
    fn indents(&self, columns: usize) -> (usize, usize) {
        let hang = self.hang(columns);
        (if self.edge.is_empty() { 0 } else { hang }, hang)
    }

    /// What has left was broken for another width.
    fn cut_for_good(&mut self, row: usize, gone: usize, columns: usize, look: Look) {
        match (&mut self.table, self.rows.get(row)) {
            (Some(table), Some(row)) => table.cut_to(row.start),
            _ => self.cut(row, gone, columns, look),
        }
    }

    /// The blank that would have ended a row which has left.
    fn drop_blank(&mut self) {
        let mut at = 0;
        while let Some(style) = styling(&self.text[at..]) {
            at += style.len();
        }
        if self.has_words() && self.text[at..].starts_with(' ') {
            self.text.remove(at);
            self.gone.push(' ');
        }
    }

    /// Drops everything before this row, and this many columns of it, in a line that was laid out for a certain width.
    fn cut(&mut self, row: usize, gone: usize, columns: usize, look: Look) {
        if let Some(table) = &mut self.table {
            table.cut(&self.rows, row, columns, look);
            self.rows.clear();
            return;
        }
        let (first, hang) = self.rest.unwrap_or_else(|| self.indents(columns));
        let Some(row) = self.rows.get(row) else { return };
        let (mut start, mut style, mut lead) = (row.start, row.style.clone(), if row.shown.joins { 0 } else { hang });
        if row.start == 0 {
            lead = first;
        }
        let (mut passed, mut column) = (gone, lead);
        let has_words = self.has_words();
        if passed > 0 {
            passed = passed.saturating_sub(std::mem::take(&mut lead));
        }
        while passed > 0 && start < self.text.len() {
            let rest = &self.text[start..];
            if let Some(found) = styling(rest) {
                follow(&mut style, found);
                start += found.len();
                continue;
            }
            let (_, cluster) = clusters(rest).next().expect("something is left");
            let wide = wide(cluster, column, columns, has_words).min(columns.saturating_sub(column));
            (passed, column) = (passed.saturating_sub(wide), column + wide);
            start += cluster.len();
        }
        let mut rest = &self.text[..start];
        while !rest.is_empty() && self.source.is_some() {
            let style = styling(rest).map_or(0, str::len);
            let end = rest[style..].find('\x1b').map_or(rest.len(), |end| style + end);
            self.gone.push_str(&rest[style..end]);
            rest = &rest[end..];
        }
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
        assert_eq!(all[1..4], ["  for x in", "range(3):", "      y"]);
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
        screen.canvas.insert("  Queued.\n", Kind::Own);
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
                    said += &text.replace("```", "");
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
        screen.say(&format!("```\n{}\t{}\nafter", "a".repeat(15), "b".repeat(18)));
        assert_eq!(screen.rows()[..4], ["", &format!("  {}", "a".repeat(15)), &"b".repeat(18), "  after"]);
        let rows: Vec<_> = screen.canvas.rows().map(|row| (row.shown.width, row.shown.joins)).collect();
        assert_eq!(rows[1..3], [(20, false), (18, true)]);
    }

    /// The color below a cell, and what is in it.
    impl Screen {
        fn ground(&self, row: u16, column: u16) -> vt100::Color {
            self.terminal.screen().cell(row, column).unwrap().bgcolor()
        }
    }

    const RESEARCH: &str = "## Result\n\n**The infimum is zero.** Take `x_n = 1/n`.\n\n```python\ndef f(n):\n\n    return 1 / n\n```\n\n\
        | n | f(n) |\n|---|---:|\n| 1 | 1.0 |\n| 20 | 0.05 |\n\nSo |x| < 2 and a*b*c = 1.\n> quoted words that go on for a while\n";

    const DRAWN: [&str; 22] = [
        "Result",
        "",
        "The infimum is zero. Take",
        "x_n = 1/n.",
        "",
        "  python",
        "  def f(n):",
        "",
        "      return 1 / n",
        "",
        "",
        "┌────┬──────┐",
        "│  n │ f(n) │",
        "╞════╪══════╡",
        "│  1 │  1.0 │",
        "│ 20 │ 0.05 │",
        "└────┴──────┘",
        "",
        "So |x| < 2 and a*b*c = 1.",
        "",
        "│ quoted words that go on",
        "│ for a while",
    ];

    /// However it arrives, and even if most of it has left the screen by the time that the rest comes.
    #[test]
    fn what_a_model_writes_is_drawn() {
        let source = RESEARCH.replace("1.\n> ", "1.\n\n> ");
        for height in [30, 9] {
            for size in [1, 2, 3, 7, 1000] {
                let mut screen = Screen::new(28, height);
                let letters: Vec<char> = source.chars().collect();
                letters.chunks(size).for_each(|piece| screen.say(&piece.iter().collect::<String>()));
                assert_eq!(screen.all(), DRAWN, "{size} at once, {height} high");
            }
        }
        let mut screen = Screen::new(28, 30);
        screen.say(&source);
        // The ground of a program reaches to the edge, and only there.
        let code = screen.ground(5, 0);
        assert!(code != vt100::Color::Default);
        for row in 5..10 {
            assert_eq!([screen.ground(row, 3), screen.ground(row, 27)], [code, code], "{row}");
        }
        for row in [4, 10, 11, 18] {
            assert_eq!(screen.ground(row, 27), vt100::Color::Default, "{row}");
        }
        // Nobody gets blanks that nobody has written.
        let text = screen.terminal.screen().contents();
        assert!(text.contains("  def f(n):\n\n      return"), "{text:?}");
    }

    #[test]
    fn a_question_has_a_ground_of_its_own() {
        let mut screen = Screen::new(20, 12);
        screen.canvas.push("› one that is longer\n\n  than a row\n", Kind::On(Ink::Said));
        screen.canvas.gap();
        screen.say("An answer.");
        assert_eq!(screen.all(), ["› one that is longer", "", "  than a row", "", "An answer."]);
        let said = screen.ground(0, 0);
        for row in 0..3 {
            assert!([0, 10, 19].iter().all(|column| screen.ground(row, *column) == said), "{row}");
        }
        assert!(said != vt100::Color::Default && screen.ground(3, 0) == vt100::Color::Default);
        screen.canvas.is_dim = true;
        screen.paint();
        assert!(![said, vt100::Color::Default].contains(&screen.ground(1, 19)));
    }

    /// A program, a table and mathematics in every state, with other things in between, and windows of any size.
    #[test]
    fn nothing_drawn_gets_lost() {
        let mut state = 21_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        let bare = |text: &str| text.chars().filter(char::is_ascii_alphanumeric).collect::<String>();
        for round in 0..500 {
            let mut screen = Screen::new(16 + next(60), 4 + next(20));
            let (mut said, mut count) = (String::new(), 0);
            for _ in 0..12 {
                let mut word = || {
                    count += 1;
                    format!("w{count:03}")
                };
                let block = match next(6) {
                    0 => format!("**{} {}** *{}* `{}`\n", word(), word(), word(), word()),
                    1 => format!("\n```\n{} {}\n\n  {}\n```\n", word(), word(), word()),
                    2 => format!(
                        "\n|{}|{}|\n|---|---|\n|{}|{}|\n|{}|{}|\n\n",
                        word(),
                        word(),
                        word(),
                        word(),
                        word(),
                        word()
                    ),
                    3 => format!("\n# {} {}\n- {} {}\n", word(), word(), word(), word()),
                    4 => format!("\n> {} {} {} {}\n\n", word(), word(), word(), word()),
                    _ => format!(
                        "$$\n{} & {}\n$$\n{} ",
                        word(),
                        word(),
                        (0..next(40)).map(|_| word() + " ").collect::<String>()
                    ),
                };
                said += &block;
                let letters: Vec<char> = block.chars().collect();
                for piece in letters.chunks(1 + next(40)) {
                    let count = 1 + next(4);
                    screen.panel = Panel { over: next(count), ..panel(&vec!["=="; count]) };
                    screen.say(&piece.iter().collect::<String>());
                }
            }
            screen.panel = panel(&["=="]);
            screen.canvas.end();
            screen.paint();
            assert_eq!(bare(&screen.all().concat()), bare(&said), "round {round}: {:#?}", screen.all());
        }
    }

    /// After a new size a table can be there again from a line on that was there, and nothing is ever missing.
    #[test]
    fn a_table_survives_another_size() {
        for height in [5, 8, 20] {
            for to in [14, 30, 90] {
                let mut screen = Screen::new(40, height);
                let lines: String = (0..12).map(|line| format!("| line{line}. | some words about it |\n")).collect();
                let (first, last) = lines.split_at(lines.find("| line9").unwrap());
                screen.say(&format!("| a | b |\n|---|---|\n{first}"));
                let mut above = Vec::new();
                screen.drag(to, height + 2, &mut above);
                screen.say(last);
                screen.say("\nEnd\n");
                let all = above.concat() + &screen.all().concat();
                for line in 0..12 {
                    assert!(all.contains(&format!("line{line}.")), "{height} high, to {to}: {line} in {all}");
                }
                assert!(all.ends_with("End"));
            }
        }
    }

    #[test]
    fn a_remark_does_not_split_a_table_or_a_program() {
        let mut screen = Screen::new(30, 20);
        screen.say("| a | b |\n|---|---|\n| 1 | 2 |\n");
        screen.canvas.insert("  Queued.\n", Kind::Own);
        screen.say("| 3 | 4 |\n\n```\na\n");
        screen.canvas.insert("  Queued.\n", Kind::Own);
        screen.say("b\n```\n");
        let all = screen.all();
        assert_eq!(all[..3], ["  Queued.", "", "┌───┬───┐"]);
        assert!(all.contains(&"│ 3 │ 4 │".to_owned()), "{all:#?}");
        assert!(!all.concat().contains('`'), "{all:#?}");
    }

    #[test]
    fn a_table_goes_on_below_a_remark_when_its_beginning_has_left() {
        let mut screen = Screen::new(30, 8);
        screen.say("| n | word |\n|---|---|\n");
        (0..20).for_each(|n| screen.say(&format!("| {n} | w{n} |\n")));
        screen.say("| 20 | SEC");
        screen.canvas.insert("  Queued.\n", Kind::Own);
        screen.say("RET |\n| 21 | w21 |\n");
        screen.canvas.insert("  Again.\n", Kind::Own);
        screen.say("| 22 | w22 |\n\nafter **it**");
        let all = screen.all();
        let at = |part: &str| {
            let found: Vec<_> =
                all.iter().enumerate().filter(|(_, row)| row.contains(part)).map(|(at, _)| at).collect();
            assert_eq!(found.len(), 1, "{part}: {all:#?}");
            found[0]
        };
        let order = ["w19", "Queued.", "│ SECRET │", "w21", "Again.", "w22", "after it"].map(at);
        assert!(order.is_sorted(), "{all:#?}");
        assert!(!all.concat().contains('|'), "{all:#?}");
    }

    #[test]
    fn mathematics_of_several_lines_keeps_its_stars() {
        let source = "so \\[\na *b* c\n\\] and \\[\nd *e* f\n\\]\n\n\\(x\n*y* z\\)\n\n\\begin{align*}\na *b* &= c\n\\end{align*}\nnow *so*";
        let mut screen = Screen::new(40, 30);
        screen.say(source);
        let all = screen.all().join("\n");
        assert!(all.contains(source.strip_suffix("*so*").unwrap()), "{all}");
        assert!(all.contains("now so"), "{all}");
    }

    #[test]
    fn without_styles_the_marks_stay() {
        let mut screen = Screen::new(40, 30);
        screen.canvas = Canvas::new(40, 30, Look::Plain);
        screen.say(RESEARCH);
        let all = screen.all();
        for part in [
            "## Result",
            "**The infimum is zero.**",
            "```python",
            "|  n | f(n) |",
            "+====+======+",
            "> quoted words that go on for a while",
        ] {
            assert!(all.iter().any(|row| row.contains(part)), "{part}: {all:#?}");
        }
        assert!(!screen.canvas.paint(&Panel::default()).contains(";2;"));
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
