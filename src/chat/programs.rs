//! Programs of the model: what it may run by itself, the decision about one, and what the last one has done.

use super::{Chat, Leave, Transcript};
use crate::compute::{self, Compute, DOWNLOAD, Kit, MEMORY, Step, Waiting};
use crate::connect::Connection;
use crate::engine::Mode;
use crate::live::Phase;
use crate::settings::{self, PERMISSIONS, permission_word};
use crate::workspace::Permission;

/// What to say if there is nothing that could run a program.
const NONE: &str = "This Lemma came without the parts that run programs, so a model can do nothing by itself here.";

/// Whether the model of this connection can ask for a program. One that its provider keeps at a question cannot wait for it.
pub(super) fn computes(connection: &Connection, mode: Mode) -> bool {
    connection.traits.tools && mode != Mode::Native
}

/// What counts from now on, for people.
pub(super) fn allowed(permission: Permission) -> &'static str {
    match permission {
        Permission::Auto => {
            "Auto: the model runs programs when it needs them. They are isolated from the network and from your files. \
                Lemma gets widely used packages for them from pypi.org, and asks you before it looks for any other one."
        }
        Permission::Ask => "Ask: you see each program before it runs, and nothing runs without your yes.",
        Permission::ReadOnly => "Read-only: the model runs nothing.",
    }
}

pub(super) fn named(word: &str) -> Option<Permission> {
    PERMISSIONS.iter().find(|(known, _)| *known == word).map(|(_, permission)| *permission)
}

impl Chat {
    /// Everything that the model can ask for here.
    pub(super) fn kit<'a>(&'a self, connection: &'a Connection, mode: Mode) -> Kit<'a> {
        let compute = self.compute.as_deref().filter(|_| computes(connection, mode));
        Kit { own: connection.checker.map(|own| own as _), compute }
    }

    /// `/permissions`
    pub(super) fn set_permission(&mut self, words: &str) -> Result<(), Leave> {
        let Some(compute) = self.compute.clone() else {
            self.note(NONE);
            return Ok(());
        };
        let permission = match (words, named(words)) {
            ("", _) => match self.in_panel(|chat| chat.choose_permission(&compute))? {
                Some(permission) => permission,
                None => return Ok(()),
            },
            (_, Some(permission)) => permission,
            _ => {
                self.note("Type /permissions auto, /permissions ask or /permissions read-only.");
                return Ok(());
            }
        };
        self.allow_programs(&compute, permission);
        self.note(&self.permission_status().unwrap_or_default());
        Ok(())
    }

    fn choose_permission(&mut self, compute: &Compute) -> Result<Option<Permission>, Leave> {
        let title = "What may the model do by itself?\n\nIt can write Python programs to work something out. They run on this \
            computer, without network, in a folder of their own, and they see none of your files. If they need public \
            packages such as NumPy, Lemma downloads those from pypi.org. In any case it asks before it looks for one that few \
            people use.";
        let names =
            ["Auto · run programs when they help", "Ask · show you each program first", "Read-only · run nothing"];
        let current = PERMISSIONS.iter().position(|(_, one)| *one == compute.permission()).unwrap_or(2);
        let chosen = self.choose(title, &names.map(str::to_owned), current, super::setup::BACK)?;
        Ok(chosen.map(|index| PERMISSIONS[index].1))
    }

    /// From here on this counts, also for what is running or waits.
    fn allow_programs(&self, compute: &Compute, permission: Permission) {
        compute.allow(permission);
        let word = permission_word(permission).to_owned();
        let saved = self
            .services
            .as_ref()
            .map(|services| settings::update(&services.home, |all| all.permission = Some(word)).is_ok());
        if saved == Some(false) {
            self.note("This could not be saved, so it counts for this window only.");
        }
    }

    /// What the line about the state says. Whoever has changed nothing does not have to read about it.
    pub(super) fn permission_state(&self) -> Option<&'static str> {
        match self.compute.as_ref()?.permission() {
            Permission::Auto => None,
            Permission::Ask => Some("Ask before programs"),
            Permission::ReadOnly => Some("Read-only"),
        }
    }

    pub(super) fn permission_status(&self) -> Option<String> {
        let compute = self.compute.as_ref()?;
        let trouble = compute.trouble().map(|code| {
            let why = compute::unavailable(code).trim_start_matches("Not run. ");
            format!(" No program can run right now. {why}")
        });
        Some(format!("{}{}", allowed(compute.permission()), trouble.unwrap_or_default()))
    }

    /// Shows a program and asks whether it may run. Returns whether there was an answer.
    pub(super) fn ask_about(&mut self, waiting: Waiting) -> Result<bool, Leave> {
        let Some(compute) = self.compute.clone() else { return Ok(false) };
        // All of it, above the question. Nobody should agree to what they could not read.
        self.paper.aside("\n");
        self.note("The model wants to run this Python program:");
        self.paper.aside("\n");
        self.paper.code(&waiting.code);
        self.paper.aside("\n");
        let names = waiting.packages.join(", ");
        let packages = match (waiting.packages.is_empty(), waiting.downloads) {
            (true, _) => String::new(),
            (_, false) => format!(
                " It uses {names} from PyPI, which is on this computer already. Lemma only downloads it again if somebody has \
                    changed it here."
            ),
            _ => format!(
                " It uses {names} from PyPI, and not all of that is on this computer. If you say yes, Lemma downloads what is \
                    missing from pypi.org first, at most {} MB. Packages run in the same isolation.",
                DOWNLOAD >> 20
            ),
        };
        let packages = match &*waiting.unfamiliar {
            [] => packages,
            names => format!(
                "{packages}\n\nFew people use {}. Looking for that tells pypi.org the name, and the model has chosen it. Say yes only \
                    if the name gives away nothing private.",
                names.join(", ")
            ),
        };
        let title = format!(
            "Run this program?\n\nIt has {} lines, shown above. It gets up to {} seconds and {} GiB of memory. It has no \
                network, it sees none of your files, and it can only write to a folder of its own for this question.{packages}",
            waiting.code.lines().count(),
            waiting.seconds,
            MEMORY >> 30,
        );
        // Enter alone changes nothing on this computer, because it can have been meant for something else.
        let names = ["Do not run it · the model goes on without it", "Run it · this time only"].map(str::to_owned);
        self.keyboard.call_back();
        let chosen = self.in_panel(|chat| chat.choose(&title, &names, 0, super::setup::BACK))?;
        if let Some(index) = chosen {
            compute.decide(waiting, index == 1);
        }
        Ok(chosen.is_some())
    }

    /// `/python`
    pub(super) fn show_program(&self) {
        let Some(shown) = self.compute.as_ref().and_then(|compute| compute.last()) else {
            return self.note("No program has run in this window yet.");
        };
        self.note(&shown.words);
        self.paper.aside("\n");
        self.paper.code(&shown.code);
        self.paper.aside("\n");
        self.note(if shown.printed.trim().is_empty() { "It has printed nothing." } else { "It has printed:" });
        self.paper.aside("\n");
        self.paper.code(&shown.printed);
    }
}

/// Writes out what a terminal shows as nothing at all, so that a program is what it looks like.
pub(super) fn visible(text: &str) -> String {
    let is_unseen = |character: char| {
        matches!(character, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    };
    let mut shown = String::new();
    for character in text.chars() {
        match is_unseen(character) {
            true => shown.extend(character.escape_unicode()),
            false => shown.push(character),
        }
    }
    shown
}

impl Transcript {
    /// Says that a program of the model is running now, or what has to happen before that.
    pub(super) fn compute(&mut self, step: &Step) {
        self.end_line();
        let Some(live) = self.paper.live else {
            return step.words().iter().for_each(|words| self.paper.note(words));
        };
        live.set_phase(match step {
            Step::Choosing => Phase::Choosing,
            Step::Getting { name, version, done, all } => {
                let all = all.map(|all| all.div_ceil(1_000_000));
                Phase::Getting(format!("{name} {version}"), done / 1_000_000, all)
            }
            Step::Unpacking => Phase::Unpacking,
            Step::Running => Phase::Computing,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_a_program_is_invisible() {
        assert_eq!(visible("x = 'ℚ ∂'\n\ty\n"), "x = 'ℚ ∂'\n\ty\n");
        let hidden = "a\u{200b}b\u{feff}c\u{3164}d\u{e0041}e\u{202e}f";
        assert_eq!(visible(hidden), r"a\u{200b}b\u{feff}c\u{3164}d\u{e0041}e\u{202e}f");
    }
}
