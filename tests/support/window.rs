//! The conversation in a terminal that can show more than lines, as somebody sees it who sits in front of it.

use std::time::Duration;

use super::terminal::{Terminal, key};

/// A person in front of the whole window.
pub struct Window {
    pub terminal: Terminal,
}

pub fn enter() -> String {
    key(13, '\r', false)
}

pub fn send_now() -> String {
    key(13, '\n', true)
}

pub fn escape() -> String {
    key(27, '\x1b', false)
}

pub const UP: &str = "\x1b[A";
pub const DOWN: &str = "\x1b[B";
pub const DELETE: &str = "\x1b[3~";

impl Window {
    pub fn over(terminal: Terminal) -> Self {
        Self { terminal }
    }

    /// The place to write, between its two lines, and the row where it begins.
    pub fn place(&self) -> Option<(usize, Vec<String>)> {
        let rows = self.terminal.rows();
        let is_rule = |row: &String| row.starts_with("────") || row.starts_with("----");
        let end = rows.iter().rposition(is_rule)?;
        let start = rows[..end].iter().rposition(is_rule)? + 1;
        Some((start, rows[start..end].iter().map(|row| row.trim_end().to_owned()).collect()))
    }

    pub fn written(&self) -> String {
        let (_, rows) = self.place().unwrap();
        rows.iter().map(|row| row.chars().skip(2).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    /// What is above the place to write.
    pub fn above(&self) -> String {
        let (start, _) = self.place().unwrap();
        self.terminal.rows()[..start - 1].iter().map(|row| row.trim_end()).collect::<Vec<_>>().join("\n")
    }

    pub fn below(&self) -> String {
        let (start, rows) = self.place().unwrap();
        self.terminal.rows()[start + rows.len() + 1..].join("\n")
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, condition: impl Fn(&Self) -> bool) {
        // A file that is in use is waited for, and sometimes more than once.
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            if condition(self) {
                return;
            }
            self.terminal.listen(Duration::from_millis(10));
            if let Some(gone) = self.terminal.gone().filter(|_| !condition(self)) {
                panic!("waiting for {what}: {gone}\n{}", self.terminal.rows().join("\n"));
            }
        }
        panic!("waiting for {what}:\n{}", self.terminal.rows().join("\n"));
    }

    #[track_caller]
    pub fn shows(&mut self, text: &str) {
        self.until(text, |window| window.terminal.text().contains(text));
    }

    /// Types like a person, who needs longer than a paste between the text and the key after it.
    #[track_caller]
    pub fn write(&mut self, text: &str) {
        self.terminal.press(text);
        self.until(text, |window| window.place().is_some() && window.written().ends_with(text.trim_end()));
        self.terminal.listen(Duration::from_millis(50));
    }

    #[track_caller]
    pub fn send(&mut self, text: &str) {
        self.write(text);
        self.terminal.press(&enter());
        self.until("an empty place", |window| {
            window.place().is_some_and(|(_, rows)| rows == ["›"] || rows == [">"] || rows[0].contains("Try"))
        });
    }

    pub fn leave(mut self) {
        self.write("/quit");
        self.terminal.press(&enter());
        assert_eq!(self.terminal.exit(), 0);
    }

    pub fn interrupt(&mut self) {
        self.terminal.interrupt();
        self.terminal.listen(Duration::from_millis(100));
    }

    /// What replaces the place to write while somebody chooses something.
    pub fn panel(&self) -> Option<String> {
        let rows = self.terminal.rows();
        let start = rows.iter().rposition(|row| row.starts_with("────"))?;
        let is_place = rows[start + 1..].iter().all(|row| !row.contains("Esc") || row.contains("Del remove"));
        let rows: Vec<_> = rows[start + 1..].iter().map(|row| row.trim_end()).collect();
        (!is_place).then(|| rows.join("\n"))
    }

    #[track_caller]
    pub fn asks(&mut self, text: &str) -> String {
        self.until(text, |window| window.panel().is_some_and(|panel| panel.contains(text)));
        self.terminal.listen(Duration::from_millis(50));
        self.panel().unwrap()
    }

    /// Presses Enter where that is an answer.
    pub fn agree(&mut self) {
        self.terminal.listen(Duration::from_millis(50));
        self.terminal.press(&enter());
    }
}
