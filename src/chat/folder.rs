//! The folder in which somebody works: whether the model may do anything there, what it has changed, and how that goes back.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::programs::computes;
use super::{Chat, Leave, Watched};
use crate::connect::Connection;
use crate::engine::Mode;
use crate::files::{self, Desk, Folder, GUIDE, Journal, Landmarks, Net, Root, Said, Trust, Undo, Unfit};
use crate::screen::count;
use crate::workspace::{Permission, Scope};

const NO_FOLDER: &str = "There is no folder here in which the model could work.";
const HOW: &str = "/workspace on, off or forget changes that, and /workspace web on or off what searches can contain.";
/// So many files are named before a question about them.
const NAMED: usize = 12;

/// Where this window is.
pub(super) struct Place {
    /// As people read it.
    shown: String,
    root: Result<Root, Unfit>,
    /// What somebody has agreed to. Without that the model hears nothing of the folder.
    folder: Option<Folder>,
}

/// A path relative to the home directory when it is inside.
pub(super) fn short(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

impl Place {
    fn new(path: &Path, home: &Path) -> Self {
        let root = Root::open(path, &Landmarks::here(home));
        let shown = root.as_ref().map_or_else(|_| path.display().to_string(), |root| root.shown.clone());
        let known = root.as_ref().ok().and_then(|root| Folder::known(root.clone(), home).ok());
        Self { shown, root, folder: known.filter(|folder| folder.trust != Trust::Nothing) }
    }
}

impl Chat {
    /// Finds out where this window is: where somebody has said, where the conversation was before, or where Lemma was started.
    /// The demo has no business there.
    pub(super) fn find_place(&mut self, given: Option<&Path>) {
        if self.services.is_none() {
            return;
        }
        let before = match (&self.store, &self.open) {
            (Some(store), Some(open)) => crate::cancel::lock(store).workspace(open.saved(), None).ok().flatten(),
            _ => None,
        };
        let before = before.map(|workspace| PathBuf::from(workspace.project));
        let here = given.map(Path::to_owned).or_else(|| before.clone()).or_else(|| std::env::current_dir().ok());
        let place = Place::new(&here.unwrap_or_default(), &self.home);
        if let Some(before) = before.filter(|before| before.as_os_str() != &*place.shown) {
            self.moved_from = Some(before);
        }
        self.place = Some(place);
    }

    /// Asks what the model may do here, if nobody has said so before. Without an answer it gets nothing.
    pub(super) fn settle_place(&mut self) -> Result<(), Leave> {
        if let Some(before) = self.moved_from.take() {
            self.paper.aside("\n");
            self.note(&format!("This conversation was about files in {}. It goes on here.", before.display()));
        }
        let Some(place) = &self.place else { return Ok(()) };
        match &place.root {
            Ok(root) => {
                let root = root.clone();
                let is_settled = place.folder.is_some() || files::about(&self.home, &root.shown).is_some();
                if !is_settled && self.paper.watched == Watched::Output {
                    self.in_panel(|chat| chat.ask_to_work(root))?;
                }
            }
            Err(Unfit::Own) => {}
            Err(why) => {
                let text = unfit(*why, &place.shown);
                self.paper.aside("\n");
                self.note(&text);
            }
        }
        Ok(())
    }

    fn ask_to_work(&mut self, root: Root) -> Result<(), Leave> {
        let has_guide = Folder { root: root.clone(), trust: Trust::Work, web: false }.has_guide();
        let guide = if has_guide { " Its LEMMA.md then counts as instructions from you." } else { "" };
        let how = match self.permission {
            Permission::Auto => "It does so by itself, and /permissions changes that.",
            Permission::Ask => "You see each change and each program first, because /permissions is at ask.",
            Permission::ReadOnly => "For now it only reads, because /permissions is at read-only.",
        };
        let wide = match root.is_wide {
            true => {
                "\n\nThis is where much more than one piece of work collects. A folder of its own below it is the better place."
            }
            false => "",
        };
        let title = format!(
            "May the model work in this folder?\n\n{}{wide}\n\nIt can then read what is here when a question needs that, write and change \
                files, and run programs from here, which get copies and no network. {how} Nothing is deleted without your yes, and \
                /undo takes changes back.{guide}\n\nWhat it reads goes to whoever answers, like everything that you write.",
            root.shown
        );
        let names = [
            "Yes · and remember that for this folder",
            "Yes · this time only",
            "Only read · and remember that",
            "No · go on without files",
        ];
        let first = if root.is_wide { names.len() - 1 } else { 0 };
        let chosen = self.choose(&title, &names.map(str::to_owned), first, super::setup::BACK)?;
        let (trust, is_kept) = match chosen {
            Some(0) => (Trust::Work, true),
            Some(1) => (Trust::Work, false),
            Some(2) => (Trust::Read, true),
            _ => {
                self.use_folder(None);
                return Ok(());
            }
        };
        let is_empty = std::fs::read_dir(root.path()).is_ok_and(|mut all| all.next().is_none());
        let mut web = None;
        if self.web.is_on() && !is_empty {
            let title = "May a search contain something from these files?\n\nThe model can search the web in this conversation. What it \
                searches for could then give away what it has read here, to the provider and to the pages that it opens.";
            let names = ["No · once it has read a file of yours, it searches no more", "Yes · it can do both"];
            let chosen = self.choose(title, &names.map(str::to_owned), 0, super::setup::BACK)?;
            web = Some(chosen == Some(1));
        }
        let shown = root.shown.clone();
        self.use_folder(Some(Folder { root, trust, web: web == Some(true) }));
        if is_kept {
            self.remember(&shown, Some(Said { path: shown.clone(), trust, web }));
        }
        Ok(())
    }

    fn use_folder(&mut self, folder: Option<Folder>) {
        if let Some(place) = &mut self.place {
            place.folder = folder;
        }
    }

    fn remember(&self, folder: &str, said: Option<Said>) {
        if files::remember(&self.home, folder, said).is_err() {
            self.note("This could not be saved, so it counts for this window only.");
        }
    }

    /// The folder for the conversation that is here.
    pub(super) fn folder(&self) -> Option<&Folder> {
        self.place.as_ref().filter(|_| !self.is_apart)?.folder.as_ref()
    }

    /// The same for a question like this. One that its provider keeps the model at cannot wait for anything here.
    pub(super) fn folder_for(&self, connection: &Connection, mode: Mode) -> Option<&Folder> {
        self.folder().filter(|_| computes(connection, mode))
    }

    pub(super) fn scope_for(&self, connection: &Connection, mode: Mode) -> Option<Scope> {
        let folder = self.folder_for(connection, mode)?;
        let permission = folder.most(self.permission);
        Some(Scope { project: folder.root.shown.clone(), permission, trusted: folder.trust == Trust::Work })
    }

    /// What stands below the name of Lemma.
    pub(super) fn place_line(&self) -> String {
        let Some(place) = &self.place else { return short(&std::env::current_dir().unwrap_or_default()) };
        let path = short(Path::new(&place.shown));
        match (&place.root, self.folder()) {
            (Ok(_), None) => format!("{path} (without its files)"),
            (Ok(_), Some(folder)) if folder.trust == Trust::Read => format!("{path} (only reading)"),
            _ => path,
        }
    }

    /// Says that searches can contain what is in this folder, because somebody has said so about all of a conversation.
    pub(super) fn open_folder(&mut self) {
        if let Some(folder) = self.place.as_mut().and_then(|place| place.folder.as_mut()) {
            folder.web = true;
        }
    }

    pub(super) fn has_place(&self) -> bool {
        self.place.as_ref().is_some_and(|place| place.root.is_ok())
    }

    pub(super) fn has_changes(&self) -> bool {
        self.journal().is_some_and(|(root, journal)| !journal.net(&root.shown).is_empty())
    }

    /// What Lemma has on record about changes in this conversation.
    fn journal(&self) -> Option<(Root, Journal)> {
        let root = self.place.as_ref()?.root.as_ref().ok()?.clone();
        let journal = Journal::open(&self.home, &self.open.as_ref()?.saved().id).ok()?;
        Some((root, journal))
    }

    /// `/workspace`
    pub(super) fn set_workspace(&mut self, words: &str) -> Result<(), Leave> {
        let Some(root) = self.place.as_ref().and_then(|place| place.root.as_ref().ok()).cloned() else {
            let why = self.place.as_ref().and_then(|place| Some(unfit(*place.root.as_ref().err()?, &place.shown)));
            self.note(why.as_deref().unwrap_or(NO_FOLDER));
            return Ok(());
        };
        if self.is_apart && !words.is_empty() {
            self.note("This conversation has nothing but what you write in it. /back leads to the other one.");
            return Ok(());
        }
        match words {
            "" => {}
            "on" => self.in_panel(|chat| chat.ask_to_work(root.clone()))?,
            "off" => self.use_folder(None),
            "forget" => {
                self.use_folder(None);
                self.remember(&root.shown, None);
                self.note("Forgotten. Lemma asks again when it is started here. Your files stay as they are.");
                return Ok(());
            }
            "web on" | "web off" => {
                let is_on = words == "web on";
                let Some(folder) = self.place.as_mut().and_then(|place| place.folder.as_mut()) else {
                    self.note("The model gets nothing from this folder. /workspace on changes that.");
                    return Ok(());
                };
                folder.web = is_on;
                if let Some(said) = files::about(&self.home, &root.shown) {
                    self.remember(&root.shown, Some(Said { web: Some(is_on), ..said }));
                }
                if is_on && self.conversation.mood.sealed && self.web.is_on() {
                    self.note("Searches can contain what the model reads here from now on. /web live opens this conversation for them as well.");
                    return Ok(());
                }
            }
            _ => {
                self.note(HOW);
                return Ok(());
            }
        }
        let text = self.workspace_text(&root);
        self.note(&text);
        Ok(())
    }

    /// The same in one line, for the state of everything.
    pub(super) fn workspace_status(&self) -> Option<String> {
        let place = self.place.as_ref()?;
        place.root.as_ref().ok()?;
        Some(format!("Folder {}. {}", place.shown, self.may()))
    }

    fn may(&self) -> &'static str {
        match (self.folder().map(|folder| folder.trust), self.permission) {
            _ if self.is_apart => "This conversation gets nothing from it.",
            (None | Some(Trust::Nothing), _) => "The model gets nothing from it. /workspace on changes that.",
            (Some(Trust::Read), _) | (_, Permission::ReadOnly) => "The model can read here and changes nothing.",
            (_, Permission::Ask) => "The model can read here, and asks before it changes or runs anything.",
            (_, Permission::Auto) => {
                "The model can read, write and run programs here. It asks before it deletes anything."
            }
        }
    }

    fn workspace_text(&self, root: &Root) -> String {
        let mut lines = vec![root.shown.clone(), self.may().to_owned()];
        if let Some(folder) = self.folder() {
            lines.push(match files::about(&self.home, &root.shown) {
                Some(_) => "This is remembered for this folder, and for no other one.".into(),
                None => "This counts for this window only.".into(),
            });
            lines.push(match folder.web {
                true => "Searches can contain what the model has read here.".into(),
                false => "Once the model has read a file of yours, this conversation searches the web no more.".into(),
            });
            lines.push(match (folder.has_guide(), folder.trust) {
                (true, Trust::Work) => format!("{GUIDE} here counts as instructions from you."),
                (true, _) => format!("{GUIDE} here counts only if the model may work in this folder."),
                _ => format!("If you write a {GUIDE} here, it counts as instructions from you."),
            });
            let changed = self.journal().map_or(0, |(root, journal)| journal.net(&root.shown).len());
            if changed > 0 {
                let changed = count(changed as i64, "file");
                lines.push(format!(
                    "Changed in this conversation: {changed}. /changes shows them, and /undo takes them back."
                ));
            }
        }
        lines.push(format!("Lemma keeps its own records in {} and nothing of them here.", self.home.display()));
        lines.push(HOW.into());
        lines.join("\n")
    }

    /// `/changes`
    pub(super) fn changes(&self, words: &str) {
        const NONE: &str = "Lemma has changed no file here in this conversation.";
        let Some((root, journal)) = self.journal() else { return self.note(NONE) };
        let all = journal.net(&root.shown);
        if all.is_empty() {
            return self.note(NONE);
        }
        let now = |one: &Net| root.find(&one.path).ok().filter(|found| found.is_there && !found.is_folder);
        let old = |one: &Net| match &one.before {
            Some(hash) => journal.earlier(hash).and_then(|path| files::readable(&path)),
            None => Some(String::new()),
        };
        if words.is_empty() {
            for one in &all {
                let mut line = match (&one.before, &one.after) {
                    (None, Some(_)) => format!("new      {}", one.path),
                    (Some(_), None) => format!("deleted  {}", one.path),
                    _ if one.before == one.after => format!("moved    {}", one.path),
                    _ => format!("changed  {}", one.path),
                };
                if one.was != one.path {
                    line += &format!(", was {}", one.was);
                }
                let found = now(one);
                let text = found.as_ref().and_then(|found| files::readable(&found.path));
                if let (Some(old), Some(new)) = (old(one), text) {
                    let (more, less) = files::count(&files::compare(&old, &new));
                    line += &format!("  +{more} −{less}");
                }
                line += &one.artifact.as_ref().map(|id| format!("  from {id}")).unwrap_or_default();
                let is_as_left = match (&found, &one.after) {
                    (Some(found), Some(after)) => files::sum(&found.path).is_ok_and(|(hash, _)| hash == *after),
                    (None, None) => true,
                    // What was moved with its folder has no hash on record.
                    (_, after) => after.is_none() && one.before.is_none(),
                };
                if !is_as_left {
                    line += "  · changed by somebody else since";
                }
                self.paper.say(&line);
            }
            return self.note("/changes FILE shows what is different. /undo takes back what the last question has changed, and /undo FILE one file.");
        }
        let words = words.replace('\\', "/");
        let Some(one) = all.iter().find(|one| one.path == words || one.was == words) else {
            return self.note("Lemma has not changed such a file here. /changes lists them.");
        };
        let new = match now(one) {
            Some(found) => files::readable(&found.path),
            None => Some(String::new()),
        };
        match (old(one), new) {
            (Some(old), Some(new)) => {
                let different = files::compare(&old, &new);
                let (more, less) = files::count(&different);
                self.note(&format!("{} · +{more} −{less} since Lemma first changed it", one.path));
                self.paper.aside("\n");
                self.paper.change(&files::Change::new(&one.path, &different));
            }
            _ => self.note("This file is no text, or too large to show what is different."),
        }
    }

    /// `/undo`
    pub(super) fn undo(&mut self, words: &str) -> Result<(), Leave> {
        const NOTHING: &str = "There is nothing that Lemma could take back here.";
        let Some((root, mut journal)) = self.journal() else {
            self.note(NOTHING);
            return Ok(());
        };
        let run = journal.runs(&root.shown).into_iter().next();
        let words = words.replace('\\', "/");
        let (what, names) = match (&*words, &run) {
            ("", Some(run)) => (Undo::Run(run), journal.touched(&root.shown, run)),
            ("", None) => {
                self.note(NOTHING);
                return Ok(());
            }
            (path, _) => match journal.net(&root.shown).into_iter().find(|one| one.path == path || one.was == path) {
                Some(one) => (Undo::File(&words), vec![one.path]),
                None => {
                    self.note("Lemma has not changed such a file here. /changes lists them.");
                    return Ok(());
                }
            },
        };
        let what = match what {
            Undo::File(_) => Undo::File(&names[0]),
            run => run,
        };
        let more = names.len().saturating_sub(NAMED);
        let more = if more > 0 { format!("\nand {more} more") } else { String::new() };
        let whose = if matches!(what, Undo::Run(_)) {
            "what the last question that changed something has done"
        } else {
            "every change to this file"
        };
        let title = format!(
            "Take back {whose}?\n\n{}{more}\n\nWhat somebody else has changed since stays as it is.",
            names.iter().take(NAMED).map(String::as_str).collect::<Vec<_>>().join("\n")
        );
        let choices = ["No · leave everything as it is", "Yes · take it back"].map(str::to_owned);
        if self.in_panel(|chat| chat.choose(&title, &choices, 0, super::setup::BACK))? != Some(1) {
            return Ok(());
        }
        let (back, not) = journal.undo(&root, &what);
        for name in &back {
            self.paper.say(&format!("as before  {name}"));
        }
        for (name, why) in &not {
            self.paper.say(&self.paper.marked(format!("Not taken back: {name}, because {why}.")));
        }
        if back.is_empty() && not.is_empty() {
            self.note("Nothing was changed.");
        }
        Ok(())
    }

    /// Shows what the model wants to change and asks whether it may. Without an answer there is no decision.
    pub(super) fn ask_about_files(&mut self, asked: &str) -> Result<Option<bool>, Leave> {
        let asked: Value = serde_json::from_str(asked).unwrap_or_default();
        let Some(root) = self.folder().map(|folder| folder.root.clone()) else { return Ok(None) };
        let all = asked["operations"].as_array().cloned().unwrap_or_default();
        let mut titles = Vec::new();
        for one in &all {
            let (title, change) = files::preview(&root, one["tool"].as_str().unwrap_or_default(), &one["arguments"]);
            self.paper.aside("\n");
            self.note(&format!(
                "The model wants to {title}{}",
                if change.is_none() { "." } else { ". Nothing is changed yet:" }
            ));
            if let Some(change) = &change {
                self.paper.aside("\n");
                self.paper.change(change);
            }
            titles.push(title);
        }
        let deletes = all.iter().any(|one| one["tool"] == "delete_file");
        let title = match &titles[..] {
            [] => return Ok(None),
            [one] => format!("May it {one}?"),
            more => format!("May it make these {} changes?\n\n{}", more.len(), more.join("\n")),
        };
        let back = if deletes {
            "Lemma keeps a copy of a deleted file, and /undo brings it back."
        } else {
            "/undo takes it back."
        };
        let names = ["No · the model goes on without it", "Yes · this time only"].map(str::to_owned);
        self.keyboard.call_back();
        let chosen = self.in_panel(|chat| {
            if let Some(live) = chat.paper.live {
                live.uncover();
            }
            chat.choose(&format!("{title}\n\n{back}"), &names, 0, super::setup::BACK)
        })?;
        Ok(chosen.map(|index| index == 1))
    }

    /// What belongs to the question that begins or goes on now, if it may use the folder.
    pub(super) fn desk(&self, work: &crate::engine::Work, mode: Mode) -> Option<Desk> {
        let connection = self.connection.as_ref()?;
        let folder = self.folder_for(connection, mode)?.clone();
        let workspace = work.workspace.clone()?;
        let conversation = &self.open.as_ref()?.saved().id;
        Some(Desk::new(folder, &self.home, conversation, workspace, self.compute.clone()))
    }
}

fn unfit(why: Unfit, shown: &str) -> String {
    match why {
        Unfit::Missing => format!(
            "{shown} is not there, so this goes on without files. If the folder has another name now, start Lemma with --cd and its path."
        ),
        Unfit::Broad => format!(
            "The model gets no files here, because {shown} holds far more than one piece of work. Start Lemma in a folder of its own, or \
                with --cd and the path of one."
        ),
        Unfit::System => format!(
            "The model gets no files here, because {shown} belongs to Windows or to other programs. Start Lemma in a folder of your own, or \
                with --cd and the path of one."
        ),
        Unfit::Own => format!("The model gets no files here, because Lemma keeps its own data in {shown}."),
    }
}
