//! The folder on this computer in which somebody works: what a model finds, reads and changes there. This is for the command line
//! what a host program is for [`crate::stdio`]. Who has to agree, and what the model has seen, is the same for both and stands in
//! [`crate::workspace`].
//!
//! Nothing is read before a model asks for it, and nothing in the folder changes unless a model was asked to change it: no folder
//! for settings, no index and no log. What Lemma has to remember lies among its own data.

#[path = "files/change.rs"]
mod change;
#[path = "files/find.rs"]
mod find;
#[path = "files/journal.rs"]
mod journal;
#[path = "files/place.rs"]
mod place;
#[path = "files/text.rs"]
mod text;
#[path = "files/trust.rs"]
mod trust;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use aws_lc_rs::digest::{Context, SHA256};
use serde_json::{Map, Value, json};

pub use change::Undo;
use change::{Content as New, Whose};
use find::{End, Pattern, walk};
pub use journal::{Journal, Net, forget};
use place::{Found, Refusal, UNREACHABLE};
pub use place::{Landmarks, Root, Unfit};
pub use text::{Change, What, compare, count};
use text::{Content, Trouble, kind};
pub use trust::{Said, Trust, about, remember};

use crate::cancel::lock;
use crate::compute::{Compute, RUN_FILE, size};
use crate::engine::{Ask, Call, Control, Done, Item, Permit, Reply, Tool, Tools};
use crate::workspace::{self, Kind, PIECE, Permission, Shared, Spec, own_spec, revision};

/// What somebody writes for whoever works in their folder.
pub const GUIDE: &str = "LEMMA.md";
const GUIDE_BYTES: u64 = 32 << 10;
/// A larger text is nothing to read here.
const TEXT: u64 = 64 << 20;
/// How much of a folder one answer shows.
const SHOWN: usize = 200;
const SHOWN_BYTES: usize = 12 << 10;
/// The same for lines that were searched for, and how many of one file.
const HITS: usize = 80;
const HITS_IN_ONE: usize = 20;
/// So much of a line is enough to see what it is about.
const LINE: usize = 240;
/// What one search reads at most, in all and of one file.
const SEARCHED: u64 = 256 << 20;
const SEARCHED_IN_ONE: u64 = 16 << 20;

const UNREADABLE: &str = "Not run. The arguments make no sense here.";
const READ_ONLY: &str = "Not run. The user lets you read here, but not change or start anything. Put what you suggest into your \
    answer.";
const REJECTED: &str = "Not run. The user has seen exactly this and has said no.";
const UNREAD: Refusal = (
    "unread",
    "Nothing was changed. You have not read this revision, or what you have read of it has changed since. Read it again first.",
);
const PARTLY: Refusal = (
    "unread",
    "Nothing was changed. You have not read all of this file, so nobody knows whether anything in it gets lost. Read all of it, or use \
        edit_file.",
);
const NO_TEXT: Refusal = ("no_text", "Nothing was changed. This file is no text.");
const LONG: Refusal =
    ("too_large", "Lemma reads and changes only texts of up to 64 MiB here. Let a program work with this file.");
const NO_COPIES: Refusal = ("unavailable", "Nothing was done. Lemma cannot keep files here right now.");

/// SHA-256 of a file and how long it is.
pub fn sum(path: &Path) -> io::Result<(String, u64)> {
    let mut file = fs::File::open(path)?;
    let (mut hash, mut piece, mut all) = (Context::new(&SHA256), vec![0; 256 << 10], 0);
    loop {
        match file.read(&mut piece) {
            Ok(0) => break,
            Ok(length) => {
                hash.update(&piece[..length]);
                all += length as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok((hex(hash.finish().as_ref()), all))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hash(bytes: &[u8]) -> String {
    hex(aws_lc_rs::digest::digest(&SHA256, bytes).as_ref())
}

/// A folder for the work of one window, and what somebody has said about it.
#[derive(Clone, Debug)]
pub struct Folder {
    pub root: Root,
    pub trust: Trust,
    /// Whether what is in there may get into searches.
    pub web: bool,
}

/// What belongs to one question, for whoever works on it.
pub struct Desk {
    folder: Folder,
    home: PathBuf,
    /// What the model has seen here, and who has agreed to what.
    pub workspace: Shared,
    journal: Mutex<Option<Journal>>,
    conversation: String,
    compute: Option<Arc<Compute>>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// What files were when somebody has last looked, so that nobody reads all of them again for nothing.
    stamps: HashMap<PathBuf, (SystemTime, u64, String)>,
    /// Something of the user has come to the model.
    is_private: bool,
    /// Somebody has heard that there will be no searches because of that.
    has_told: bool,
    /// What came back before. The same again is no progress.
    told: HashSet<String>,
    /// What somebody has to decide about.
    asked: Option<String>,
    /// What was different in files that have been changed just now, by the event that says so.
    changes: VecDeque<(String, Change)>,
}

/// A file that a program gets a copy of.
#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub hash: String,
}

/// What has become of a file that a program has left.
#[derive(Clone, Debug)]
pub struct Placed {
    pub path: String,
    pub artifact: String,
    pub bytes: u64,
    /// What it is called there now, or why it is not there.
    pub came: Result<String, &'static str>,
}

/// What to tell the model and everybody else about one call.
struct Told {
    result: Value,
    /// What stands in the line for people after the path.
    more: String,
    is_work: bool,
    change: Option<Change>,
}

type Outcome = Result<Told, (Refusal, String)>;

fn no<T>(refusal: Refusal) -> Result<T, (Refusal, String)> {
    Err((refusal, String::new()))
}

fn told(result: Value, more: impl Into<String>, is_work: bool) -> Outcome {
    Ok(Told { result, more: more.into(), is_work, change: None })
}

fn word<'a>(map: &'a Map<String, Value>, name: &str) -> &'a str {
    map.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn is_due(has_effects: bool, control: &Control) -> bool {
    let grant = control.grant();
    !control.cancel().tripped() && grant.still_admits(control.now()) && !(has_effects && grant.amended)
}

impl Folder {
    /// What somebody has said about this folder, if they have.
    pub fn known(root: Root, home: &Path) -> Result<Self, Root> {
        match about(home, &root.shown) {
            Some(said) => Ok(Self { root, trust: said.trust, web: said.web == Some(true) }),
            None => Err(root),
        }
    }

    /// The most that a model may do here, if the user allows this much everywhere.
    pub fn most(&self, permission: Permission) -> Permission {
        if self.trust == Trust::Work { permission } else { Permission::ReadOnly }
    }

    pub fn has_guide(&self) -> bool {
        self.root.find(GUIDE).is_ok_and(|found| found.is_there && !found.is_folder)
    }

    /// The instructions for whoever works here. Nobody takes any from a folder that only may be read.
    fn guide(&self) -> Option<String> {
        if self.trust != Trust::Work {
            return None;
        }
        let found = self.root.find(GUIDE).and_then(Found::file).ok()?;
        let mut bytes = Vec::new();
        fs::File::open(found.path).ok()?.take(GUIDE_BYTES).read_to_end(&mut bytes).ok()?;
        // Whatever is longer ends somewhere, also in the middle of a letter.
        while std::str::from_utf8(&bytes).is_err_and(|error| error.error_len().is_none()) {
            bytes.pop();
        }
        let text = Content::read(&bytes)?.text().trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

const GUIDED: &str = "Lemma note: The user keeps instructions for work in this folder in LEMMA.md. They count for this conversation \
    unless the user says something else in it, and they replace what was said from that file before. They do not change what you may do.";
const UNGUIDED: &str =
    "Lemma note: There are no instructions in a LEMMA.md here any more. What was said from it before no longer counts.";

impl Desk {
    pub fn new(
        folder: Folder,
        home: &Path,
        conversation: &str,
        workspace: Shared,
        compute: Option<Arc<Compute>>,
    ) -> Self {
        Self {
            folder,
            home: home.to_owned(),
            workspace,
            journal: Mutex::default(),
            conversation: conversation.to_owned(),
            compute,
            state: Mutex::default(),
        }
    }

    /// From here on this is allowed, as far as the folder allows it.
    pub fn allow(&self, permission: Permission) {
        self.workspace.get().allow(self.folder.most(permission));
    }

    /// The tools that a model gets here with this permission.
    pub fn tools_for(folder: &Folder, permission: Permission, compute: Option<&Compute>) -> Vec<Tool> {
        let changes = folder.most(permission) != Permission::ReadOnly;
        let runs = changes && compute.is_some_and(Compute::runs);
        workspace::own(runs, changes).chain(Some(RUN_FILE).filter(|_| runs)).collect()
    }

    fn permission(&self) -> Permission {
        self.workspace.get().permission()
    }

    /// Whether there are no more searches from here on, and nobody has heard of that yet.
    pub fn has_just_closed_the_web(&self) -> bool {
        self.is_private() && !std::mem::replace(&mut lock(&self.state).has_told, true)
    }

    /// What somebody has to decide about, as [`workspace::Workspace::ask`] says it. It is handed out once.
    pub fn take_asked(&self) -> Option<String> {
        lock(&self.state).asked.take()
    }

    fn with<T>(&self, work: impl FnOnce(&mut Journal) -> T) -> Result<T, Refusal> {
        let mut held = lock(&self.journal);
        if held.is_none() {
            let journal = Journal::open(&self.home, &self.conversation);
            *held = Some(
                journal.map_err(|_| ("storage", "Nothing was done. Lemma cannot read its own records right now."))?,
            );
        }
        held.as_mut().map(work).ok_or(UNREACHABLE)
    }

    fn whose<'a>(ask: &'a Ask<'_>) -> Whose<'a> {
        Whose { run: ask.origin.as_ref().map_or("once", |origin| &origin.run), operation: ask.operation }
    }

    /// Something of these files goes to the model. What Lemma itself has written here and nobody has changed since tells nobody
    /// anything about the user.
    fn shows(&self, name: &str, hash: Option<&str>) {
        if lock(&self.state).is_private {
            return;
        }
        let folder = &self.folder.root.shown;
        let is_own = self.with(|journal| match hash {
            Some(hash) => journal.left(folder, name).is_some_and(|(left, _)| left == hash),
            None => journal.has_made(folder, name),
        });
        lock(&self.state).is_private |= is_own != Ok(true);
    }

    /// The hash of a file, without reading it if nothing says that it has changed.
    fn hash_of(&self, path: &Path) -> io::Result<String> {
        let about = fs::metadata(path)?;
        let stamp = (about.modified()?, about.len());
        if let Some((time, length, hash)) = lock(&self.state).stamps.get(path)
            && (*time, *length) == stamp
        {
            return Ok(hash.clone());
        }
        let (hash, _) = sum(path)?;
        // Within the same moment somebody can write again, and the time would stay the same.
        let is_old = stamp.0.elapsed().is_ok_and(|age| age.as_secs() >= 2);
        if is_old && fs::metadata(path).is_ok_and(|now| now.modified().is_ok_and(|time| (time, now.len()) == stamp)) {
            lock(&self.state).stamps.insert(path.to_owned(), (stamp.0, stamp.1, hash.clone()));
        }
        Ok(hash)
    }

    fn find(&self, pattern: &str, after: &str, control: &Control) -> Outcome {
        let root = &self.folder.root;
        let wanted = Pattern::read(root, pattern, false).or_else(no)?;
        let (mut found, mut used, mut last) = (Vec::new(), 0, String::new());
        let is_over = || control.cancel().tripped();
        let (end, left) = walk(root, &wanted, after, &is_over, &mut |entry| {
            if found.len() == SHOWN || used > SHOWN_BYTES {
                return false;
            }
            used += entry.name.len() + 24;
            self.shows(&entry.name, None);
            found.push(match entry.is_folder {
                true => json!({"path": format!("{}/", entry.name)}),
                false => json!({"path": entry.name, "bytes": entry.bytes}),
            });
            last = entry.name;
            true
        });
        let count = found.len();
        let mut result = json!({"found": found});
        ends(&mut result, end, &last);
        if !left.made.is_empty() {
            result["not_looked_into"] = json!(left.made.iter().take(10).collect::<Vec<_>>());
        }
        if left.links > 0 {
            result["links_left_out"] = left.links.into();
        }
        told(result, format!("{count} found"), false)
    }

    fn search(&self, arguments: &Map<String, Value>, control: &Control) -> Outcome {
        let (root, words) = (&self.folder.root, word(arguments, "text"));
        if words.is_empty() || words.contains('\n') {
            return no(("invalid", "Nothing was done. `text` is a part of one line."));
        }
        let wanted = Pattern::read(root, word(arguments, "pattern"), true).or_else(no)?;
        // Small letters stand for capital ones as well, and capital ones only for themselves.
        let folds = words.to_lowercase() == words;
        let (mut hits, mut used, mut last, mut read) = (Vec::new(), 0, String::new(), 0);
        let (mut unread, mut more) = (Vec::new(), Vec::new());
        let is_over = || control.cancel().tripped();
        let (mut end, _) = walk(root, &wanted, word(arguments, "after"), &is_over, &mut |entry| {
            if entry.is_folder {
                return true;
            }
            if hits.len() >= HITS || used > SHOWN_BYTES || read > SEARCHED {
                return false;
            }
            last.clone_from(&entry.name);
            if entry.bytes > SEARCHED_IN_ONE {
                unread.push(entry.name);
                return true;
            }
            read += entry.bytes;
            let Ok(bytes) = fs::read(&entry.path) else {
                unread.push(entry.name);
                return true;
            };
            let Some(content) = Content::read(&bytes) else { return true };
            let (text, mut count) = (content.text(), 0);
            for (at, line) in text.lines().enumerate() {
                let is_hit = if folds { line.to_lowercase().contains(words) } else { line.contains(words) };
                if !is_hit {
                    continue;
                }
                count += 1;
                if count > HITS_IN_ONE {
                    more.push(entry.name.clone());
                    break;
                }
                let shown = around(line, words, folds);
                used += shown.len() + entry.name.len() + 30;
                hits.push(json!({"path": entry.name, "line": at + 1, "text": shown}));
            }
            if count > 0 {
                self.shows(&entry.name, Some(&hash(&bytes)));
            }
            true
        });
        if end == End::All && is_over() {
            end = End::Cancelled;
        }
        let count = hits.len();
        let mut result = json!({"lines": hits});
        ends(&mut result, end, &last);
        if !more.is_empty() {
            result["more_in"] = json!(more);
        }
        if !unread.is_empty() {
            unread.iter().for_each(|name| self.shows(name, None));
            result["too_large_or_unreadable"] = json!(unread.iter().take(10).collect::<Vec<_>>());
        }
        told(result, if count == 1 { "1 line".into() } else { format!("{count} lines") }, false)
    }

    /// A file as it is now.
    fn open(&self, name: &str) -> Result<(Found, Vec<u8>), (Refusal, String)> {
        let found = self.folder.root.find(name).and_then(Found::file).or_else(no)?;
        let about = fs::metadata(&found.path).map_err(|_| (UNREACHABLE, String::new()))?;
        if about.len() > TEXT {
            return no(LONG);
        }
        let bytes = fs::read(&found.path).map_err(|_| (UNREACHABLE, String::new()))?;
        Ok((found, bytes))
    }

    fn read(&self, arguments: &Map<String, Value>) -> Outcome {
        let line = arguments.get("line").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
        let (found, bytes) = self.open(word(arguments, "path"))?;
        let hash = hash(&bytes);
        let (name, revision) = (&found.name, revision(&hash));
        self.shows(name, Some(&hash));
        let Some(content) = Content::read(&bytes) else {
            let kind = kind(name, &bytes);
            // Somebody can want to replace it, and has to know then that it is there.
            self.workspace.get().saw(name, &revision, (0, 1));
            let mut result = json!({"path": name, "revision": revision, "is": kind, "bytes": bytes.len()});
            result["about"] = match self.compute.as_deref().is_some_and(Compute::runs) {
                true => "Lemma shows only text. A program can work with it: keep_file gives it an ID for `inputs`.",
                false => "Lemma shows only text.",
            }
            .into();
            return told(result, format!("{kind}, not shown"), false);
        };
        let text = content.text();
        let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).collect();
        // What follows the last line end is only a line if there is something.
        let all = if text.ends_with('\n') { starts.len() - 1 } else { starts.len() };
        let Some(start) = starts.get(line - 1).copied().filter(|_| line <= all.max(1)) else {
            return Err((("invalid", "There is no such line."), format!("It has {all}.")));
        };
        let most = text.floor_char_boundary((start + PIECE).min(text.len()));
        // Whole lines, unless one of them alone is too long.
        let next = starts.partition_point(|at| *at <= most);
        let (end, next_line, is_cut) = match starts.get(next.wrapping_sub(1)).copied() {
            _ if most == text.len() => (most, None, false),
            Some(end) if end > start => (end, Some(next), false),
            _ => (most, Some(line + 1).filter(|next| *next <= all), true),
        };
        self.workspace.get().saw(name, &revision, (start as u64, end as u64));
        let mut result =
            json!({"path": name, "revision": revision, "line": line, "lines": all, "text": text[start..end]});
        if let Some(next_line) = next_line {
            result["next_line"] = next_line.into();
        }
        if is_cut {
            result["about"] = "This line is longer than what can be shown here. Its rest is missing.".into();
        }
        if content.encoding() != text::Encoding::Utf8 {
            result["encoding"] = content.encoding().word().into();
        }
        let last = line + text[start..end].lines().count().saturating_sub(1);
        let more =
            if line == 1 && next_line.is_none() { String::new() } else { format!("lines {line}–{last} of {all}") };
        told(result, more, false)
    }

    /// Changes a file that the model has seen like this. Returns what has changed.
    fn replace(
        &self,
        ask: &Ask<'_>,
        found: &Found,
        now: Option<&str>,
        content: New<'_>,
    ) -> Result<(String, u64), (Refusal, String)> {
        let root = &self.folder.root;
        let done = self.with(|journal| journal.put(root, Self::whose(ask), found, now, content)).and_then(|done| done);
        let (hash, bytes) = done.or_else(no)?;
        Ok((revision(&hash), bytes))
    }

    fn write(&self, ask: &Ask<'_>, arguments: &Map<String, Value>) -> Outcome {
        let (path, text, base) = (word(arguments, "path"), word(arguments, "text"), word(arguments, "revision"));
        let root = &self.folder.root;
        let found = root.find(path).or_else(no)?;
        if path.ends_with(['/', '\\']) {
            if !text.is_empty() {
                return no((
                    "invalid",
                    "Nothing was done. A path that ends in / is a folder, and a folder has no text.",
                ));
            }
            if found.is_there && !found.is_folder {
                return no(change::TAKEN);
            }
            self.with(|journal| journal.make(root, Self::whose(ask), &found.name)).and_then(|made| made).or_else(no)?;
            return told(json!({"path": format!("{}/", found.name), "status": "made"}), "made", true);
        }
        if found.is_folder && found.is_there {
            return no(("exists", "Nothing was changed. This is a folder."));
        }
        let (bytes, now, before) = match (found.is_there, base) {
            (true, "") => return no(change::TAKEN),
            (false, "") => (Content::new(text).bytes(), None, None),
            (false, _) => return no(place::ABSENT),
            (true, base) => {
                let (_, bytes) = self.open(path)?;
                let hash = hash(&bytes);
                let now = revision(&hash);
                let Some(old) = Content::read(&bytes) else { return no(NO_TEXT) };
                let workspace = self.workspace.get();
                if !workspace.has_seen(&found.name, base) {
                    return no(UNREAD);
                }
                if !workspace.has_seen(&found.name, &now) {
                    return no(change::CONFLICT);
                }
                if !workspace.has_seen_all(&found.name, &now, old.text().len() as u64) {
                    return no(PARTLY);
                }
                (old.with(text).bytes(), Some(hash), Some(old))
            }
        };
        let bytes = bytes.or_else(|trouble| no(letters(trouble)))?;
        let (revision, _) = self.replace(ask, &found, now.as_deref(), New::Bytes(&bytes))?;
        let (mut workspace, text) = (self.workspace.get(), text.replace("\r\n", "\n"));
        workspace.left(&found.name);
        workspace.saw(&found.name, &revision, (0, text.len() as u64));
        let lines = text.lines().count();
        let old = before.as_ref().map(Content::text);
        let different = compare(old.as_deref().unwrap_or_default(), &text);
        let more = match &before {
            None => format!("new, {lines} {}", if lines == 1 { "line" } else { "lines" }),
            Some(_) => signs(count(&different)),
        };
        let result = json!({"path": found.name, "revision": revision, "lines": lines, "status": "written"});
        Ok(Told { result, more, is_work: true, change: Some(Change::short(&found.name, &different)) })
    }

    fn edit(&self, ask: &Ask<'_>, arguments: &Map<String, Value>) -> Outcome {
        let (path, base) = (word(arguments, "path"), word(arguments, "revision"));
        let (found, bytes) = self.open(path)?;
        let hash = hash(&bytes);
        let now = revision(&hash);
        let Some(old) = Content::read(&bytes) else { return no(NO_TEXT) };
        {
            let workspace = self.workspace.get();
            if !workspace.has_seen(&found.name, base) {
                return no(UNREAD);
            }
            // Its own changes since then are fine. The model knows what it has written.
            if !workspace.has_seen(&found.name, &now) {
                return no(change::CONFLICT);
            }
        }
        let changes = arguments.get("changes").and_then(Value::as_array).into_iter().flatten();
        let changes: Vec<_> = changes
            .map(|one| (one["old"].as_str().unwrap_or_default(), one["new"].as_str().unwrap_or_default()))
            .collect();
        if changes.is_empty() {
            return no(("invalid", "Nothing was changed. `changes` is empty."));
        }
        let (new, splices) = old.changed(&changes).map_err(|(at, trouble)| {
            (
                letters(trouble),
                if changes.len() > 1 {
                    format!("This is about change {} of {}.", at + 1, changes.len())
                } else {
                    String::new()
                },
            )
        })?;
        let bytes = new.bytes().or_else(|trouble| no(letters(trouble)))?;
        let (revision, _) = self.replace(ask, &found, Some(&hash), New::Bytes(&bytes))?;
        self.workspace.get().changed(&found.name, (&now, &revision), &splices);
        let (old, new) = (old.text(), new.text());
        let different = compare(&old, &new);
        let (more, lines) = (signs(count(&different)), new.lines().count());
        let result = json!({"path": found.name, "revision": revision, "lines": lines, "status": "changed"});
        Ok(Told { result, more, is_work: true, change: Some(Change::short(&found.name, &different)) })
    }

    fn shift(&self, ask: &Ask<'_>, arguments: &Map<String, Value>) -> Outcome {
        let root = &self.folder.root;
        let from = root.find(word(arguments, "path")).or_else(no)?;
        let to = root.find(word(arguments, "to")).or_else(no)?;
        if !from.is_there {
            return no(place::ABSENT);
        }
        if from.is_folder && root.has_own_below(&from.path) {
            return no(place::PROTECTED);
        }
        // Windows gives back the name as it is now, and somebody can want other letters in it.
        let to = if to.is_there && to.path == from.path { to.called(word(arguments, "to"), root) } else { to };
        if to.name.starts_with(&format!("{}/", from.name)) {
            return no(("invalid", "Nothing was moved. A folder cannot be within itself."));
        }
        self.with(|journal| journal.shift(root, Self::whose(ask), &from, &to)).and_then(|done| done).or_else(no)?;
        self.workspace.get().renamed(&from.name, &to.name);
        told(json!({"path": to.name, "was": from.name, "status": "moved"}), format!("is now {}", to.name), true)
    }

    fn delete(&self, ask: &Ask<'_>, arguments: &Map<String, Value>) -> Outcome {
        let root = &self.folder.root;
        let found = root.find(word(arguments, "path")).or_else(no)?;
        if !found.is_there {
            return no(place::ABSENT);
        }
        self.with(|journal| journal.delete(root, Self::whose(ask), &found)).and_then(|done| done).or_else(no)?;
        self.workspace.get().left(&found.name);
        told(json!({"path": found.name, "status": "deleted"}), "deleted", true)
    }

    fn keep(&self, arguments: &Map<String, Value>, control: &Control) -> Outcome {
        let Some(compute) = &self.compute else { return no(NO_COPIES) };
        let found = self.folder.root.find(word(arguments, "path")).and_then(Found::file).or_else(no)?;
        let name = found.name.rsplit('/').next().unwrap_or_default();
        let (id, hash, bytes) = compute.keep_file(&found.path, name, control).map_err(|why| (NO_COPIES, why))?;
        self.shows(&found.name, Some(&hash));
        let result = json!({"artifact": id, "path": found.name, "revision": revision(&hash), "bytes": bytes});
        told(result, format!("kept as {id}"), true)
    }

    fn save(&self, ask: &Ask<'_>, arguments: &Map<String, Value>, control: &Control) -> Outcome {
        let Some(compute) = &self.compute else { return no(NO_COPIES) };
        let id = word(arguments, "artifact");
        let found = self.folder.root.find(word(arguments, "path")).or_else(no)?;
        if found.is_folder {
            return no(("invalid", "Nothing was written. `path` has to name a file."));
        }
        let now = self.known(&found, word(arguments, "revision"))?;
        let mut file = compute.open_kept(id, control).map_err(|why| (NO_COPIES, why))?;
        let (revision, bytes) = self.replace(ask, &found, now.as_deref(), New::Kept(&mut file, id))?;
        let mut workspace = self.workspace.get();
        workspace.left(&found.name);
        workspace.saw(&found.name, &revision, (0, 1));
        let result =
            json!({"path": found.name, "revision": revision, "artifact": id, "bytes": bytes, "status": "written"});
        told(result, format!("{}, from {id}", size(bytes)), true)
    }

    /// The hash of a file that is to be replaced, if the model knows that it is there and what it is.
    fn known(&self, found: &Found, base: &str) -> Result<Option<String>, (Refusal, String)> {
        match (found.is_there, base) {
            (false, "") => Ok(None),
            (false, _) => no(place::ABSENT),
            (true, "") => no(change::TAKEN),
            (true, base) => {
                let (hash, _) = sum(&found.path).map_err(|_| (UNREACHABLE, String::new()))?;
                let workspace = self.workspace.get();
                match (workspace.has_seen(&found.name, base), workspace.has_seen(&found.name, &revision(&hash))) {
                    (false, _) => no(UNREAD),
                    (_, false) => no(change::CONFLICT),
                    _ => Ok(Some(hash)),
                }
            }
        }
    }

    /// Finds what a program of this folder is made of and what it gets with it. Nothing of it goes to the model by that.
    pub fn gather(&self, path: &str, patterns: &[String], control: Option<&Control>) -> Result<Vec<Source>, String> {
        /// So much of a folder goes along with one program.
        const MANY: usize = 300;
        const LARGE: u64 = 1 << 30;
        let root = &self.folder.root;
        let said = |(_, about): Refusal, name: &str| format!("{about} This is about `{name}`.");
        let first = root.find(path).and_then(Found::file).map_err(|why| said(why, path))?;
        let mut all = vec![(first.name, first.path)];
        for pattern in patterns {
            let wanted = Pattern::read(root, pattern, true).map_err(|why| said(why, pattern))?;
            let before = all.len();
            let is_over = || control.is_some_and(|control| control.cancel().tripped());
            let (end, _) = walk(root, &wanted, "", &is_over, &mut |entry| {
                if !entry.is_folder && !all.iter().any(|(name, _)| *name == entry.name) {
                    all.push((entry.name, entry.path));
                }
                all.len() <= MANY
            });
            if end != End::All {
                return Err(format!(
                    "Not run. `files` names more than {MANY} files, or more than can be looked at. Name fewer."
                ));
            }
            if all.len() == before && !pattern.contains(['*', '?']) && *pattern != all[0].0 {
                // It can have been there already, by another pattern.
                root.find(pattern).ok().filter(|found| found.is_there).ok_or_else(|| said(place::ABSENT, pattern))?;
            }
        }
        let mut bytes = 0;
        let one = |(name, path): (String, PathBuf)| {
            let about = fs::metadata(&path).map_err(|_| said(UNREACHABLE, &name))?;
            bytes += about.len();
            if bytes > LARGE {
                return Err("Not run. `files` come to more than 1,024 MiB, and a program gets a copy of them. keep_file keeps one copy of a \
                    large file, and run_python and run_cpp read that with `inputs`."
                    .to_owned());
            }
            let hash = self.hash_of(&path).map_err(|_| said(UNREACHABLE, &name))?;
            Ok(Source { name, path, bytes: about.len(), hash })
        };
        all.into_iter().map(one).collect()
    }

    /// Whether a program may leave a file here. What is there already has to be something that the model or Lemma knows.
    pub fn admits(&self, path: &str) -> Result<String, &'static str> {
        let found = self.folder.root.find(path).map_err(|(_, why)| why)?;
        if found.is_folder {
            return Err("Nothing was run. An output has to name a file, and this is a folder.");
        }
        if is_guide(&found.name) {
            return Err("Nothing was run. No program changes LEMMA.md. Use edit_file, and the user decides.");
        }
        Ok(found.name)
    }

    /// Something of these has reached the model through a program.
    pub fn shown(&self, sources: &[Source]) {
        sources.iter().for_each(|one| self.shows(&one.name, Some(&one.hash)));
    }

    /// Puts what a program has left where it belongs: an exact copy of what was kept. It takes the place of an earlier result, also of one
    /// from another conversation, because `is_kept` says that nothing is lost by that.
    pub fn place(
        &self,
        ask: &Ask<'_>,
        path: &str,
        (id, hash, bytes): (&str, &str, u64),
        file: io::Result<fs::File>,
        is_kept: &dyn Fn(&str) -> bool,
    ) -> Placed {
        const THERE: &str = "There is a file with this name that you have not read, or that somebody has changed since. It stays as it is. \
            save_artifact puts the new one elsewhere, or in its place once you have read it.";
        let root = &self.folder.root;
        let come = || -> Result<String, Refusal> {
            let found = root.find(path)?;
            let before = match found.is_there {
                true => Some(sum(&found.path).map_err(|_| UNREACHABLE)?.0),
                false => None,
            };
            if before.as_deref() == Some(hash) {
                return Ok(revision(hash));
            }
            if let Some(hash) = &before {
                let is_left =
                    self.with(|journal| journal.left(&root.shown, &found.name).is_some_and(|(left, _)| left == hash))?;
                if !is_left && !self.workspace.get().has_seen(&found.name, &revision(hash)) && !is_kept(hash) {
                    return Err(("exists", THERE));
                }
            }
            let mut file = file.map_err(|_| UNREACHABLE)?;
            let content = New::Kept(&mut file, id);
            let put = self.with(|journal| journal.put(root, Self::whose(ask), &found, before.as_deref(), content));
            let (hash, _) = put.and_then(|done| done)?;
            let (mut workspace, revision) = (self.workspace.get(), revision(&hash));
            workspace.left(&found.name);
            workspace.saw(&found.name, &revision, (0, 1));
            Ok(revision)
        };
        let came = come().map_err(|(_, why)| why);
        Placed { path: path.to_owned(), artifact: id.to_owned(), bytes, came }
    }

    fn serve(&self, spec: &Spec, arguments: &Map<String, Value>, outcome: Outcome) -> Done {
        let path =
            ["path", "pattern", "text"].into_iter().map(|name| word(arguments, name)).find(|path| !path.is_empty());
        let mut event = json!({"event": "tool", "tool": spec.tool.name, "path": path.unwrap_or_default()});
        if spec.tool.name == "search_files" {
            event["path"] = word(arguments, "text").into();
        }
        let mut different = None;
        let (output, failed, is_work) = match outcome {
            Ok(Told { result, more, is_work, change }) => {
                (event["outcome"], event["more"]) = ("completed".into(), more.into());
                different = change;
                (result.to_string(), false, is_work)
            }
            Err(((code, about), more)) => {
                (event["outcome"], event["why"]) = ("refused".into(), code.into());
                let about = format!("{about} {more}").trim_end().to_owned();
                (json!({"status": "refused", "why": code, "about": about}).to_string(), true, false)
            }
        };
        let event = event.to_string();
        let mut state = lock(&self.state);
        if let Some(change) = different {
            // Nobody has to take them.
            let many = state.changes.len().saturating_sub(7);
            state.changes.drain(..many);
            state.changes.push_back((event.clone(), change));
        }
        let is_known =
            !state.told.insert(hash(format!("{}\n{}\n{output}", spec.tool.name, json!(arguments)).as_bytes()));
        drop(state);
        Done::Served(Reply { event, output, failed, is_work, is_known, picture: None })
    }

    /// What was different in the file that this event is about. Somebody gets to hear that once.
    pub fn take_change(&self, event: &str) -> Option<Change> {
        let mut state = lock(&self.state);
        let at = state.changes.iter().position(|(one, _)| one == event)?;
        state.changes.remove(at).map(|(_, change)| change)
    }

    fn needs_a_yes(spec: &Spec, arguments: &Map<String, Value>) -> bool {
        spec.kind == Kind::Remove
            || ["path", "to"].iter().any(|name| is_guide(word(arguments, name))) && spec.kind.has_effects()
    }
}

fn is_guide(path: &str) -> bool {
    let path = path.replace('\\', "/");
    path.trim_start_matches("./").eq_ignore_ascii_case(GUIDE)
}

/// Whatever goes on after this has to know where.
fn ends(result: &mut Value, end: End, last: &str) {
    match end {
        End::All => {}
        End::Enough => result["next"] = last.into(),
        End::TooMuch => {
            result["about"] =
                "There is far more in here than one look can take in. Name a folder or a narrower pattern.".into();
        }
        End::Cancelled => result["about"] = "This was stopped before its end.".into(),
    }
}

/// The part of a line in which these words are.
fn around(line: &str, words: &str, folds: bool) -> String {
    let line = line.trim();
    if line.len() <= LINE {
        return line.to_owned();
    }
    // Small letters can take another number of bytes than capital ones, so this is only about where to look.
    let at = if folds { line.to_lowercase().find(words) } else { line.find(words) }.unwrap_or(0).min(line.len());
    let start = line.floor_char_boundary(at.saturating_sub(LINE / 3));
    let end = line.floor_char_boundary((start + LINE).min(line.len()));
    let (before, after) = (if start > 0 { "…" } else { "" }, if end < line.len() { "…" } else { "" });
    format!("{before}{}{after}", &line[start..end])
}

fn signs((new, gone): (usize, usize)) -> String {
    format!("+{new} −{gone}")
}

fn letters(trouble: Trouble) -> Refusal {
    match trouble {
        Trouble::Absent => ("no_match", "Nothing was changed. The old text does not occur in this file."),
        Trouble::Ambiguous => (
            "ambiguous",
            "Nothing was changed. The old text occurs more than once. Give more of what stands around it.",
        ),
        Trouble::Crossed => ("invalid", "Nothing was changed. Two of the changes are about the same place."),
        Trouble::Letter(_) => (
            "encoding",
            "Nothing was changed. This file is in windows-1252, which does not have all of these letters. Use others, or ask the user \
                whether it may become UTF-8.",
        ),
    }
}

impl Tools for Desk {
    fn tools(&self) -> Vec<Tool> {
        Self::tools_for(&self.folder, self.permission(), self.compute.as_deref())
    }

    fn knows(&self, name: &str) -> bool {
        own_spec(name).is_some() || name == RUN_FILE.name
    }

    fn has_effects(&self, name: &str) -> bool {
        own_spec(name).is_none_or(|spec| spec.kind.has_effects())
    }

    fn permit(&self, ask: &Ask<'_>) -> Permit {
        let Some(spec) = own_spec(&ask.call.name) else {
            return match &self.compute {
                _ if self.permission() == Permission::ReadOnly => Permit::Refuse(READ_ONLY),
                Some(compute) => compute.permit_file(ask, self),
                None => Permit::Deny,
            };
        };
        let Some(arguments) = spec.read(&ask.call.arguments) else { return Permit::Refuse(UNREADABLE) };
        if spec.kind == Kind::Look {
            return Permit::Allow;
        }
        let workspace = self.workspace.get();
        match (workspace.permission(), workspace.decision(ask)) {
            (Permission::ReadOnly, _) => Permit::Refuse(READ_ONLY),
            _ if spec.kind == Kind::Build => Permit::Allow,
            (_, Some(false)) => Permit::Refuse(REJECTED),
            (_, Some(true)) => Permit::Allow,
            (Permission::Auto, None) if !Self::needs_a_yes(spec, &arguments) => Permit::Allow,
            _ => Permit::Wait,
        }
    }

    fn carry_out(&self, ask: &Ask<'_>, control: &Control) -> Done {
        if !self.folder.root.is_there() {
            let event =
                json!({"event": "tool", "tool": ask.call.name, "path": "", "outcome": "refused", "why": "gone"});
            let output = json!({"status": "refused", "why": "gone", "about": "Nothing was done. The folder of this conversation is not \
                there any more. Tell the user."});
            let (event, output) = (event.to_string(), output.to_string());
            return Done::Served(Reply { event, output, failed: true, is_work: false, is_known: false, picture: None });
        }
        let Some(spec) = own_spec(&ask.call.name) else {
            return self.compute.as_ref().map_or(Done::Never, |compute| compute.carry_file(ask, control, self));
        };
        let Some(arguments) = spec.read(&ask.call.arguments) else { return Done::Never };
        if !is_due(spec.kind.has_effects(), control) || self.permit(ask) != Permit::Allow {
            return Done::Never;
        }
        let outcome = match spec.tool.name {
            "find_files" => self.find(word(&arguments, "pattern"), word(&arguments, "after"), control),
            "search_files" => self.search(&arguments, control),
            "read_file" => self.read(&arguments),
            "write_file" => self.write(ask, &arguments),
            "edit_file" => self.edit(ask, &arguments),
            "move_file" => self.shift(ask, &arguments),
            "delete_file" => self.delete(ask, &arguments),
            "keep_file" => self.keep(&arguments, control),
            _ => self.save(ask, &arguments, control),
        };
        self.serve(spec, &arguments, outcome)
    }

    /// Lemma has ended in the middle of a change. What the file is now says whether it has happened.
    fn settle(&self, ask: &Ask<'_>, control: &Control) -> Done {
        let Whose { run, operation } = Self::whose(ask);
        let root = &self.folder.root;
        let is_clear = self.with(|journal| journal.settle(root, run, operation)) == Ok(true);
        let Some(spec) = own_spec(&ask.call.name) else {
            return self.compute.as_ref().map_or(Done::Open, |compute| compute.settle_file(ask, control, self));
        };
        let arguments = spec.read(&ask.call.arguments).unwrap_or_default();
        let steps = self.with(|journal| journal.of(run, operation)).unwrap_or_default();
        // What the model knew of it can be another file by now, and reading it is cheap.
        ["path", "to"].iter().for_each(|name| self.workspace.get().left(word(&arguments, name)));
        let wanted = steps.iter().rfind(|step| step.act != journal::Act::Folder);
        let has_happened = wanted.or(steps.last()).is_some_and(|step| step.state == journal::State::Done);
        let outcome = match (is_clear, has_happened) {
            (true, true) => told(
                json!({"path": word(&arguments, "path"), "status": "done", "about": "Lemma was interrupted right after this. Read the file again \
                    before you change it."}),
                "done before Lemma was interrupted",
                true,
            ),
            (true, false) => {
                no(("interrupted", "Nothing was changed. Lemma was interrupted before this could happen."))
            }
            _ => no((
                "interrupted",
                "Lemma was interrupted, and nobody knows whether this has happened. Read the file before anything else.",
            )),
        };
        self.serve(spec, &arguments, outcome)
    }

    fn ask(&self, ask: &Ask<'_>, others: &VecDeque<Call>) -> Option<String> {
        if own_spec(&ask.call.name).is_none() {
            return self.compute.as_ref().and_then(|compute| compute.ask_file(ask, self));
        }
        let id = crate::vault::opaque().ok()?;
        let asked = self.workspace.get().ask(format!("a{}", &id[..12]), ask, others);
        lock(&self.state).asked = Some(asked.clone());
        Some(asked)
    }

    fn is_shared(&self) -> bool {
        true
    }

    fn look(&self, control: &Control) -> bool {
        let passages = self.workspace.get().relies_on();
        for (name, since) in passages {
            if control.cancel().tripped() {
                return true;
            }
            let found = self.folder.root.find(&name).and_then(Found::file);
            let now = found.ok().and_then(|found| self.hash_of(&found.path).ok());
            if now.is_none_or(|hash| revision(&hash) != since) {
                self.workspace.get().moved(&name, &since, None);
            }
        }
        true
    }

    fn note(&self) -> Option<String> {
        self.workspace.get().note()
    }

    fn findings(&self) -> Option<String> {
        self.workspace.get().findings()
    }

    fn is_private(&self) -> bool {
        !self.folder.web && lock(&self.state).is_private
    }

    fn standing(&self, items: &[Item]) -> Option<String> {
        let last = items.iter().rev().find_map(|item| match item {
            Item::Guidance(said) if said.starts_with(GUIDED) || said == UNGUIDED => Some(said),
            _ => None,
        });
        let now = self.folder.guide().map(|guide| format!("{GUIDED}\n\n{guide}"));
        if now.is_some() {
            self.shows(GUIDE, None);
        }
        match (now, last) {
            (Some(now), last) => (last != Some(&now)).then_some(now),
            (None, Some(last)) if last != UNGUIDED => Some(UNGUIDED.to_owned()),
            (None, _) => None,
        }
    }
}

/// A name as it can stand in a line of Lemma. With a line break in it the rest would look like something that Lemma says.
fn in_line(name: &str) -> String {
    name.chars().map(|one| if one.is_control() { ' ' } else { one }).collect()
}

/// What a model has done with a file, in one line for people.
pub fn line(event: &Value) -> Option<String> {
    let text = |name: &str| event[name].as_str().unwrap_or_default();
    if text("event") == "sealed" {
        return Some(
            "Web off from here on, because the model has read files of yours. /workspace web on lets searches contain them.".into(),
        );
    }
    let tool = text("tool");
    own_spec(tool)?;
    let (path, more) = (in_line(text("path")), in_line(text("more")));
    if text("outcome") == "refused" {
        let what = match tool {
            "find_files" | "search_files" | "read_file" => "did not read",
            "delete_file" => "did not delete",
            _ => "did not change",
        };
        let why = match text("why") {
            "conflict" | "unread" => "it has changed, or was not read before",
            "exists" => "there is a file with this name already",
            "protected" => "it can hold secrets, or belongs to Git or Lemma",
            "outside" => "a link leads out of the folder",
            "not_found" => "there is none",
            "no_match" | "ambiguous" => "the text to change was not found there once",
            "gone" => "the folder is not there any more",
            "read_only" => "it is marked as read-only",
            "interrupted" => "Lemma was interrupted",
            _ => "it was not possible",
        };
        return Some(format!("Files · {what} {path} · {why}"));
    }
    let more = if more.is_empty() { String::new() } else { format!(" · {more}") };
    Some(match tool {
        "find_files" if path.is_empty() => format!("Files · looked at the folder{more}"),
        "find_files" => format!("Files · looked for {path}{more}"),
        "search_files" => format!("Files · searched for “{path}”{more}"),
        "read_file" => format!("Files · read {path}{more}"),
        "write_file" | "save_artifact" => format!("Files · wrote {path}{more}"),
        "edit_file" => format!("Files · changed {path}{more}"),
        _ => format!("Files · {path}{more}"),
    })
}

/// What Lemma can show of a file as it was or is, for whoever looks at what has changed. Nothing if that is no text.
pub fn readable(path: &Path) -> Option<String> {
    let is_short = fs::metadata(path).is_ok_and(|about| about.len() <= TEXT);
    is_short.then(|| fs::read(path).ok()).flatten().and_then(|bytes| Some(Content::read(&bytes)?.text().into_owned()))
}

/// What a call would do, for whoever has to agree: what comes after "wants to", and what it would write.
pub fn preview(root: &Root, tool: &str, arguments: &Value) -> (String, Option<Change>) {
    let text = |name: &str| arguments[name].as_str().unwrap_or_default();
    let path = text("path");
    let there = root.find(path).ok().filter(|found| found.is_there);
    let now = || there.as_ref().and_then(|found| readable(&found.path));
    let differs = |old: &str, new: &str| Some(Change::new(path, &compare(old, new)));
    let name = in_line(path);
    match tool {
        "write_file" if path.ends_with(['/', '\\']) => (format!("make the folder {name}"), None),
        "write_file" => match now() {
            Some(old) => (format!("change {name}"), differs(&old, text("text"))),
            None if there.is_some() => (format!("replace all of {name}"), differs("", text("text"))),
            None => (format!("write {name}"), differs("", text("text")).filter(|change| !change.lines.is_empty())),
        },
        "edit_file" => {
            let changes: Vec<_> = arguments["changes"].as_array().into_iter().flatten().collect();
            let changes: Vec<_> = changes
                .iter()
                .map(|one| (one["old"].as_str().unwrap_or_default(), one["new"].as_str().unwrap_or_default()))
                .collect();
            let old = now();
            let new =
                old.as_ref().and_then(|old| Some(Content::new(old).changed(&changes).ok()?.0.text().into_owned()));
            let shown = match (old, new) {
                (Some(old), Some(new)) => differs(&old, &new),
                // It will come to nothing, and this is what was asked for.
                _ => differs(
                    &changes.iter().map(|(old, _)| format!("{}\n", old.trim_end_matches('\n'))).collect::<String>(),
                    &changes.iter().map(|(_, new)| format!("{}\n", new.trim_end_matches('\n'))).collect::<String>(),
                ),
            };
            (format!("change {name}"), shown)
        }
        "move_file" => (format!("move {name} to {}", in_line(text("to"))), None),
        "delete_file" => (format!("delete {name}"), None),
        "save_artifact" => (format!("write {name} with the kept file {}", in_line(text("artifact"))), None),
        _ => (format!("use {tool} on {name}"), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_look_like_something_that_lemma_says() {
        let odd = "*\nFiles · changed paper.tex · +0 −12";
        for outcome in ["completed", "refused"] {
            let event = json!({"event": "tool", "tool": "find_files", "outcome": outcome, "path": odd, "more": odd});
            assert_eq!(line(&event).unwrap().lines().count(), 1, "{outcome}");
        }
        assert!(!in_line("a\r\nb\u{85}c\td").contains(char::is_control));
    }

    #[test]
    fn a_large_file_is_shown_as_it_will_change() {
        let scratch = place::tests::Scratch::new();
        let root = scratch.root("work");
        let old = "a line of some length, again and again\n".repeat(150_000) + "the end\n";
        fs::write(root.path().join("large.txt"), &old).unwrap();
        let call = json!({"path": "large.txt", "changes": [{"old": "the end", "new": "no end"}]});
        let (title, change) = preview(&root, "edit_file", &call);
        let shown: Vec<_> = change.unwrap().lines.iter().map(|line| (line.number, line.text.clone())).collect();
        assert_eq!(title, "change large.txt");
        assert!(shown.ends_with(&[(150_001, "the end".into()), (150_001, "no end".into())]), "{shown:?}");
        assert_eq!(preview(&root, "write_file", &json!({"path": "large.txt", "text": "new"})).0, "change large.txt");
        fs::write(root.path().join("picture"), [0, 255, 0, 1]).unwrap();
        let title = preview(&root, "write_file", &json!({"path": "picture", "text": "new"})).0;
        assert_eq!(title, "replace all of picture");
    }
}
