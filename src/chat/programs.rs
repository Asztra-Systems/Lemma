//! Programs of the model: what it may run by itself, the decision about one, and what the last one has done.

use super::{Chat, Command, Leave, Transcript};
use crate::compute::{self, Ceiling, Compute, Kit, MEMORIES, Step, TIMES, Waiting};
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
use crate::screen;
use crate::settings::{self, PERMISSIONS, permission_word};
use crate::workspace::Permission;

/// What to say if there is nothing that could run a program.
const NONE: &str = "This Lemma came without the parts that run programs, so a model can do nothing by itself here.";

/// Whether the model of this connection can ask for a program. One that its provider keeps at a question cannot wait for it.
pub(super) fn computes(connection: &Connection, mode: Mode) -> bool {
    connection.traits.tools && mode != Mode::Native
}

/// What counts from now on, for people.
pub(super) fn allowed(permission: Permission, has_folder: bool) -> String {
    let files = match (has_folder, permission) {
        (false, _) => "",
        (_, Permission::Auto) => {
            " In this folder it writes and changes files by itself, and programs from there get copies of what they need. It asks \
                before it deletes anything."
        }
        (_, Permission::Ask) => " In this folder it reads by itself, and you see each change before it happens.",
        (_, Permission::ReadOnly) => " In this folder it can read and changes nothing.",
    };
    let programs = match permission {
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
    };
    format!("{programs}{files}")
}

/// How to say what a program can have.
pub(super) const HOW_MUCH: &str = "Type a time from 1m to 24h, 1gb, 2gb, 4gb or 8gb of memory, or auto, such as /compute 30m 4gb. \
    /compute default brings everything back.";

/// What these words make of it. Nothing if they have a mistake, or name more memory than this computer has.
pub(super) fn ceiling(compute: &Compute, words: &str) -> Option<Ceiling> {
    compute.ceiling().changed(words).filter(|ceiling| ceiling.memory_gb.is_none_or(|gb| compute.has_memory(gb)))
}

/// The most that one program can have, for people.
pub(super) fn most(ceiling: Ceiling) -> String {
    let memory = match ceiling.memory_gb {
        Some(gb) => format!("{gb} GiB of memory"),
        None => "the usual memory, which is 1 GiB in Python and up to 4 GiB in C++".into(),
    };
    let time = screen::time_of(ceiling.seconds);
    format!(
        "One program of the model may run for up to {time} and have {memory}. It never gets more time than its question."
    )
}

pub(super) fn named(word: &str) -> Option<Permission> {
    PERMISSIONS.iter().find(|(known, _)| *known == word).map(|(_, permission)| *permission)
}

impl Chat {
    /// Everything that the model can ask for here.
    pub(super) fn kit<'a>(&'a self, connection: &'a Connection, mode: Mode) -> Kit<'a> {
        let compute = self.compute.as_deref().filter(|_| computes(connection, mode));
        Kit { own: connection.checker.map(|own| own as _), compute, team: None, files: None, asks: None }
    }

    /// `/permissions`
    pub(super) fn set_permission(&mut self, words: &str) -> Result<(), Leave> {
        if !self.may_ask() {
            self.note(NONE);
            return Ok(());
        }
        let permission = match (words, named(words)) {
            ("", _) => match self.in_panel(Self::choose_permission)? {
                Some(permission) => permission,
                None => return Ok(()),
            },
            (_, Some(permission)) => permission,
            _ => {
                self.note("Type /permissions auto, /permissions ask or /permissions read-only.");
                return Ok(());
            }
        };
        self.allow_all(permission);
        self.note(&self.permission_status().unwrap_or_default());
        Ok(())
    }

    /// Whether there is anything here that the model could do by itself.
    pub(super) fn may_ask(&self) -> bool {
        self.compute.is_some() || self.folder().is_some()
    }

    fn choose_permission(&mut self) -> Result<Option<Permission>, Leave> {
        let has_folder = self.folder().is_some();
        let title = "What may the model do by itself?\n\nIt can write programs in Python and C++ to work something out. They run on \
            this computer, without network, in a folder of their own, and they see none of your files. Lemma downloads what they \
            need: public packages such as NumPy from pypi.org, and for C++ a compiler of 70 to 110 MB from github.com or \
            repo.msys2.org and libraries such as GMP from repo.msys2.org. In any case it asks before it looks for a package that few \
            people use, or for source code at github.com.";
        let title = match has_folder {
            true => {
                title.replace(
                    "and they see none of your files.",
                    "and of your files they see only copies of those that they need from this folder.",
                ) + " In this folder it can also write and change files, and it always asks before it deletes one."
            }
            false => title.to_owned(),
        };
        let names = match has_folder {
            true => [
                "Auto · run programs and change files when that helps",
                "Ask · show you each program and each change first",
                "Read-only · run and change nothing",
            ],
            false => {
                ["Auto · run programs when they help", "Ask · show you each program first", "Read-only · run nothing"]
            }
        };
        let current = PERMISSIONS.iter().position(|(_, one)| *one == self.permission).unwrap_or(2);
        let chosen = self.choose(&title, &names.map(str::to_owned), current, super::setup::BACK)?;
        Ok(chosen.map(|index| PERMISSIONS[index].1))
    }

    /// From here on this counts, also for what is running or waits.
    fn allow_all(&mut self, permission: Permission) {
        self.permission = permission;
        self.compute.iter().for_each(|compute| compute.allow(permission));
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
        self.may_ask().then_some(())?;
        match self.permission {
            Permission::Auto => None,
            Permission::Ask if self.folder().is_some() => Some("Ask before programs and changes"),
            Permission::Ask => Some("Ask before programs"),
            Permission::ReadOnly => Some("Read-only"),
        }
    }

    pub(super) fn permission_status(&self) -> Option<String> {
        self.may_ask().then_some(())?;
        let trouble = self.compute.as_ref().and_then(|compute| compute.trouble()).map(|code| {
            let why = compute::unavailable(code).trim_start_matches("Not run. ");
            format!(" No program can run right now. {why}")
        });
        Some(format!("{}{}", allowed(self.permission, self.folder().is_some()), trouble.unwrap_or_default()))
    }

    /// `/compute`
    pub(super) fn set_compute(&mut self, words: &str) -> Result<(), Leave> {
        let Some(compute) = self.compute.clone() else {
            self.note(NONE);
            return Ok(());
        };
        let chosen = match words {
            "" if self.paper.live.is_none() => {
                self.note(&format!("{}\n{HOW_MUCH}", most(compute.ceiling())));
                return Ok(());
            }
            "" => match self.in_panel(|chat| chat.choose_ceiling(&compute))? {
                Some(ceiling) => ceiling,
                None => return Ok(()),
            },
            words => match ceiling(&compute, words) {
                Some(ceiling) => ceiling,
                None => {
                    self.note(HOW_MUCH);
                    return Ok(());
                }
            },
        };
        compute.set_ceiling(chosen);
        let save = |home| settings::update(home, |all| all.compute = Some(chosen)).is_ok();
        if self.services.as_ref().is_some_and(|services| !save(&services.home)) {
            self.note("This could not be saved, so it counts for this window only.");
        }
        self.note(&most(chosen));
        Ok(())
    }

    /// Goes back to the first page after each choice, so that both can be changed at once. Returns nothing if nothing was.
    fn choose_ceiling(&mut self, compute: &Compute) -> Result<Option<Ceiling>, Leave> {
        let before = compute.ceiling();
        let mut now = before;
        loop {
            let memory = now.memory_gb.map_or("automatic".into(), |gb| format!("{gb} GiB"));
            let names = [
                "Done".to_owned(),
                format!("Time · {}", screen::time_of(now.seconds)),
                format!("Memory · {memory}"),
                "Restore the defaults · 5 minutes, automatic".to_owned(),
            ];
            let title = "How much may one program of the model have?\n\nThis is the most that it can ask for, in Python and in C++. It \
                never gets more time than its question. Compilers, the solver and Lean have limits of their own.";
            match self.choose(title, &names, 0, super::setup::BACK)? {
                Some(1) => now.seconds = self.choose_time(now)?.unwrap_or(now.seconds),
                Some(2) => now.memory_gb = self.choose_memory(compute, now)?.unwrap_or(now.memory_gb),
                Some(3) => now = Ceiling::default(),
                // Nothing that was chosen is lost on the way back.
                _ => return Ok((now != before).then_some(now)),
            }
        }
    }

    fn choose_time(&mut self, now: Ceiling) -> Result<Option<u64>, Leave> {
        let title = "How long may one program run?\n\nA long one keeps this computer busy and loses what it has not printed if it is \
            ended. Windows must not go to sleep while it runs.";
        let current = TIMES.iter().position(|time| *time == now.seconds).unwrap_or(TIMES.len());
        let own = match current == TIMES.len() {
            true => format!("Another time · {}", screen::time_of(now.seconds)),
            false => "Another time · up to 24 hours".into(),
        };
        let names: Vec<_> = TIMES.iter().map(|time| screen::time_of(*time)).chain([own]).collect();
        let Some(index) = self.choose(title, &names, current, super::setup::BACK)? else { return Ok(None) };
        if let Some(time) = TIMES.get(index) {
            return Ok(Some(*time));
        }
        self.ask_for_time(now)
    }

    fn choose_memory(&mut self, compute: &Compute, now: Ceiling) -> Result<Option<Option<u64>>, Leave> {
        let title = "How much memory may one program have?\n\nNothing is set aside for it. A program that wants more than this gets an \
            error.";
        let all: Vec<_> = MEMORIES.into_iter().filter(|gb| compute.has_memory(*gb)).collect();
        let names = ["Automatic · 1 GiB in Python, up to 4 GiB in C++".to_owned()].into_iter();
        let names: Vec<_> = names.chain(all.iter().map(|gb| format!("{gb} GiB"))).collect();
        let current = now.memory_gb.and_then(|gb| all.iter().position(|one| *one == gb)).map_or(0, |at| at + 1);
        let chosen = self.choose(title, &names, current, super::setup::BACK)?;
        Ok(chosen.map(|index| index.checked_sub(1).map(|index| all[index])))
    }

    /// What the line about the state says. Whoever has changed nothing does not have to read about it.
    pub(super) fn ceiling_state(&self) -> Option<String> {
        let ceiling = self.compute.as_ref()?.ceiling();
        let memory = ceiling.memory_gb.map(|gb| format!(", {gb} GiB")).unwrap_or_default();
        let time = screen::time_of(ceiling.seconds);
        (ceiling != Ceiling::default()).then(|| format!("Programs up to {time}{memory}"))
    }

    pub(super) fn ceiling_status(&self) -> Option<String> {
        self.compute.as_ref().map(|compute| most(compute.ceiling()))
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
        let who = waiting.who.map_or("The model".into(), |who| format!("A helper ({who})"));
        self.note(&match waiting.is_own {
            true => format!(
                "{who} wants {} to search for a solution. What it says about the formula, and the formula:",
                waiting.language
            ),
            false => format!("{who} wants to run this {} program:", waiting.language),
        });
        self.paper.aside("\n");
        self.paper.program(&waiting.code, if waiting.is_own { "" } else { waiting.language });
        self.paper.aside("\n");
        let sees = if waiting.has_inputs {
            "of your files it sees only what is named below"
        } else {
            "it sees none of your files"
        };
        let lines = screen::count(waiting.code.lines().count() as i64, "line");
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
            "{what} It gets up to {} and {} GiB of memory. It has no {where_to}{}",
            if waiting.seconds > TIMES[0] {
                screen::time_of(waiting.seconds)
            } else {
                format!("{} seconds", waiting.seconds)
            },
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
            (Command::Verify, id, _) => {
                let install = self.services.as_ref().and_then(|services| services.compute.as_ref());
                self.note("Checking. Ctrl+C ends this.");
                self.keyboard.attend(|cancel| {
                    records::check_again(
                        install,
                        records::At::own(&self.home),
                        id,
                        conversation.as_deref(),
                        &Halt::with(cancel),
                        &|_| {},
                    )
                })
            }
            (Command::Artifacts, "", None) | (Command::Evidence, _, None) => {
                return self
                    .note("Nothing is kept in this conversation. `lemma artifacts` lists everything that there is.");
            }
            (Command::Artifacts, "", Some(id)) => {
                records::list(records::At::own(&self.home), Which::Conversation(id), false)
            }
            (Command::Evidence, _, Some(id)) => self.checks(id).map(|checks| self.evidence(checks)),
            (_, id, _) => records::show(records::At::own(&self.home), id),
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
        self.paper.program(&shown.code, shown.language);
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
            // Nobody on the command line waits for a host.
            Step::Waiting => return,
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
