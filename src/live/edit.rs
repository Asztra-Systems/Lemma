//! The text that somebody is writing, and how it lies on the screen. Nothing here knows about terminals.

use std::ops::Range;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The characters of a text as people see them, and where each begins. An accent belongs to its letter. No writing needs
/// more than a few of them on one letter, and nobody should be able to make one that never ends.
pub fn clusters(text: &str) -> impl Iterator<Item = (usize, &str)> {
    const MOST: usize = 32;
    const JOINER: char = '\u{200d}';
    let is_flag = |character: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&character);
    let is_shade = |character: char| ('\u{1f3fb}'..='\u{1f3ff}').contains(&character);
    let mut start = 0;
    std::iter::from_fn(move || {
        let rest = text.get(start..).filter(|rest| !rest.is_empty())?;
        let mut characters = rest.char_indices().peekable();
        let (_, first) = characters.next()?;
        let (mut last, mut flags) = (first, u32::from(is_flag(first)));
        let (mut end, mut count) = (first.len_utf8(), 1);
        while let Some((at, next)) = characters.next_if(|(_, next)| {
            let is_part = next.width() == Some(0) || last == JOINER && !next.is_ascii() || is_shade(*next);
            count < MOST && !first.is_control() && (is_part || flags == 1 && is_flag(*next))
        }) {
            flags += u32::from(is_flag(next));
            (last, end, count) = (next, at + next.len_utf8(), count + 1);
        }
        let found = (start, &rest[..end]);
        start += end;
        Some(found)
    })
}

/// How many columns such a character takes.
pub fn width(cluster: &str) -> usize {
    cluster.width().min(2)
}

/// A text with a place where typing goes on.
#[derive(Default)]
pub struct Editor {
    text: String,
    cursor: usize,
    /// The column that moving up and down keeps to.
    column: Option<usize>,
    /// How often the text has changed.
    changes: u64,
}

/// A text in rows of a certain width.
pub struct Layout {
    pub rows: Vec<Range<usize>>,
    /// The row and the column of the cursor.
    pub cursor: (usize, usize),
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn changes(&self) -> u64 {
        self.changes
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: String) {
        (self.cursor, self.column) = (text.len(), None);
        self.changes += 1;
        self.text = text;
    }

    pub fn take(&mut self) -> String {
        (self.cursor, self.column) = (0, None);
        self.changes += 1;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, text: &str) {
        self.changes += 1;
        self.text.insert_str(self.cursor, text);
        (self.cursor, self.column) = (self.cursor + text.len(), None);
    }

    pub fn backspace(&mut self) {
        self.remove(self.before()..self.cursor);
    }

    pub fn delete(&mut self) {
        self.remove(self.cursor..self.after());
    }

    pub fn delete_word(&mut self) {
        self.remove(self.word_before()..self.cursor);
    }

    /// Everything before the cursor on its line.
    pub fn delete_to_start(&mut self) {
        self.remove(self.line().start..self.cursor);
    }

    pub fn delete_to_end(&mut self) {
        self.remove(self.cursor..self.line().end);
    }

    pub fn left(&mut self) {
        self.go(self.before());
    }

    pub fn right(&mut self) {
        self.go(self.after());
    }

    pub fn word_left(&mut self) {
        self.go(self.word_before());
    }

    pub fn word_right(&mut self) {
        let rest = &self.text[self.cursor..];
        let word = rest.find(|character: char| !character.is_whitespace()).unwrap_or(rest.len());
        let end = rest[word..].find(char::is_whitespace).map_or(rest.len(), |end| word + end);
        self.go(self.cursor + end);
    }

    pub fn home(&mut self) {
        self.go(self.line().start);
    }

    pub fn end(&mut self) {
        self.go(self.line().end);
    }

    /// Moves by one row. Returns false if there is none in that direction.
    pub fn vertically(&mut self, down: bool, columns: usize) -> bool {
        let Layout { rows, cursor: (row, column) } = self.layout(columns);
        let target = if down { rows.get(row + 1) } else { row.checked_sub(1).map(|row| &rows[row]) };
        let Some(target) = target else {
            return false;
        };
        let wanted = self.column.unwrap_or(column);
        let mut passed = 0;
        let is_before = |(_, cluster): &(usize, &str)| {
            passed += columns_of(cluster);
            passed <= wanted
        };
        let end = clusters(&self.text[target.clone()]).take_while(is_before).last();
        let mut cursor = target.start + end.map_or(0, |(start, cluster)| start + cluster.len());
        // Where a row was broken, its end is the start of the next one.
        if cursor == target.end && rows.iter().any(|row| row.start == cursor && row.start != target.start) {
            cursor = clusters(&self.text[target.clone()]).last().map_or(cursor, |(start, _)| target.start + start);
        }
        (self.cursor, self.column) = (cursor, Some(wanted));
        true
    }

    /// Breaks the text into rows. A row ends after a blank if there is one, and in the middle of a word otherwise.
    pub fn layout(&self, columns: usize) -> Layout {
        let columns = columns.max(2);
        let mut rows = Vec::new();
        let (mut start, mut used, mut blank) = (0, 0, None);
        for (at, cluster) in clusters(&self.text) {
            if cluster == "\n" {
                rows.push(start..at);
                (start, used, blank) = (at + 1, 0, None);
                continue;
            }
            let width = columns_of(cluster);
            if used + width > columns {
                let next = blank.filter(|next| *next > start).unwrap_or(at);
                rows.push(start..next);
                used = clusters(&self.text[next..at]).map(|(_, cluster)| columns_of(cluster)).sum();
                (start, blank) = (next, None);
            }
            used += width;
            if cluster == " " || width == 2 {
                blank = Some(at + cluster.len());
            }
        }
        rows.push(start..self.text.len());
        let row = rows.iter().rposition(|row| row.start <= self.cursor).unwrap_or(0);
        let column = clusters(&self.text[rows[row].start..self.cursor]).map(|(_, cluster)| columns_of(cluster)).sum();
        if column >= columns {
            // The row is full, and the next character begins another one.
            rows.push(self.cursor..self.cursor);
            rows.sort_by_key(|row| (row.start, row.end));
            return Layout { rows, cursor: (row + 1, 0) };
        }
        Layout { rows, cursor: (row, column) }
    }

    fn go(&mut self, cursor: usize) {
        (self.cursor, self.column) = (cursor, None);
    }

    fn remove(&mut self, range: Range<usize>) {
        self.changes += u64::from(!range.is_empty());
        self.go(range.start);
        self.text.replace_range(range, "");
    }

    /// Where the character before the cursor begins.
    fn before(&self) -> usize {
        // An accent reaches back over a few characters at most, so a long text is not read from its beginning.
        let from = self.text[..self.cursor].char_indices().rev().take(32).last().map_or(0, |(at, _)| at);
        clusters(&self.text[from..self.cursor]).last().map_or(0, |(at, _)| from + at)
    }

    fn after(&self) -> usize {
        self.cursor + clusters(&self.text[self.cursor..]).next().map_or(0, |(_, cluster)| cluster.len())
    }

    fn word_before(&self) -> usize {
        let text = self.text[..self.cursor].trim_end();
        text.rfind(char::is_whitespace)
            .map_or(0, |space| space + text[space..].chars().next().map_or(0, char::len_utf8))
    }

    fn line(&self) -> Range<usize> {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |end| end + 1);
        let end = self.text[self.cursor..].find('\n').map_or(self.text.len(), |end| self.cursor + end);
        start..end
    }
}

/// How wide something is where somebody types. A tab is shown as blanks there, and other control characters as a sign.
fn columns_of(cluster: &str) -> usize {
    match cluster {
        "\t" => 4,
        _ if cluster.starts_with(char::is_control) => 1,
        _ => width(cluster),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert(text);
        editor
    }

    fn rows(text: &str, columns: usize) -> Vec<String> {
        let editor = editor(text);
        editor.layout(columns).rows.into_iter().map(|row| editor.text()[row].to_owned()).collect()
    }

    #[test]
    fn no_character_goes_on_forever() {
        let text = format!("a{}", "\u{301}".repeat(1000));
        assert!(clusters(&text).all(|(_, cluster)| cluster.chars().count() <= 32));
        assert_eq!(clusters(&text).map(|(_, cluster)| cluster).collect::<String>(), text);
    }

    #[test]
    fn a_character_goes_as_a_whole() {
        for (text, count) in [("x\u{304}", 1), ("ℚ[x]", 4), ("e\u{301}\u{323}a", 2), ("👩‍🔬x", 2), ("🇩🇪🇫🇷", 2), ("👍🏽", 1)]
        {
            assert_eq!(clusters(text).count(), count, "{text}");
            assert_eq!(clusters(text).map(|(_, cluster)| cluster).collect::<String>(), text);
            let mut editor = editor(text);
            (0..count).for_each(|_| editor.backspace());
            assert!(editor.is_empty(), "{text}: {:?} is left", editor.text());
        }
        assert_eq!(clusters("a\n\u{301}b").count(), 4);
    }

    #[test]
    fn typing_goes_on_where_the_cursor_is() {
        let mut editor = editor("find a proof");
        editor.word_left();
        editor.insert("short ");
        assert_eq!(editor.text(), "find a short proof");
        editor.delete_word();
        editor.delete();
        assert_eq!(editor.text(), "find a roof");
        editor.home();
        editor.delete_to_end();
        assert!(editor.is_empty());
        editor.left();
        editor.backspace();
        editor.delete();
        editor.word_right();
        editor.insert("one\ntwo");
        editor.delete_to_start();
        assert_eq!(editor.text(), "one\n");
        editor.home();
        editor.left();
        editor.word_left();
        editor.insert("ℝ");
        assert_eq!(editor.text(), "ℝone\n");
    }

    #[test]
    fn rows_end_between_words() {
        assert_eq!(rows("let x be nilpotent", 10), ["let x be ", "nilpotent"]);
        assert_eq!(rows("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
        assert_eq!(rows("a\n\nb", 9), ["a", "", "b"]);
        assert_eq!(rows("数学数学", 5), ["数学", "数学"]);
        assert_eq!(rows("", 5), [""]);
        // Full to the edge, so the next character goes below.
        assert_eq!(rows("abcde", 5), ["abcde", ""]);
        assert_eq!(editor("abcde").layout(5).cursor, (1, 0));
    }

    #[test]
    fn up_and_down_keep_to_a_column() {
        let mut editor = editor("abcdef\nx\nabcdef");
        editor.left();
        assert!(editor.vertically(false, 20) && editor.vertically(false, 20));
        assert_eq!(editor.layout(20).cursor, (0, 5));
        assert!(!editor.vertically(false, 20));
        assert!(editor.vertically(true, 20) && editor.vertically(true, 20) && !editor.vertically(true, 20));
        assert_eq!(editor.layout(20).cursor, (2, 5));
        // In a long line that was broken as well.
        editor.set("aaaa bbbb cccc".into());
        assert!(editor.vertically(false, 5) && editor.vertically(false, 5) && !editor.vertically(false, 5));
        assert_eq!(editor.layout(5).cursor, (0, 4));
    }

    /// Whatever is typed, wherever the cursor goes: nothing is torn and nothing is lost.
    #[test]
    fn no_order_of_keys_does_any_harm() {
        let pieces = ["a", " ", "\n", "é", "x\u{304}", "数", "👩‍🔬", "\t", "wide words "];
        let mut state = 7_u32;
        let mut next = |most: usize| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) as usize % most
        };
        let mut editor = Editor::default();
        for _ in 0..20_000 {
            let columns = 2 + next(12);
            match next(13) {
                0 => editor.backspace(),
                1 => editor.delete(),
                2 => editor.left(),
                3 => editor.right(),
                4 => drop(editor.vertically(false, columns)),
                5 => drop(editor.vertically(true, columns)),
                6 => editor.word_left(),
                7 => editor.word_right(),
                8 => {
                    (
                        editor.home(),
                        if next(9) == 0 {
                            editor.delete_to_end()
                        },
                    )
                        .0
                }
                9 => editor.end(),
                10 if next(5) == 0 => editor.delete_word(),
                _ => editor.insert(pieces[next(pieces.len())]),
            }
            assert!(editor.text.is_char_boundary(editor.cursor));
            let Layout { rows, cursor: (row, column) } = editor.layout(columns);
            assert!(row < rows.len() && column < columns, "{:?} {row} {column}", editor.text);
            let shown: String = rows.iter().map(|row| &editor.text[row.clone()]).collect();
            assert_eq!(shown, editor.text.replace('\n', ""));
        }
    }
}
