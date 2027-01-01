//! A table of a model, drawn as one.

use super::canvas::{Row, Shown, broken, plain_width};
use super::markdown::{self, Setting};
use crate::screen::{Ink, Look};

#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// Nobody has said so. Numbers go to the right then.
    Unsaid,
    Left,
    Middle,
    Right,
}

/// Decided once a part of the table has left the screen, so that the rest still fits below that.
#[derive(Clone)]
struct Plan {
    widths: Vec<usize>,
    sides: Vec<Side>,
    /// An entry has several rows, so there is a line between all of them.
    is_lined: bool,
}

pub struct Table {
    /// The lines as they were written, without the one below the heads.
    lines: Vec<String>,
    /// The next line, which nobody sees before it is complete. Until then it could change what has left the screen already.
    next: Option<String>,
    sides: Vec<Side>,
    /// Every line begins with a bar.
    pub is_barred: bool,
    /// Which line comes first, and how many of its rows have left. Before the first one there is the upper edge.
    from: usize,
    gone: usize,
    plan: Option<Plan>,
    /// There was no room for columns when something of it left, so the rest gets none either.
    is_listed: bool,
}

/// Cuts a line at its bars. In mathematics and in code a bar can be one of theirs, and only the number of columns tells.
fn cells(line: &str, count: Option<usize>) -> Vec<&str> {
    let split = |is_careful: bool| {
        let (mut cells, mut start, mut is_escaped, mut inside) = (Vec::new(), 0, false, None::<char>);
        for (at, one) in line.char_indices() {
            match one {
                _ if is_escaped => is_escaped = false,
                '\\' => is_escaped = true,
                '|' if inside.is_none() => {
                    cells.push(line[start..at].trim());
                    start = at + 1;
                }
                '$' | '`' if is_careful && inside.is_none() => inside = Some(one),
                _ if Some(one) == inside => inside = None,
                _ => {}
            }
        }
        cells.push(line[start..].trim());
        if line.trim_start().starts_with('|') {
            cells.remove(0);
        }
        if line.trim_end().ends_with('|') && cells.len() > 1 && cells.last() == Some(&"") {
            cells.pop();
        }
        cells
    };
    let plain = split(false);
    if count.is_none_or(|count| plain.len() <= count) {
        return plain;
    }
    let careful = split(true);
    if careful.len() < plain.len() { careful } else { plain }
}

/// What a line below the heads says about the columns, if it is one.
fn sides(line: &str) -> Option<Vec<Side>> {
    if !line.contains('|') || !line.contains('-') {
        return None;
    }
    let side = |cell: &str| {
        let inner = cell.trim_start_matches(':').trim_end_matches(':');
        let is_one = !inner.is_empty() && inner.bytes().all(|one| one == b'-') && cell.len() <= inner.len() + 2;
        is_one.then_some(match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Side::Middle,
            (true, false) => Side::Left,
            (false, true) => Side::Right,
            (false, false) => Side::Unsaid,
        })
    };
    cells(line, None).into_iter().map(side).collect()
}

fn is_number(text: &str) -> bool {
    let text = text.trim_matches(['*', '$', '`', '%', '~', '≈', '<', '>', '≤', '≥', ' ']);
    text.contains(|one: char| one.is_ascii_digit())
        && text.chars().all(|one| one.is_ascii_digit() || ".,+-−–±/eE×^ ".contains(one))
}

/// Whoever has the least gets more, as long as it is of use and there is room. Nothing if there is not even room for these.
fn share(widths: &mut [usize], wanted: &[usize], room: usize) -> Option<()> {
    for _ in 0..room.checked_sub(widths.iter().sum())? {
        let narrow = (0..widths.len()).filter(|at| widths[*at] < wanted[*at]).min_by_key(|at| widths[*at]);
        let Some(at) = narrow else { break };
        widths[at] += 1;
    }
    Some(())
}

impl Table {
    /// A table, if these are its first two lines.
    pub fn new(heads: &str, below: &str) -> Option<Self> {
        let sides = sides(below)?;
        let is_one = heads.contains('|') && cells(heads, None).len() == sides.len();
        let is_barred = heads.trim_start().starts_with('|');
        is_one.then(|| Self {
            lines: vec![heads.to_owned()],
            next: None,
            sides,
            is_barred,
            from: 0,
            gone: 0,
            plan: None,
            is_listed: false,
        })
    }

    /// Whether this can begin another line of it.
    pub fn takes(&self, text: &str) -> bool {
        let text = text.trim_start();
        if self.is_barred { text.starts_with('|') } else { !text.is_empty() && !text.starts_with(['#', '`', '>']) }
    }

    pub fn begin(&mut self, text: &str) {
        self.next = Some(text.to_owned());
    }

    pub fn extend(&mut self, text: &str) {
        if let Some(line) = &mut self.next {
            line.push_str(text);
        }
    }

    /// The line is complete. Gives it back if it turns out to be none of a table.
    pub fn settle(&mut self) -> Option<String> {
        let line = self.next.take()?;
        if !line.contains('|') {
            return Some(line);
        }
        self.lines.push(line);
        None
    }

    /// What is still to come, for a place further down. What is there already stays where it is.
    pub fn rest(&mut self) -> Self {
        Self {
            lines: vec![self.lines[0].clone()],
            next: self.next.take(),
            sides: self.sides.clone(),
            is_barred: self.is_barred,
            from: 1,
            gone: 0,
            plan: self.plan.clone(),
            is_listed: self.is_listed,
        }
    }

    pub fn is_whole(&self) -> bool {
        self.from == 0 && self.gone == 0
    }

    pub fn length(&self) -> usize {
        self.lines.iter().map(|line| line.len() + 1).sum()
    }

    /// Nothing before this row is there any more. The others stay as they are.
    pub fn cut(&mut self, rows: &[Row], at: usize, columns: usize, look: Look) {
        let Some(row) = rows.get(at) else { return };
        let before = rows[..at].iter().rev().take_while(|one| one.start == row.start).count();
        self.gone = before + if row.start == self.from { self.gone } else { 0 };
        self.from = row.start;
        if self.plan.is_none() && !self.is_listed {
            self.plan = self.plan(columns, look);
            self.is_listed = self.plan.is_none();
        }
    }

    /// The same if the window gets another size. Then a line that was there in part comes again as a whole.
    pub fn cut_to(&mut self, line: usize) {
        (self.from, self.gone) = (line, 0);
    }

    pub fn forget_plan(&mut self) {
        (self.plan, self.gone, self.is_listed) = (None, 0, false);
    }

    fn cells(&self, line: usize, look: Look) -> Vec<String> {
        let count = self.sides.len();
        let all = cells(&self.lines[line], Some(count));
        let draw = |text: &str| {
            let mut out = String::new();
            let setting = Setting { look, is_open: false, is_first: false, is_cell: true, columns: 0 };
            let base = if line == 0 { look.ink(Ink::Bold) } else { "" };
            match look {
                Look::Plain => out.push_str(text),
                _ => markdown::inline(&mut out, text, base, setting),
            }
            out
        };
        let mut cells: Vec<String> = all.iter().take(count).map(|cell| draw(cell)).collect();
        // Whatever is too much still belongs to somebody.
        for more in all.iter().skip(count) {
            cells[count - 1] += &format!(" | {}", draw(more));
        }
        cells.resize(count, String::new());
        cells
    }

    /// How wide the columns are. Nothing if there is no room for a table.
    fn plan(&self, columns: usize, look: Look) -> Option<Plan> {
        const LEAST: usize = 12;
        let count = self.sides.len();
        let room = columns.checked_sub(3 * count + 1)?;
        let (mut wanted, mut least, mut is_all) = (vec![1; count], vec![1; count], vec![true; count]);
        let mut has_any = vec![false; count];
        for line in 0..self.lines.len() {
            for (at, cell) in self.cells(line, look).iter().enumerate() {
                let (mut widest, mut longest) = (0, 0);
                for part in cell.split('\n') {
                    widest = widest.max(plain_width(part));
                    longest = longest.max(part.split(' ').map(plain_width).max().unwrap_or(0));
                }
                wanted[at] = wanted[at].max(widest);
                least[at] = least[at].max(longest.min(LEAST)).min(wanted[at]);
            }
            if line > 0 {
                for (at, cell) in cells(&self.lines[line], Some(count)).iter().enumerate().take(count) {
                    is_all[at] &= cell.is_empty() || is_number(cell);
                    has_any[at] |= !cell.is_empty();
                }
            }
        }
        let side = |at: usize| match self.sides[at] {
            Side::Unsaid if is_all[at] && has_any[at] => Side::Right,
            side => side,
        };
        let mut widths = least;
        share(&mut widths, &wanted, room)?;
        let is_lined = widths != wanted || self.lines.iter().any(|line| line.contains("<br"));
        Some(Plan { widths, sides: (0..count).map(side).collect(), is_lined })
    }

    /// The beginning has left the screen, and something comes that needs more room than all of it did. What is still there gets
    /// that as well, so that no number breaks in two.
    fn grow(&mut self, columns: usize, look: Look) {
        let Some(plan) = &self.plan else { return };
        let mut wanted = plan.widths.clone();
        for line in self.from..self.lines.len() {
            for (width, cell) in wanted.iter_mut().zip(self.cells(line, look)) {
                *width = cell.split('\n').map(plain_width).fold(*width, usize::max);
            }
        }
        let (mut widths, room) = (plan.widths.clone(), columns.saturating_sub(3 * plan.widths.len() + 1));
        if share(&mut widths, &wanted, room).is_none() || widths == plan.widths {
            return;
        }
        // Of an entry that has left in part the same rows have to be there still.
        let rows = |widths: &[usize]| self.entry(self.from, widths, look).iter().map(Vec::len).max();
        if self.gone == 0 || rows(&widths) == rows(&plan.widths) {
            self.plan = Some(Plan { widths, ..plan.clone() });
        }
    }

    pub fn lay(&mut self, columns: usize, look: Look) -> Vec<Row> {
        if self.from > 0 && self.lines.len() == 1 {
            // Nothing of this has come so far.
            return vec![Row { start: 1, ..Row::default() }];
        }
        self.grow(columns, look);
        let plan = match &self.plan {
            Some(plan) => Some(plan.clone()),
            None if self.is_listed => None,
            None => self.plan(columns, look),
        };
        let mut rows = match plan {
            Some(plan) => self.drawn(&plan, look),
            None => self.listed(columns, look),
        };
        rows.drain(..self.gone.min(rows.len() - 1));
        rows
    }

    /// The rows of every entry in this line.
    fn entry(&self, line: usize, widths: &[usize], look: Look) -> Vec<Vec<Shown>> {
        let rows = |(cell, width): (&String, &usize)| cell.split('\n').flat_map(|part| broken(part, *width)).collect();
        self.cells(line, look).iter().zip(widths).map(rows).collect()
    }

    fn drawn(&self, plan: &Plan, look: Look) -> Vec<Row> {
        let is_plain = look == Look::Plain;
        let quiet = |text: &str| look.dim(text);
        let bar = quiet(if is_plain { "|" } else { "│" });
        let mut rows = Vec::new();
        let width = plan.widths.iter().sum::<usize>() + 3 * plan.widths.len() + 1;
        let edge = |[left, middle, right, line]: [&str; 4], start: usize| {
            let parts: Vec<_> = plan.widths.iter().map(|width| line.repeat(width + 2)).collect();
            let text = quiet(&format!("{left}{}{right}", parts.join(middle)));
            Row { shown: Shown { text, width, ..Shown::default() }, start, style: String::new() }
        };
        let of = |marks: [&'static str; 4]| if is_plain { ["+", "+", "+", marks[3]] } else { marks };
        if self.from == 0 {
            rows.push(edge(of(["┌", "┬", "┐", if is_plain { "-" } else { "─" }]), 0));
        }
        for line in self.from..self.lines.len() {
            if line > 1 && plan.is_lined {
                rows.push(edge(of(["├", "┼", "┤", if is_plain { "-" } else { "─" }]), line));
            }
            let cells = self.entry(line, &plan.widths, look);
            for at in 0..cells.iter().map(Vec::len).max().unwrap_or(1) {
                let mut text = bar.clone();
                for ((cell, width), side) in cells.iter().zip(&plan.widths).zip(&plan.sides) {
                    let (shown, used) = cell.get(at).map_or(("", 0), |shown| (&*shown.text, shown.width));
                    let left = width.saturating_sub(used);
                    let before = match side {
                        Side::Right => left,
                        Side::Middle => left / 2,
                        _ => 0,
                    };
                    text += &format!(" {}{shown}{} {bar}", " ".repeat(before), " ".repeat(left - before));
                }
                rows.push(Row { shown: Shown { text, width, ..Shown::default() }, start: line, style: String::new() });
            }
            if line == 0 {
                rows.push(edge(of(["╞", "╪", "╡", if is_plain { "=" } else { "═" }]), 0));
            }
        }
        rows.push(edge(of(["└", "┴", "┘", if is_plain { "-" } else { "─" }]), self.lines.len()));
        rows
    }

    /// What there is room for in a very narrow window: each line by itself, with the heads in front of its entries.
    fn listed(&self, columns: usize, look: Look) -> Vec<Row> {
        let heads = self.cells(0, look);
        let mut rows = Vec::new();
        let mut add = |text: &str, start: usize| {
            for part in text.split('\n') {
                let shown = broken(part, columns);
                rows.extend(shown.into_iter().map(|shown| Row { shown, start, style: String::new() }));
            }
        };
        if self.lines.len() == 1 {
            add(&heads.join(", "), 0);
        }
        for line in self.from.max(1)..self.lines.len() {
            add(&look.dim(&(if look == Look::Plain { "-" } else { "─" }).repeat(columns.min(20))), line);
            for (head, cell) in heads.iter().zip(self.cells(line, look)) {
                add(&if head.is_empty() { cell } else { format!("{head}: {cell}") }, line);
            }
        }
        add("", self.lines.len());
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(source: &str) -> Table {
        let mut lines = source.lines();
        let mut table = Table::new(lines.next().unwrap(), lines.next().unwrap()).unwrap();
        for line in lines {
            table.begin(line);
            assert_eq!(table.settle(), None);
        }
        table
    }

    fn rows(source: &str, columns: usize, look: Look) -> Vec<String> {
        let bare = |text: &str| {
            let mut parts = text.split('\x1b');
            let first = parts.next().unwrap_or_default().to_owned();
            first + &parts.map(|part| part.split_once('m').unwrap().1).collect::<String>()
        };
        let rows = table(source).lay(columns, look);
        for row in &rows {
            assert_eq!(plain_width(&row.shown.text), row.shown.width, "{}", row.shown.text);
            assert!(row.shown.width <= columns);
        }
        rows.iter().map(|row| bare(&row.shown.text)).collect()
    }

    const SUMS: &str = "| n | **size** | note |\n|---|---:|:-:|\n| 3 | 2 | `a|b` ok |\n| 12 | 1,024 | 研究 |";

    #[test]
    fn a_table_has_columns() {
        let expected = [
            "┌────┬───────┬────────┐",
            "│  n │  size │  note  │",
            "╞════╪═══════╪════════╡",
            "│  3 │     2 │ a|b ok │",
            "│ 12 │ 1,024 │  研究  │",
            "└────┴───────┴────────┘",
        ];
        assert_eq!(rows(SUMS, 60, Look::Dark), expected);
        let plain = rows(SUMS, 60, Look::Plain);
        assert_eq!(
            plain[..4],
            [
                "+----+----------+----------+",
                "|  n | **size** |   note   |",
                "+====+==========+==========+",
                "|  3 |        2 | `a|b` ok |"
            ]
        );
    }

    #[test]
    fn long_entries_break_and_lose_nothing() {
        let source = "| Case | What is known |\n|---|---|\n| one | every sum-free subset of a group of even order has at most half of it |\n| two | open |";
        let drawn = rows(source, 40, Look::Dark);
        assert_eq!(drawn[3], "│ one  │ every sum-free subset of a    │");
        assert!(drawn.contains(&"├──────┼───────────────────────────────┤".to_owned()), "{drawn:#?}");
        let wide = "| a | b | c | d | e |\n|---|---|---|---|---|\n| first one | second one | third one | fourth one | fifth one |";
        let listed = rows(wide, 24, Look::Dark);
        assert_eq!(listed[1..4], ["a: first one", "b: second one", "c: third one"]);
        for columns in 20..100 {
            let all = rows(source, columns, Look::Dark).concat();
            for word in ["sum-free", "subset", "half", "two", "open"] {
                assert!(all.contains(word), "{columns}: {word} {all}");
            }
        }
    }

    #[test]
    fn only_a_table_is_one() {
        assert!(Table::new("|x| + |y|", "= 3").is_none());
        assert!(Table::new("| a | b |", "|---|").is_none());
        assert!(Table::new("a", "---").is_none());
        assert!(Table::new("a | b", "--- | ---").is_some());
        assert_eq!(cells("| $|x|$ | 2 |", Some(2)), ["$|x|$", "2"]);
        assert_eq!(rows("| a |\n|---|\n| 1 | 2 | 3 |", 40, Look::Dark)[3], "│ 1 | 2 | 3 │");
    }

    #[test]
    fn a_norm_stays_a_norm() {
        let source = "| a | b |\n|---|---|\n| $\\|A\\|_2$ | `x\\|y<br>z` |\n| P(A\\|B) | **one <br>two** |";
        let drawn = rows(source, 60, Look::Dark);
        assert!(drawn[3].starts_with(r"│ $\|A\|_2$ │ x\|y<br>z │"), "{drawn:#?}");
        assert!(drawn[5].starts_with("│ P(A|B)    │ one"), "{drawn:#?}");
        assert!(drawn[6].starts_with("│           │ two"), "{drawn:#?}");
    }
}
