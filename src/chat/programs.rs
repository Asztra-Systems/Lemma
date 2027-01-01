//! Programs of the model: what it may run by itself, the decision about one, and what the last one has done.

use super::{Chat, Command, Leave, Transcript};
use crate::compute::{self, Compute, Kit, Step, Waiting};
#[cfg(windows)]
use crate::compute::{
    Halt,
    evidence::{Archive, Which},
};
use crate::connect::Connection;
use crate::engine::Mode;
use crate::live::Phase;
#[cfg(windows)]
use crate::records;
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
                Lemma gets what they need without asking: widely used packages from pypi.org, and for C++ a compiler from \
                github.com or repo.msys2.org and libraries from repo.msys2.org. It asks you before it looks for any other package or for source code."
        }
        Permission::Ask => {
            "Ask: you see each program before it runs, and nothing runs without your yes. Only Lemma's own checkers and its \
                solver do. They read data and nothing else."
        }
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
        let title = "What may the model do by itself?\n\nIt can write programs in Python and C++ to work something out. They run on \
            this computer, without network, in a folder of their own, and they see none of your files. Lemma downloads what they \
            need: public packages such as NumPy from pypi.org, and for C++ a compiler of 70 to 110 MB from github.com or \
            repo.msys2.org and libraries such as GMP from repo.msys2.org. In any case it asks before it looks for a package that few \
            people use, or for source code at github.com.";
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

    /// `/lean`
    pub(super) fn set_lean(&self, words: &str) {
        let Some(compute) = &self.compute else { return self.note(NONE) };
        if !["", "on", "off"].contains(&words) {
            return self.note("Type /lean on or /lean off. /lean alone shows what there is.");
        }
        if !words.is_empty() {
            compute.use_lean(words == "on");
            let save = |home| settings::update(home, |all| all.lean = Some(words.to_owned())).is_ok();
            if self.services.as_ref().is_some_and(|services| !save(&services.home)) {
                self.note("This could not be saved, so it counts for this window only.");
            }
        }
        let is_on = match (compute.wants_lean(), compute.has_lean()) {
            (true, true) if compute.permission() == Permission::ReadOnly => {
                "Lean is on, but the model may run nothing, and that includes proofs. /permissions changes that."
            }
            (true, true) => {
                "Lean is on. The model can have proofs checked with it on this computer. Each request says so in about 2 KB."
            }
            (true, false) => "Lean is on, but it is not on this computer, so the model hears nothing of it.",
            (false, _) => "Lean is off, and the model hears nothing of it.",
        };
        self.note(&format!("{is_on}\n{}", compute.about_lean()));
    }

    /// Whoever has not switched it on does not have to read about it.
    pub(super) fn lean_state(&self) -> Option<&'static str> {
        let compute = self.compute.as_ref()?;
        (compute.wants_lean() && compute.has_lean() && compute.permission() != Permission::ReadOnly)
            .then_some("Lean on")
    }

    /// Shows a program and asks whether it may run. Returns whether there was an answer.
    pub(super) fn ask_about(&mut self, waiting: Waiting) -> Result<bool, Leave> {
        let Some(compute) = self.compute.clone() else { return Ok(false) };
        // All of it, above the question. Nobody should agree to what they could not read.
        self.paper.aside("\n");
        self.note(&match waiting.is_own {
            true => format!(
                "The model wants {} to search for a solution. What it says about the formula, and the formula:",
                waiting.language
            ),
            false => format!("The model wants to run this {} program:", waiting.language),
        });
        self.paper.aside("\n");
        self.paper.code(&waiting.code);
        self.paper.aside("\n");
        let sees = if waiting.has_inputs {
            "of your files it sees only what is named below"
        } else {
            "it sees none of your files"
        };
        let lines = crate::screen::count(waiting.code.lines().count() as i64, "line");
        let what = match waiting.is_own {
            true => {
                format!("Run this search?\n\n{} came with Lemma and sees nothing but the formula.", waiting.language)
            }
            false => format!("Run this program?\n\nIt has {lines}, shown above."),
        };
        let where_to = match waiting.is_own {
            true => "network.".into(),
            false => format!("network, {sees}, and it can only write to a folder of its own for this question."),
        };
        let title = format!(
            "{what} It gets up to {} seconds and {} GiB of memory. It has no {where_to}{}",
            waiting.seconds,
            waiting.memory >> 30,
            waiting.notes.iter().map(|note| format!("\n\n{note}")).collect::<String>(),
        );
        // Enter alone changes nothing on this computer, because it can have been meant for something else.
        let names = ["Do not run it · the model goes on without it", "Run it · this time only"].map(str::to_owned);
        self.keyboard.call_back();
        let chosen = self.in_panel(|chat| {
            if let Some(live) = chat.paper.live {
                live.uncover();
            }
            chat.choose(&title, &names, 0, super::setup::BACK)
        })?;
        if let Some(index) = chosen {
            compute.decide(waiting, index == 1);
        }
        Ok(chosen.is_some())
    }

    #[cfg(not(windows))]
    pub(super) fn has_records(&self) -> bool {
        false
    }

    /// Whether anything was ever kept or checked here. Whoever has never had anything does not have to read about it.
    #[cfg(windows)]
    pub(super) fn has_records(&self) -> bool {
        self.open.is_some() && Archive::exists(&self.home).unwrap_or(true)
    }

    #[cfg(not(windows))]
    pub(super) fn show_records(&self, _: Command, _: &str) {
        self.note(NONE);
    }

    /// `/artifacts`, `/evidence` and `/verify`
    #[cfg(windows)]
    pub(super) fn show_records(&self, command: Command, words: &str) {
        let conversation = self.open.as_ref().map(|open| open.saved().id.clone());
        let done = match (command, words, &conversation) {
            (Command::Verify, "", _) => {
                return self.note("Type /verify and the ID of a check or a file. /artifacts and /evidence show them.");
            }
            (Command::Verify, id, _) => {
                let install = self.services.as_ref().and_then(|services| services.compute.as_ref());
                self.note("Checking. Ctrl+C ends this.");
                self.keyboard.attend(|cancel| {
                    records::check_again(install, &self.home, id, conversation.as_deref(), &Halt::with(cancel), &|_| {})
                })
            }
            (Command::Artifacts, "", None) | (Command::Evidence, _, None) => {
                return self
                    .note("Nothing is kept in this conversation. `lemma artifacts` lists everything that there is.");
            }
            (Command::Artifacts, "", Some(id)) => records::list(&self.home, Which::Conversation(id), false),
            (Command::Evidence, _, Some(id)) => records::checks(&self.home, id),
            (_, id, _) => records::show(&self.home, id),
        };
        match done {
            Ok(said) => {
                self.paper.aside("\n");
                said.lines.iter().for_each(|line| if said.is_good() { self.paper.say(line) } else { self.note(line) });
            }
            Err(trouble) if trouble.code == "stopped" => self.note("Stopped."),
            Err(trouble) => {
                let why = compute::unavailable(trouble.code).trim_start_matches("Not run. ");
                self.note(format!("{why} {}", trouble.more).trim_end());
            }
        }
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

impl Transcript {
    /// Says that a program of the model is running now, or what has to happen before that.
    pub(super) fn compute(&mut self, step: &Step) {
        self.end_line();
        let Some(live) = self.paper.live else {
            return step.words().iter().for_each(|words| self.paper.note(words));
        };
        live.set_phase(match step {
            Step::Choosing(_) => Phase::Choosing,
            Step::Getting { name, done, all, .. } => {
                Phase::Getting(name.clone(), done / 1_000_000, all.map(|all| all.div_ceil(1_000_000)))
            }
            Step::Unpacking => Phase::Unpacking,
            Step::Building { name, done, all } => Phase::Building(name.clone(), *done, *all),
            Step::Compiling(language) => Phase::Compiling(language),
            Step::Running(language) => Phase::Computing(language),
            Step::Checking => Phase::Checking,
        });
    }
}
