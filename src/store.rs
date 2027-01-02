//! Saved conversations: one SQLite file for each application, and nothing in it that could pay for anything.
//!
//! Every conversation and every run says who pays for it. What somebody else may see or do is for the caller to decide.
//! Every function is at most one short transaction. None of them waits for a provider, a person or a pipe.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::attempt;
use crate::cancel::lock;
use crate::context::{self, Frame, NOTE, RECALL};
use crate::engine::{
    Conversation, Dispatch, Draft, Fate, Item, Limits, Mood, Origin, REPORT, Settled, Tool, Usage, Work,
};
use crate::os;
use crate::picture::{self, Media, Picture};
use crate::price;
use crate::provider::Traits;
use crate::turn::{Bound, Reason};
use crate::vault::{self, MOMENT, opaque};
use crate::web::{Counts, Research};
use crate::workspace::{self, Workspace};

pub mod helpers;

use helpers::{FAMILY, HELPING, helping};

/// Each step leads from one version of the schema to the next. What has been released never changes.
const MIGRATIONS: [&str; 8] = [
    include_str!("store/1.sql"),
    include_str!("store/2.sql"),
    include_str!("store/3.sql"),
    include_str!("store/4.sql"),
    include_str!("store/5.sql"),
    include_str!("store/6.sql"),
    include_str!("store/7.sql"),
    include_str!("store/8.sql"),
];
/// Marks the file as one of Lemma's.
const APPLICATION: i64 = 0x4c45_4d41;
/// How much of the end of a history is read for the next request at most, in bytes. What a window leaves in is less.
const HISTORY_BYTES: usize = 4 * 1024 * 1024;
const TITLE: usize = 60;
const FILE: &str = "conversations.db";

/// Why something did not work, as a code.
pub type Refusal = &'static str;

/// Reads the time of day, in milliseconds since 1970.
pub type Wall = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn wall() -> Wall {
    Arc::new(|| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        now.map_or(0, |time| time.as_millis() as i64)
    })
}

pub struct Store {
    /// The file as it was before this has brought it up to date.
    kept: Option<PathBuf>,
    db: Connection,
    /// Missing if this is only in memory.
    directory: Option<PathBuf>,
    wall: Wall,
    recovers: bool,
    /// Whether a run says when things have happened and how long it has taken.
    times: bool,
}

/// Who and what a conversation stays with. Only the user of a host can say that somebody else pays from now on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Party {
    pub payer: String,
    pub auth: Option<String>,
    pub provider: String,
    pub model: String,
    /// The model's name for people.
    pub label: String,
    /// What the provider said that the model can do, if it did.
    pub traits: Option<Traits>,
}

#[derive(Clone, Debug)]
pub struct Saved {
    key: i64,
    pub id: String,
    pub party: Party,
    pub effort: Option<String>,
    pub title: String,
    pub updated: i64,
    pub revision: i64,
    /// Where its last question works, if a host has said that.
    pub project: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Waits until somebody sends it.
    Held,
    /// Follows by itself once the run before it has come to a good end.
    Queued,
    Active,
    Paused,
    Finished,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Queued => "queued",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Finished => "finished",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub key: i64,
    pub id: String,
    pub conversation: String,
    /// Who pays for it. This never changes once it has begun, whoever pays for what comes later.
    pub payer: String,
    /// How that is paid.
    pub auth: Option<String>,
    pub submission: String,
    pub prompt: String,
    pub request: String,
    pub status: Status,
    pub reason: Option<String>,
    pub code: Option<String>,
    pub persist: bool,
    /// The provider itself keeps the model at it. Nothing is known about a question that has not begun.
    pub is_native: bool,
    pub limits: Limits,
    pub seq: i64,
    pub amendments: u32,
    pub deadline: Option<i64>,
    generation: i64,
}

/// What came of a command that somebody has given under a name of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub id: String,
    /// Everything that was asked for.
    pub request: String,
    pub outcome: String,
}

/// What has come up while a run goes on, and has not led to anything else yet.
#[derive(Default)]
pub struct News<'a> {
    pub events: &'a [String],
    pub amendments: &'a [String],
    /// These are to follow the run.
    pub questions: &'a [Question<'a>],
    /// These are not to follow it any more, and nothing is left of them. Whatever has begun is none of them.
    pub dropped: &'a [String],
    pub persist: Option<bool>,
    /// What Persist may use, if it has been on.
    pub limits: Option<Limits>,
    pub is_stopping: bool,
    pub receipts: &'a [Receipt],
}

/// A question as somebody asks it.
pub struct Question<'a> {
    pub submission: &'a str,
    pub request: &'a str,
    pub prompt: &'a str,
    pub persist: bool,
    pub limits: Limits,
}

/// Where a question belongs.
pub enum Place<'a> {
    /// A conversation that begins with it, under an ID from [`Store::fresh`].
    New(&'a Party, &'a str),
    In(&'a Saved),
}

/// The right to change a run, for as long as nobody else gets it.
#[derive(Clone, Copy, Debug)]
pub struct Owned {
    pub run: i64,
    generation: i64,
    /// The time when this began, as the run sees it.
    pub since: i64,
    pub active: i64,
    pub deadline: Option<i64>,
}

/// What a run leaves behind at one moment.
pub struct Change<'a> {
    pub items: &'a [Item],
    pub mood: Mood,
    pub frame: &'a Frame,
    pub work: &'a Work,
    pub deadline: Option<i64>,
    pub now: i64,
    pub active: i64,
    pub settled: Option<&'a Settled>,
    pub sends: Option<Dispatch>,
    pub ends: Option<End<'a>>,
    /// Runs whose result is in these items.
    pub told: &'a [i64],
}

pub struct End<'a> {
    pub status: Status,
    pub reason: &'a str,
    pub code: Option<&'a str>,
    pub detail: Option<&'a str>,
    pub evidence: Option<&'a str>,
}

/// How many requests somebody allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Of(u32),
    /// As many as it takes. Everything else that ends a question still does.
    Unlimited,
}

impl Count {
    /// How programs say that there is no limit.
    pub const UNLIMITED: &str = "unlimited";

    pub fn most(self) -> Option<u32> {
        if let Self::Of(most) = self { Some(most) } else { None }
    }
}

impl From<Option<u32>> for Count {
    fn from(most: Option<u32>) -> Self {
        most.map_or(Self::Unlimited, Self::Of)
    }
}

impl Serialize for Count {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Of(most) => to.serialize_u32(*most),
            Self::Unlimited => to.serialize_str(Self::UNLIMITED),
        }
    }
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Said {
            Of(u32),
            Word(String),
        }
        match Said::deserialize(from)? {
            Said::Of(most) => Ok(Self::Of(most)),
            Said::Word(word) if word == Self::UNLIMITED => Ok(Self::Unlimited),
            Said::Word(_) => Err(serde::de::Error::custom("no count")),
        }
    }
}

/// What a question may use in addition to what it has used and may still use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct More {
    pub requests: Option<Count>,
    pub time: Option<Duration>,
    pub cost: Option<i64>,
}

/// Work on a question that has no answer, as [`Draft`] describes it.
#[derive(Debug, PartialEq, Eq)]
pub struct Drafted {
    pub prompt: String,
    pub draft: Draft,
    pub text: String,
}

/// What a run needs to go on.
pub struct Reopened {
    pub owned: Owned,
    pub conversation: Conversation,
    pub work: Work,
    pub limits: Limits,
    /// Additions to the question that no request has contained so far.
    pub amendments: Vec<String>,
    /// Until when this may go on alone.
    pub consent: Option<i64>,
}

/// One event of a run, as JSON without its place.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub run: String,
    pub seq: i64,
    pub body: String,
}

/// The request whose response an item is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lookup {
    pub time: i64,
    pub run: String,
    pub request: u32,
}

/// What was used, as far as anybody knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub runs: i64,
    /// Requests that left, or may have.
    pub requests: i64,
    pub attempts: i64,
    pub checks: i64,
    /// Milliseconds of work.
    pub active: i64,
    pub input: i64,
    pub cached: i64,
    pub written: i64,
    pub output: i64,
    pub reasoning: i64,
    /// Requests without a known end.
    pub unresolved: i64,
    /// Requests whose tokens nobody knows. The numbers above are without them.
    pub unknown: i64,
    /// Requests that said how much they used, but not how much of that was cached, went into a cache or was reasoning.
    pub unknown_cached: i64,
    pub unknown_written: i64,
    pub unknown_reasoning: i64,
    /// Money, if there are prices: what is settled, what is reserved, and what goes beyond the limit.
    pub cost: i64,
    pub reserved: i64,
    pub overrun: i64,
    /// Requests of which nobody knows what they have cost, not even how much at most.
    pub unpriced: i64,
    /// Whether any of the requests has or had a price, or a limit for one.
    pub is_priced: bool,
    /// How often a provider has looked around in public.
    pub looked: Counts,
    /// Requests that could do that and have no known end, so there can have been more than what they have reported.
    pub unknown_looks: i64,
}

/// The sums of what [`Counts`] counts, in its order.
const LOOKED: &str = "total(looked ->> 'searches'), total(looked ->> 'queries'), total(looked ->> 'pages'), \
    total(looked ->> 'finds'), total(looked ->> 'failed'), total(looked ->> 'others'), \
    total(web <> 'off' AND state IN ('sent', 'unknown'))";

fn refusal(error: rusqlite::Error) -> Refusal {
    if error.sqlite_error().is_some_and(|error| error.extended_code.get() == SQLITE_CONSTRAINT_UNIQUE) {
        // Another process was faster with the same thing. Whoever tries again finds it.
        return "history_busy";
    }
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "history_busy",
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => "history_damaged",
        Some(ErrorCode::DiskFull) => "history_full",
        _ => "history_unavailable",
    }
}

/// What nobody but Lemma writes can still be unreadable.
fn damaged<E>(_: E) -> Refusal {
    "history_damaged"
}

/// Who pays for a run. One that says nothing about it is for whoever pays for the conversation by now.
macro_rules! pays {
    () => {
        "coalesce(CASE WHEN json_valid(work) THEN json_extract(work, '$.payer') END, conversation.payer)"
    };
}
const PAYS: &str = pays!();
/// The conversations that somebody has begun, without those of helpers.
const OWN: &str = "NOT EXISTS (SELECT 1 FROM helper WHERE helper.conversation = conversation.key)";
/// Where the last question of a conversation was asked. One that has not begun says nothing.
const SAVED: &str = "key, id, payer, auth, provider, model, label, effort, title, updated, revision, traits, \
    (SELECT CASE WHEN json_valid(work) THEN json_extract(work, '$.workspace.project') END FROM run \
    WHERE run.conversation = conversation.key AND work IS NOT NULL ORDER BY run.key DESC LIMIT 1)";

fn saved(row: &Row<'_>) -> rusqlite::Result<Saved> {
    Ok(Saved {
        key: row.get(0)?,
        id: row.get(1)?,
        party: Party {
            payer: row.get(2)?,
            auth: row.get(3)?,
            provider: row.get(4)?,
            model: row.get(5)?,
            label: row.get(6)?,
            // Without them the model is only known by its name.
            traits: row.get::<_, Option<String>>(11)?.and_then(|traits| serde_json::from_str(&traits).ok()),
        },
        effort: row.get(7)?,
        title: row.get(8)?,
        updated: row.get(9)?,
        revision: row.get(10)?,
        project: row.get(12)?,
    })
}

const RUN: &str = concat!(
    "run.key, run.id, conversation.id, prompt, request, status, reason, code, persist, \
    CASE WHEN unlimited = 0 THEN max_requests END, max_time, seq, amendments, generation, ",
    pays!(),
    ", submission, deadline, cap, \
    coalesce(CASE WHEN json_valid(work) THEN json_extract(work, '$.is_native') END, 0), \
    coalesce(CASE WHEN json_valid(work) THEN json_extract(work, '$.auth') END, conversation.auth) FROM run JOIN conversation ON conversation.key = run.conversation"
);

fn run(row: &Row<'_>) -> rusqlite::Result<Run> {
    let status = match row.get_ref(5)?.as_str()? {
        "held" => Status::Held,
        "queued" => Status::Queued,
        "active" => Status::Active,
        "paused" => Status::Paused,
        _ => Status::Finished,
    };
    let time = row.get::<_, Option<i64>>(10)?.map(|time| Duration::from_millis(time.unsigned_abs()));
    Ok(Run {
        key: row.get(0)?,
        id: row.get(1)?,
        conversation: row.get(2)?,
        payer: row.get(14)?,
        auth: row.get(19)?,
        submission: row.get(15)?,
        prompt: row.get(3)?,
        request: row.get(4)?,
        status,
        reason: row.get(6)?,
        code: row.get(7)?,
        persist: row.get(8)?,
        is_native: row.get(18)?,
        limits: Limits { requests: row.get(9)?, time, cost: row.get(17)? },
        seq: row.get(11)?,
        amendments: row.get(12)?,
        deadline: row.get(16)?,
        generation: row.get(13)?,
    })
}

const ITEM: &str = "number, kind, call, body, kind = 'result' AND EXISTS (SELECT 1 FROM failure \
    WHERE failure.conversation = item.conversation AND failure.number = item.number), media, width, height, hash, \
    conversation FROM item LEFT JOIN picture USING (conversation, number)";

/// The picture that belongs to an item. Only the latest come with what they show, because nobody gets to see the others.
fn kept_picture(db: &Connection, row: &Row<'_>, left: &mut usize) -> Result<Option<Arc<Picture>>, Refusal> {
    let Some(media) = row.get::<_, Option<String>>(5).map_err(refusal)? else { return Ok(None) };
    let media = Media::named(&media).ok_or("history_damaged")?;
    let side = |index| row.get::<_, u32>(index).map_err(refusal);
    let (width, height) = (side(6)?, side(7)?);
    let hash: String = row.get(8).map_err(refusal)?;
    if *left == 0 {
        return Ok(Some(Arc::new(Picture { media, width, height, hash, data: String::new() })));
    }
    *left -= 1;
    let at = [row.get::<_, i64>(9).map_err(refusal)?, row.get(0).map_err(refusal)?];
    let sql = "SELECT data FROM picture WHERE conversation = ?1 AND number = ?2";
    let body: Vec<u8> = db.query_row(sql, at, |row| row.get(0)).map_err(refusal)?;
    Picture::kept(media, (width, height), hash, &body).map(Arc::new).map(Some).ok_or("history_damaged")
}

fn item(row: &Row<'_>, tools: &[Tool], picture: Option<Arc<Picture>>) -> Result<(u64, Item), Refusal> {
    let number = row.get::<_, i64>(0).map_err(refusal)?.unsigned_abs();
    let body: String = row.get(3).map_err(refusal)?;
    let item = match row.get_ref(1).map_err(refusal)?.as_str().map_err(damaged)? {
        "user" => Item::User(body),
        "guidance" => Item::Guidance(body),
        "offer" => Item::Offer(offered(&body, tools)?),
        "model" => Item::Model(serde_json::from_str::<Vec<Box<RawValue>>>(&body).map_err(damaged)?),
        _ => {
            let (call, failed) = (row.get(2).map_err(refusal)?, row.get(4).map_err(refusal)?);
            Item::Result { call, output: body, failed, picture }
        }
    };
    Ok((number, item))
}

fn name(kind: char) -> Result<String, Refusal> {
    let id = opaque().map_err(|_| "history_unavailable")?;
    Ok(format!("{kind}{}", &id[..12]))
}

/// The beginning of a question, on one line.
fn title(prompt: &str) -> String {
    let mut words = String::new();
    for word in prompt.split_whitespace() {
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(word);
        if words.len() > TITLE {
            let end = words.floor_char_boundary(TITLE);
            return words[..end].trim_end().to_owned() + "…";
        }
    }
    words
}

/// Nobody else can work on a conversation until this is dropped, even if this process dies. Its file has room to say that
/// somebody has stopped a run. The store can be busy for longer than this process lives, and nobody waits for that file. What
/// is only in memory needs none.
pub struct Held(Mutex<(Option<File>, Vec<i64>)>);

impl Held {
    /// Notes that somebody has stopped this run, too. If not even that works, at least this process knows it.
    pub fn stop(&self, run: i64) {
        let (file, stopped) = &mut *lock(&self.0);
        if !stopped.contains(&run) {
            stopped.push(run);
        }
        if let Some(file) = file {
            let _ = file.seek(SeekFrom::End(0)).and_then(|_| file.write_all(&run.to_be_bytes()));
        }
    }

    /// Makes sure that the note outlives the computer as well. Only for when the store has not taken it.
    pub fn sync(&self) {
        let _ = lock(&self.0).0.as_ref().map(File::sync_data);
    }

    /// If nobody can tell which runs the note is about, it is about this one.
    fn has_stopped(&self, run: i64) -> std::io::Result<bool> {
        let (file, stopped) = &mut *lock(&self.0);
        let mut note = Vec::new();
        let Some(file) = file else { return Ok(stopped.contains(&run)) };
        file.rewind()?;
        file.read_to_end(&mut note)?;
        let (runs, rest) = note.as_chunks();
        Ok(stopped.contains(&run) || runs.contains(&run.to_be_bytes()) || !rest.is_empty())
    }

    /// Throws away a note that nobody can read, once it has counted.
    fn mend(&self) {
        let Some(file) = &lock(&self.0).0 else { return };
        if file.metadata().is_ok_and(|note| note.len() % 8 != 0) {
            let _ = file.set_len(0);
        }
    }
}

impl Store {
    /// Opens the conversations of one application, and creates the file if there is none yet. A file that this version
    /// cannot read stays exactly as it is.
    pub fn open(home: &Path, scope: &str, wall: Wall) -> Result<Self, Refusal> {
        let directory = home.join(scope);
        private(&directory).map_err(|_| "history_unavailable")?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut db = Connection::open_with_flags(directory.join(FILE), flags).map_err(refusal)?;
        let kept = prepare(&mut db, scope, Some(&directory))?;
        Ok(Self { kept, db, directory: Some(directory), wall, recovers: false, times: false })
    }

    /// The same for a question that nobody wants to have saved. Nothing of it gets to a disk, and it is gone with this.
    pub fn in_memory(scope: &str, wall: Wall) -> Result<Self, Refusal> {
        let mut db = Connection::open_in_memory().map_err(refusal)?;
        let kept = prepare(&mut db, scope, None)?;
        Ok(Self { kept, db, directory: None, wall, recovers: false, times: false })
    }

    /// Where the file is as it was, if this has just brought it up to date. An earlier version of Lemma can only read
    /// that one.
    pub fn kept(&self) -> Option<&Path> {
        self.kept.as_deref()
    }

    /// Every file that has been kept like that. What is deleted here is still in there.
    pub fn copies(&self) -> Vec<PathBuf> {
        let is_copy = |name: &str| {
            let version = name.strip_prefix("conversations.v").and_then(|name| name.strip_suffix(".db"));
            [PART, READY].contains(&name)
                || version.is_some_and(|version| version.starts_with(|digit: char| digit.is_ascii_digit()))
        };
        let files = self.directory.iter().filter_map(|directory| fs::read_dir(directory).ok()).flatten().flatten();
        let mut copies: Vec<_> =
            files.filter(|file| file.file_name().to_str().is_some_and(is_copy)).map(|file| file.path()).collect();
        copies.sort();
        copies
    }

    /// From here on a question whose request has brought nothing, or that has reached a limit, stays open. For whoever
    /// can deal with that.
    pub fn recovering(self) -> Self {
        Self { recovers: true, ..self }
    }

    pub fn recovers(&self) -> bool {
        self.recovers
    }

    /// From here on a run says when it was asked and when its answer began, and at its end how long it was worked on.
    pub fn telling_times(self) -> Self {
        Self { times: true, ..self }
    }

    pub fn tells_times(&self) -> bool {
        self.times
    }

    /// Whether there is anything to open. Looking for it leaves nothing behind.
    pub fn exists(home: &Path, scope: &str) -> bool {
        home.join(scope).join(FILE).exists()
    }

    /// Leaves a single file behind, unless another process still uses it. This is for the end of a process.
    pub fn close(&mut self) {
        if let Ok(nothing) = Connection::open_in_memory() {
            self.db = nothing;
        }
    }

    pub fn wall(&self) -> &Wall {
        &self.wall
    }

    /// The ID for a new conversation, and the [hold](Self::hold) on it.
    pub fn fresh(&self) -> Result<(String, Arc<Held>), Refusal> {
        let id = name('c')?;
        let held = self.hold(&id)?;
        Ok((id, held))
    }

    /// Keeps every other process from working on a conversation until this is dropped, even if this process dies.
    pub fn hold(&self, conversation: &str) -> Result<Arc<Held>, Refusal> {
        let Some(directory) = &self.directory else { return Ok(Arc::new(Held(Mutex::default()))) };
        let path = directory.join("open").join(conversation);
        let file = vault::lock(&path, Duration::ZERO).map_err(|error| match error.kind() {
            std::io::ErrorKind::TimedOut => "conversation_busy",
            _ => "history_unavailable",
        })?;
        Ok(Arc::new(Held(Mutex::new((Some(file), Vec::new())))))
    }

    /// Waits for its turn to write. What time it is only counts from then on.
    fn write(&mut self) -> Result<(Transaction<'_>, i64), Refusal> {
        let transaction = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(refusal)?;
        Ok((transaction, (self.wall)()))
    }

    /// The newest conversations with this provider, or with any. Returns no question and no answer. `before` is the
    /// last one of the page before.
    pub fn list(&self, provider: Option<&str>, before: Option<&str>, limit: u32) -> Result<Vec<Saved>, Refusal> {
        let sql = format!(
            "SELECT {SAVED} FROM conversation WHERE (?1 IS NULL OR provider = ?1) AND (?2 IS NULL OR (updated, key) < \
                (SELECT updated, key FROM conversation WHERE id = ?2)) AND {OWN} ORDER BY updated DESC, key DESC LIMIT ?3"
        );
        let list = self.db.prepare(&sql).and_then(|mut list| {
            list.query_map(params![provider, before, limit], saved)?.collect::<rusqlite::Result<Vec<_>>>()
        });
        list.map_err(refusal)
    }

    /// Finds a conversation, whoever pays for it.
    pub fn find(&self, id: &str) -> Result<Saved, Refusal> {
        let sql = format!("SELECT {SAVED} FROM conversation WHERE id = ?1 AND {OWN}");
        self.db.query_row(&sql, [id], saved).optional().map_err(refusal)?.ok_or("unknown_conversation")
    }

    /// Whether there is anything under this ID, also one that nobody but a helper has worked in.
    pub fn has(&self, id: &str) -> Result<bool, Refusal> {
        let sql = "SELECT EXISTS (SELECT 1 FROM conversation WHERE id = ?1)";
        self.db.query_row(sql, [id], |row| row.get(0)).map_err(refusal)
    }

    pub fn run(&self, id: &str) -> Result<Run, Refusal> {
        self.one("run.id = ?1", id)?.ok_or("unknown_run")
    }

    /// The run that this submission has led to before, if it has.
    pub fn submitted(&self, submission: &str) -> Result<Option<Run>, Refusal> {
        self.one("submission = ?1", submission)
    }

    fn one(&self, which: &str, value: &str) -> Result<Option<Run>, Refusal> {
        self.db.query_row(&format!("SELECT {RUN} WHERE {which}"), [value], run).optional().map_err(refusal)
    }

    /// The runs of a conversation that have not ended, oldest first.
    pub fn unfinished(&self, conversation: &Saved) -> Result<Vec<Run>, Refusal> {
        let sql = format!("SELECT {RUN} WHERE run.conversation = ?1 AND status <> 'finished' ORDER BY run.key");
        let list = self
            .db
            .prepare(&sql)
            .and_then(|mut list| list.query_map([conversation.key], run)?.collect::<rusqlite::Result<Vec<_>>>());
        list.map_err(refusal)
    }

    /// The last run of a conversation that has begun.
    pub fn latest(&self, conversation: &Saved) -> Result<Option<Run>, Refusal> {
        let sql = format!(
            "SELECT {RUN} WHERE run.conversation = ?1 AND status NOT IN ('held', 'queued') ORDER BY run.key DESC LIMIT 1"
        );
        let found = self.db.query_row(&sql, [conversation.key], run).optional();
        found.map_err(refusal)
    }

    /// Saves a question for later. Nothing about it is sent before somebody or something [begins](Self::begin) it.
    pub fn queue(&mut self, conversation: &Saved, question: &Question<'_>, status: Status) -> Result<String, Refusal> {
        let (transaction, now) = self.write()?;
        let (_, id) = insert(&transaction, conversation.key, question, status, now)?;
        transaction.commit().map_err(refusal)?;
        Ok(id)
    }

    /// Accepts a question and everything that belongs to it, or nothing at all. The work has not begun then, but nobody
    /// has to ask again.
    pub fn accept(
        &mut self,
        place: Place<'_>,
        effort: Option<&str>,
        question: &Question<'_>,
        history: &Conversation,
        work: &Work,
    ) -> Result<(Saved, Run, Owned), Refusal> {
        let (transaction, now) = self.write()?;
        let conversation = match place {
            Place::In(saved) => {
                if let Some(payer) = &work.payer {
                    hand_over(&transaction, saved.key, payer)?;
                }
                if let Some(auth) = &work.auth {
                    // What was paid in another way before stays like that.
                    let sql = "UPDATE run SET work = json_set(work, '$.auth', conversation.auth) FROM conversation \
                        WHERE run.conversation = ?1 AND conversation.key = ?1 AND conversation.auth <> ?2 \
                        AND json_valid(work) AND json_extract(work, '$.auth') IS NULL";
                    transaction.execute(sql, params![saved.key, auth]).map_err(refusal)?;
                    let sql = "UPDATE conversation SET auth = ?2 WHERE key = ?1";
                    transaction.execute(sql, params![saved.key, auth]).map_err(refusal)?;
                }
                saved.key
            }
            Place::New(party, id) => {
                let Party { payer, auth, provider, model, label, traits } = party;
                let traits = traits.as_ref().map(|traits| serde_json::to_string(traits).expect("plain data"));
                let sql = "INSERT INTO conversation (id, payer, auth, provider, model, label, title, created, \
                    updated, traits, sealed) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, 0)";
                let values = params![id, payer, auth, provider, model, label, title(question.prompt), now, traits];
                transaction.execute(sql, values).map_err(refusal)?;
                transaction.last_insert_rowid()
            }
        };
        let (key, _) = insert(&transaction, conversation, question, Status::Queued, now)?;
        let owned = begin(&transaction, key, effort, history, work, now)?;
        let sql = format!("SELECT {RUN} WHERE run.key = ?1");
        let run = transaction.query_row(&sql, [key], run).map_err(refusal)?;
        let sql = format!("SELECT {SAVED} FROM conversation WHERE key = ?1");
        let saved = transaction.query_row(&sql, [conversation], saved).map_err(refusal)?;
        transaction.commit().map_err(refusal)?;
        Ok((saved, run, owned))
    }

    /// Begins with a question that was saved before.
    pub fn begin(
        &mut self,
        run: &Run,
        effort: Option<&str>,
        history: &Conversation,
        work: &Work,
        receipt: Option<&Receipt>,
    ) -> Result<Owned, Refusal> {
        let (transaction, now) = self.write()?;
        let owned = begin(&transaction, run.key, effort, history, work, now)?;
        receive(&transaction, run.key, receipt)?;
        transaction.commit().map_err(refusal)?;
        Ok(owned)
    }

    /// Adds what has happened since the last time, and nothing if any of it cannot be added. Returns the number of the
    /// last event.
    pub fn keep(&mut self, owned: &Owned, change: &Change<'_>, events: &[String]) -> Result<i64, Refusal> {
        let recovers = self.recovers;
        let (transaction, _) = self.write()?;
        let conversation = still(&transaction, owned)?;
        if let Some(settled) = change.settled {
            settle(&transaction, owned.run, settled, change.now)?;
        }
        append(&transaction, conversation, change.items)?;
        helpers::tell(&transaction, owned.run, change.told, change.now)?;
        if let Some(sends) = change.sends {
            dispatch(&transaction, owned.run, conversation, &sends, change.now)?;
        }
        let seq = publish(&transaction, owned.run, events)?;
        let (_, checks, attempts) = change.work.counts();
        let work = serde_json::to_string(change.work).expect("plain data");
        // Whoever turns Persist on or off keeps that at once, so what this step knows about it can be out of date. An end
        // never moves away.
        let sql = "UPDATE run SET work = ?2, deadline = min(coalesce(?3, deadline), coalesce(deadline, ?3)), seen = ?4, active = ?5, \
            amendments = ?6, checks = ?7, attempts = ?8 WHERE key = ?1";
        let Change { deadline, now, active, .. } = *change;
        let values = params![owned.run, work, deadline, now, active, change.work.amendments, checks, attempts];
        transaction.execute(sql, values).map_err(refusal)?;
        if let Some(end) = &change.ends {
            if end.status == Status::Paused {
                still_wanted(&transaction, owned.run)?;
            } else {
                // Whoever leads waits for them before. If that was not possible, at least none of them goes on.
                helpers::dismiss(&transaction, owned.run, Reason::Stopped, change.now, recovers)?;
            }
            finish(&transaction, owned.run, end)?;
        }
        touch(&transaction, conversation, change.mood, Some(change.frame), now)?;
        transaction.commit().map_err(refusal)?;
        Ok(seq)
    }

    /// Adds what has come up since the last time, all of it or nothing.
    pub fn publish(&mut self, owned: &Owned, news: &News<'_>) -> Result<i64, Refusal> {
        let (transaction, now) = self.write()?;
        let conversation = still(&transaction, owned)?;
        for body in news.amendments {
            amend(&transaction, owned.run, body)?;
        }
        for question in news.questions {
            insert(&transaction, conversation, question, Status::Queued, now)?;
        }
        withdraw(&transaction, conversation, news.dropped)?;
        if let Some(on) = news.persist {
            set_persist(&transaction, owned.run, on, news.limits.as_ref(), now)?;
        }
        if news.is_stopping {
            transaction.execute("UPDATE run SET stopping = 1 WHERE key = ?1", [owned.run]).map_err(refusal)?;
        }
        for receipt in news.receipts {
            receive(&transaction, owned.run, Some(receipt))?;
        }
        let seq = publish(&transaction, owned.run, news.events)?;
        transaction.commit().map_err(refusal)?;
        Ok(seq)
    }

    /// What came of a command that was given before, and of which run it spoke. If the name stood for something else
    /// then, that is a conflict.
    pub fn earlier(&self, id: &str, request: &str) -> Result<Option<(String, String)>, Refusal> {
        let sql =
            "SELECT command.request, run.id, outcome FROM command JOIN run ON run.key = run WHERE command.id = ?1";
        let read = |row: &Row<'_>| Ok((row.get::<_, String>(0)?, (row.get(1)?, row.get(2)?)));
        match self.db.query_row(sql, [id], read).optional().map_err(refusal)? {
            Some((other, _)) if other != request => Err("conflict"),
            found => Ok(found.map(|(_, found)| found)),
        }
    }

    /// Notes a command that has changed nothing.
    pub fn receive(&mut self, run: &Run, receipt: &Receipt) -> Result<(), Refusal> {
        receive(&self.db, run.key, Some(receipt))
    }

    /// Adds to the question of a paused run. Whoever resumes it sends this along.
    pub fn amend(&mut self, run: &Run, text: &str, receipt: Option<&Receipt>) -> Result<(), Refusal> {
        let (transaction, _) = self.write()?;
        let sql = "UPDATE run SET generation = generation + 1 WHERE key = ?1 AND generation = ?2 AND status = 'paused'";
        if transaction.execute(sql, params![run.key, run.generation]).map_err(refusal)? == 0 {
            return Err("not_active");
        }
        amend(&transaction, run.key, text)?;
        receive(&transaction, run.key, receipt)?;
        transaction.commit().map_err(refusal)
    }

    /// Turns Persist on or off for a run that nobody works on.
    pub fn set_persist(
        &mut self,
        run: &Run,
        on: bool,
        limits: &Limits,
        receipt: Option<&Receipt>,
    ) -> Result<(), Refusal> {
        let (transaction, now) = self.write()?;
        set_persist(&transaction, run.key, on, Some(limits).filter(|_| on), now)?;
        receive(&transaction, run.key, receipt)?;
        transaction.commit().map_err(refusal)
    }

    /// Gives a question that nobody works on these limits instead of the usual ones, without Persist.
    pub fn limit(&mut self, run: &Run, limits: &Limits) -> Result<(), Refusal> {
        let (transaction, now) = self.write()?;
        set_persist(&transaction, run.key, false, Some(limits), now)?;
        transaction.commit().map_err(refusal)
    }

    /// Lets a run go on for this long while nobody is there, or takes that back. Returns when it ends.
    pub fn consent(&mut self, run: &Run, time: Option<Duration>, receipt: &Receipt) -> Result<Option<i64>, Refusal> {
        let (transaction, now) = self.write()?;
        let expires = match time {
            None => {
                transaction.execute("DELETE FROM consent WHERE run = ?1", [run.key]).map_err(refusal)?;
                None
            }
            Some(time) => {
                let sql = "INSERT OR REPLACE INTO consent SELECT key, max(coalesce(seen, 0), ?2) + ?3 FROM run \
                    WHERE key = ?1 RETURNING expires";
                let values = params![run.key, now, time.as_millis() as i64];
                Some(transaction.query_row(sql, values, |row| row.get(0)).map_err(refusal)?)
            }
        };
        receive(&transaction, run.key, Some(receipt))?;
        transaction.commit().map_err(refusal)?;
        Ok(expires)
    }

    /// Until when a run may go on while nobody is there, if somebody has agreed to that.
    pub fn consented(&self, run: &Run) -> Result<Option<i64>, Refusal> {
        consented(&self.db, run.key)
    }

    /// Whether a run waits or has ended, and its last event.
    pub fn progress(&self, run: &Run) -> Result<(bool, i64), Refusal> {
        let sql = "SELECT status IN ('held', 'paused', 'finished'), seq FROM run WHERE key = ?1";
        let found = self.db.query_row(sql, [run.key], |row| Ok((row.get(0)?, row.get(1)?))).optional();
        found.map_err(refusal)?.ok_or("unknown_run")
    }

    /// Clears up after an owner that is gone. Only for whoever [holds](Self::hold) the conversation. What was certainly
    /// not sent can go on when somebody asks for it. If nobody has written down what became of a request, the question is
    /// over: the provider can have declined to work on it, and nobody could tell. What somebody has stopped is over, too.
    pub fn recover(&mut self, conversation: &Saved, held: &Held) -> Result<Option<Run>, Refusal> {
        let unfinished = self.unfinished(conversation)?;
        let begun = unfinished.iter().find(|run| matches!(run.status, Status::Active | Status::Paused));
        let is_stopped = begun.map_or(Ok(false), |run| held.has_stopped(run.key)).map_err(|_| "history_unavailable")?;
        let left = begun.filter(|run| run.status == Status::Active || is_stopped);
        if left.is_none() && unfinished.iter().all(|run| run.status != Status::Queued) {
            return Ok(None);
        }
        let recovers = self.recovers;
        let (transaction, now) = self.write()?;
        let sql = "UPDATE run SET status = 'held' WHERE conversation = ?1 AND status = 'queued'";
        transaction.execute(sql, [conversation.key]).map_err(refusal)?;
        if let Some(run) = left {
            let sql = "SELECT stopping OR ?2, EXISTS (SELECT 1 FROM dispatch WHERE run = key AND state = 'sent'), \
                json_extract(work, '$.begun') IS NOT NULL FROM run WHERE key = ?1";
            let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
            let (stopping, sent, is_acting) =
                transaction.query_row(sql, params![run.key, is_stopped], read).map_err(refusal)?;
            // Nobody begins again by themselves, and what they have said until then stays.
            let reason = if stopping { Reason::Stopped } else { Reason::Interrupted };
            helpers::dismiss(&transaction, run.key, reason, now, recovers)?;
            let sql = "UPDATE dispatch SET state = 'unknown' WHERE run = ?1 AND state = 'sent'";
            transaction.execute(sql, [run.key]).map_err(refusal)?;
            match (stopping, sent) {
                (true, _) => close(&transaction, run.key, conversation.key, Reason::Stopped, None, now, recovers)?,
                (false, true) => {
                    let code = Some("request_unresolved");
                    close(&transaction, run.key, conversation.key, Reason::Interrupted, code, now, recovers)?;
                }
                (false, false) if is_acting => pause(&transaction, run.key, "action_unresolved", recovers)?,
                (false, false) => pause(&transaction, run.key, "interrupted", recovers)?,
            }
            let sql = "UPDATE run SET generation = generation + 1 WHERE key = ?1";
            transaction.execute(sql, [run.key]).map_err(refusal)?;
        }
        transaction.commit().map_err(refusal)?;
        let ended = left.filter(|_| is_stopped);
        if ended.is_some() {
            held.mend();
        }
        Ok(ended.filter(|run| run.status == Status::Paused).cloned())
    }

    /// Where a run works, whether something was added to its question that no request contains, and the tool that has
    /// begun something there without a known end.
    pub fn standing(&self, run: &Run) -> Result<(Option<Workspace>, bool, Option<String>), Refusal> {
        let sql = "SELECT json_extract(work, '$.workspace'), \
            EXISTS (SELECT 1 FROM amendment WHERE run = key AND dispatch IS NULL), \
            json_extract(work, '$.begun.name') FROM run WHERE key = ?1";
        let read = |row: &Row<'_>| Ok((row.get::<_, Option<String>>(0)?, row.get(1)?, row.get(2)?));
        let (workspace, is_amended, begun) = self.db.query_row(sql, [run.key], read).map_err(refusal)?;
        let workspace = workspace.map(|workspace| serde_json::from_str(&workspace)).transpose().map_err(damaged)?;
        Ok((workspace, is_amended, begun))
    }

    /// Where the model has worked for the last question of a conversation that has begun, or for the last one in this
    /// project, and what it has read there. Nobody looks for that forever.
    pub fn workspace(&self, conversation: &Saved, project: Option<&str>) -> Result<Option<Workspace>, Refusal> {
        let sql = "SELECT json_extract(work, '$.workspace') FROM \
            (SELECT key, work FROM run WHERE conversation = ?1 AND json_valid(work) ORDER BY key DESC LIMIT ?2) \
            WHERE json_extract(work, '$.workspace') IS NOT NULL \
            AND (?3 IS NULL OR json_extract(work, '$.workspace.project') = ?3) ORDER BY key DESC LIMIT 1";
        let among = if project.is_some() { 100 } else { 1 };
        let parameters = params![conversation.key, among, project];
        let found = self.db.query_row(sql, parameters, |row| row.get::<_, String>(0)).optional();
        found.map_err(refusal)?.map(|workspace| serde_json::from_str(&workspace)).transpose().map_err(damaged)
    }

    /// Lets a paused run go on from where it was. Its time has gone on all the while. It can get more than it could use
    /// before, but only somebody who has been asked says how much.
    pub fn extend(
        &mut self,
        run: &Run,
        conversation: &Saved,
        tools: impl IntoIterator<Item = Tool>,
        effort: Option<&str>,
        receipt: Option<&Receipt>,
        more: &More,
    ) -> Result<Reopened, Refusal> {
        let history = self.history(conversation, tools)?;
        let (transaction, now) = self.write()?;
        let sql = "UPDATE run SET status = 'active', stopping = 0, reason = NULL, code = NULL, detail = NULL, \
            generation = generation + 1, seen = max(seen, ?3) WHERE key = ?1 AND generation = ?2 AND status = 'paused'";
        if transaction.execute(sql, params![run.key, run.generation, now]).map_err(refusal)? == 0 {
            return Err("not_paused");
        }
        if *more != More::default() {
            allow(&transaction, run.key, more)?;
        }
        let sql = "SELECT generation, seen, active, deadline, work, CASE WHEN unlimited = 0 THEN max_requests END, cap, \
            max_time FROM run WHERE key = ?1";
        let read = |row: &Row<'_>| {
            let (generation, since, active, deadline) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            let time = row.get::<_, Option<i64>>(7)?.map(|time| Duration::from_millis(time.unsigned_abs()));
            let limits = Limits { requests: row.get(5)?, time, cost: row.get(6)? };
            Ok((Owned { run: run.key, generation, since, active, deadline }, row.get::<_, String>(4)?, limits))
        };
        let (owned, work, limits) = transaction.query_row(sql, [run.key], read).map_err(refusal)?;
        let work = serde_json::from_str(&work).map_err(damaged)?;
        let mut resumed = json!({"event": "resumed"});
        if *more != More::default() {
            resumed["limits"] = bounds(&limits);
        }
        let amendments = undelivered(&transaction, run.key)?;
        let consent = consented(&transaction, run.key)?;
        set_effort(&transaction, conversation.key, effort)?;
        publish(&transaction, run.key, &[resumed.to_string()])?;
        receive(&transaction, run.key, receipt)?;
        transaction.commit().map_err(refusal)?;
        Ok(Reopened { owned, conversation: history, work, limits, amendments, consent })
    }

    /// Ends a run that nobody works on. Only for whoever [holds](Self::hold) the conversation.
    pub fn end(&mut self, run: &Run, conversation: &Saved, receipt: Option<&Receipt>) -> Result<(), Refusal> {
        let recovers = self.recovers;
        let (transaction, now) = self.write()?;
        let sql = "UPDATE run SET generation = generation + 1 WHERE key = ?1 AND status <> 'finished'";
        if transaction.execute(sql, [run.key]).map_err(refusal)? > 0 {
            close(&transaction, run.key, conversation.key, Reason::Stopped, None, now, recovers)?;
        }
        receive(&transaction, run.key, receipt)?;
        transaction.commit().map_err(refusal)
    }

    /// Ends a paused run because something else is asked now. It keeps the reason that it was paused for, unless somebody
    /// has paused it. Only for whoever [holds](Self::hold) the conversation.
    pub fn lapse(&mut self, run: &Run, conversation: &Saved) -> Result<(), Refusal> {
        let known = run.reason.as_deref().and_then(|name| reason(name, run.code.as_deref()));
        let (reason, code) = match known.filter(|reason| *reason != Reason::Paused) {
            Some(reason) => (reason, run.code.as_deref()),
            None => return self.end(run, conversation, None),
        };
        let (transaction, now) = self.write()?;
        let sql = "UPDATE run SET generation = generation + 1 WHERE key = ?1 AND status = 'paused'";
        if transaction.execute(sql, [run.key]).map_err(refusal)? > 0 {
            close(&transaction, run.key, conversation.key, reason, code, now, true)?;
        }
        transaction.commit().map_err(refusal)
    }

    /// The last work in this conversation, or on one of its questions, that somebody can use although there is no answer.
    /// This only reads what is saved.
    pub fn draft(&self, conversation: &Saved, run: Option<&Run>) -> Result<Option<Drafted>, Refusal> {
        let sql = "SELECT key, prompt FROM run WHERE conversation = ?1 AND (?2 IS NULL OR key = ?2) \
            AND json_extract(work, '$.draft.last') IS NOT NULL ORDER BY key DESC LIMIT 1";
        let values = params![conversation.key, run.map(|run| run.key)];
        let found = self.db.query_row(sql, values, |row| Ok((row.get(0)?, row.get(1)?))).optional();
        let Some((run, prompt)) = found.map_err(refusal)? else { return Ok(None) };
        let Some(draft) = drafted(&self.db, run)? else { return Ok(None) };
        let sql = format!(
            "SELECT {ITEM} WHERE conversation = ?1 AND number BETWEEN ?2 AND ?3 AND kind = 'model' ORDER BY number"
        );
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let values = params![conversation.key, draft.first as i64, draft.last as i64];
        let mut rows = list.query(values).map_err(refusal)?;
        let mut text = String::new();
        while let Some(row) = rows.next().map_err(refusal)? {
            let words = context::words(&item(row, &[], None)?.1);
            if !words.is_empty() {
                text += if text.is_empty() { "" } else { "\n\n" };
                text += &words;
            }
        }
        Ok(Some(Drafted { prompt, draft, text }))
    }

    /// Only what [`draft`](Self::draft) would find, without reading it.
    pub fn drafted(&self, run: &Run) -> Result<Option<Draft>, Refusal> {
        drafted(&self.db, run.key)
    }

    /// Pauses a run whose owner could not go on. Its history stays as it was kept last. If a request may be on its way,
    /// this is not possible.
    pub fn pause(&mut self, owned: &Owned, code: &str) -> Result<(), Refusal> {
        let recovers = self.recovers;
        let (transaction, _) = self.write()?;
        still(&transaction, owned)?;
        still_wanted(&transaction, owned.run)?;
        let sql = "SELECT EXISTS (SELECT 1 FROM dispatch WHERE run = ?1 AND state = 'sent')";
        if transaction.query_row(sql, [owned.run], |row| row.get(0)).map_err(refusal)? {
            return Err("request_unresolved");
        }
        pause(&transaction, owned.run, code, recovers)?;
        transaction.commit().map_err(refusal)
    }

    /// Forgets questions that somebody has taken back before they began. Only for whoever [holds](Self::hold) the
    /// conversation.
    pub fn withdraw(&mut self, conversation: &Saved, submissions: &[String]) -> Result<(), Refusal> {
        let (transaction, _) = self.write()?;
        withdraw(&transaction, conversation.key, submissions)?;
        transaction.commit().map_err(refusal)
    }

    /// Says whether a provider that searches may see what this conversation contains. Only a person can allow that.
    pub fn set_sealed(&mut self, conversation: &Saved, sealed: bool) -> Result<(), Refusal> {
        let sql = "UPDATE conversation SET sealed = ?2 WHERE key = ?1";
        self.db.execute(sql, params![conversation.key, sealed]).map(drop).map_err(refusal)
    }

    /// Says that somebody has turned the web off during this run. What comes from then on stays away from it, even if this
    /// process gets no further.
    pub fn seal(&mut self, owned: &Owned) -> Result<(), Refusal> {
        let sql = "UPDATE conversation SET sealed = 1 WHERE key = (SELECT conversation FROM run WHERE key = ?1)";
        self.db.execute(sql, [owned.run]).map(drop).map_err(refusal)
    }

    /// Whether nothing of this conversation may get into a search.
    pub fn is_sealed(&self, conversation: &Saved) -> Result<bool, Refusal> {
        standing(&self.db, conversation.key).map(|(_, _, mood)| mood.sealed)
    }

    /// The same for the conversation of a run.
    pub fn is_private(&self, owned: &Owned) -> Result<bool, Refusal> {
        let sql = "SELECT sealed FROM conversation WHERE key = (SELECT conversation FROM run WHERE key = ?1)";
        self.db.query_row(sql, [owned.run], |row| row.get(0)).map_err(refusal)
    }

    /// Everything that was looked up in public for a conversation, and by which request, by the number of the item that
    /// says so. It comes from what the provider has said then, so this asks nobody.
    pub fn research(&self, conversation: &Saved) -> Result<(Research, BTreeMap<u64, Lookup>), Refusal> {
        let sql = format!(
            "SELECT {ITEM} WHERE conversation = ?1 AND kind IN ('model', 'guidance') AND EXISTS (SELECT 1 FROM dispatch \
                JOIN run ON run.key = dispatch.run WHERE run.conversation = ?1 AND looked IS NOT NULL) ORDER BY number"
        );
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let mut rows = list.query([conversation.key]).map_err(refusal)?;
        let mut research = Research::default();
        while let Some(row) = rows.next().map_err(refusal)? {
            let (number, item) = item(row, &[], None)?;
            research.read(number, &item);
        }
        // What an answer cites can have been found by an earlier request, so this has all of them.
        let sql = "SELECT dispatch.items + 1, coalesce(settled, sent), run.id, dispatch.number FROM dispatch \
            JOIN run ON run.key = dispatch.run WHERE conversation = ?1 AND state = 'answered' ORDER BY run.key, number";
        let mut list = self.db.prepare(sql).map_err(refusal)?;
        let read = |row: &Row<'_>| {
            let lookup = Lookup { time: row.get(1)?, run: row.get(2)?, request: row.get(3)? };
            Ok((row.get::<_, i64>(0)?.unsigned_abs(), lookup))
        };
        let lookups = list.query_map([conversation.key], read);
        let lookups = lookups.and_then(|lookups| lookups.collect::<rusqlite::Result<_>>()).map_err(refusal)?;
        Ok((research, lookups))
    }

    /// Holds what was to follow by itself.
    pub fn hold_queue(&mut self, conversation: &Saved) -> Result<(), Refusal> {
        let sql = "UPDATE run SET status = 'held' WHERE conversation = ?1 AND status = 'queued'";
        self.db.execute(sql, [conversation.key]).map(drop).map_err(refusal)
    }

    /// Everything that the provider has to see, in order: the end of the history from where the window begins. If that is
    /// too much, its beginning is missing. Browsing never needs this.
    pub fn history(
        &self,
        conversation: &Saved,
        tools: impl IntoIterator<Item = Tool>,
    ) -> Result<Conversation, Refusal> {
        let tools: Vec<_> = tools.into_iter().collect();
        let (last, frame, mood) = standing(&self.db, conversation.key)?;
        let sql = format!("SELECT {ITEM} WHERE conversation = ?1 AND number BETWEEN ?2 AND ?3 ORDER BY number DESC");
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let mut rows = list.query(params![conversation.key, frame.window as i64, last as i64]).map_err(refusal)?;
        let (mut items, mut bytes, mut pictures) = (Vec::new(), 0, picture::MOST);
        while let Some(row) = rows.next().map_err(refusal)? {
            bytes += row.get_ref(3).map_err(refusal)?.as_str().map_err(damaged)?.len();
            if bytes > HISTORY_BYTES {
                break;
            }
            let picture = kept_picture(&self.db, row, &mut pictures)?;
            items.push(item(row, &tools, picture)?.1);
        }
        items.reverse();
        Ok(Conversation::from(last - items.len() as u64, items, mood, frame))
    }

    /// Items of the conversation that a run belongs to, from the first to the last of these numbers. Offers of tools say
    /// nothing, so they are not among them.
    pub fn items(&self, owned: &Owned, first: u64, last: u64) -> Result<Vec<(u64, Item)>, Refusal> {
        let sql = format!(
            "SELECT {ITEM} WHERE conversation = (SELECT conversation FROM run WHERE key = ?1) \
                AND number BETWEEN ?2 AND ?3 AND kind <> 'offer' ORDER BY number"
        );
        let mut list = self.db.prepare(&sql).map_err(refusal)?;
        let mut rows = list.query(params![owned.run, first as i64, last as i64]).map_err(refusal)?;
        let mut items = Vec::new();
        while let Some(row) = rows.next().map_err(refusal)? {
            items.push(item(row, &[], kept_picture(&self.db, row, &mut 0)?)?);
        }
        Ok(items)
    }

    /// Where a run belongs, and who pays for it.
    pub fn origin(&self, owned: &Owned) -> Option<Origin> {
        let sql = format!(
            "SELECT conversation.id, run.id, {PAYS} FROM run JOIN conversation ON conversation.key = run.conversation \
                WHERE run.key = ?1"
        );
        let read = |row: &Row<'_>| Ok(Origin { conversation: row.get(0)?, run: row.get(1)?, payer: row.get(2)? });
        self.db.query_row(&sql, [owned.run], read).ok()
    }

    /// When a question was asked, for whoever wants to know.
    fn when_asked(&self, run: i64) -> Result<Option<i64>, Refusal> {
        let sql = "SELECT created FROM run WHERE key = ?1";
        self.times.then(|| self.db.query_row(sql, [run], |row| row.get(0))).transpose().map_err(refusal)
    }

    /// The events of a run after this one, up to about this many bytes. The first event says what was asked.
    pub fn events(&self, run: &Run, after: i64, bytes: usize) -> Result<Vec<Shown>, Refusal> {
        let sql = "SELECT seq, body FROM event WHERE run = ?1 AND seq > ?2 ORDER BY seq";
        let mut list = self.db.prepare(sql).map_err(refusal)?;
        let mut events = take(list.query([run.key, after]).map_err(refusal)?, &run.id, u32::MAX, bytes)?;
        if let Some(first) = events.first_mut().filter(|first| first.seq == 1) {
            first.body = accepted(&run.prompt, self.when_asked(run.key)?);
        }
        Ok(events)
    }

    /// The last events of a conversation before this one, newest first, up to about this many bytes. The first event of
    /// a run says what was asked.
    pub fn page(
        &self,
        conversation: &Saved,
        before: Option<(&str, i64)>,
        limit: u32,
        bytes: usize,
    ) -> Result<Vec<Shown>, Refusal> {
        let mut page: Vec<Shown> = Vec::new();
        let (mut latest, mut seq) = (i64::MAX, i64::MAX);
        if let Some((id, before)) = before {
            let sql = "SELECT key FROM run WHERE id = ?1 AND conversation = ?2 AND ?3 BETWEEN 1 AND seq";
            let found = self.db.query_row(sql, params![id, conversation.key, before], |row| row.get(0)).optional();
            (latest, seq) = (found.map_err(refusal)?.ok_or("invalid_cursor")?, before);
        }
        loop {
            let sql = "SELECT key, id, prompt FROM run WHERE conversation = ?1 AND key <= ?2 ORDER BY key DESC LIMIT 1";
            let read = |row: &Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?));
            let next = self.db.query_row(sql, [conversation.key, latest], read).optional().map_err(refusal)?;
            let Some((key, id, prompt)) = next else { return Ok(page) };
            let used: usize = page.iter().map(|shown| shown.body.len()).sum();
            let sql = "SELECT seq, body FROM event WHERE run = ?1 AND seq < ?2 ORDER BY seq DESC";
            let mut list = self.db.prepare(sql).map_err(refusal)?;
            let rows = list.query([key, seq]).map_err(refusal)?;
            let mut found = take(rows, &id, limit - page.len() as u32, bytes.saturating_sub(used))?;
            let is_whole = found.last().is_none_or(|first| first.seq == 1);
            if let Some(first) = found.last_mut().filter(|first| first.seq == 1) {
                first.body = accepted(&prompt, self.when_asked(key)?);
            }
            page.append(&mut found);
            let used: usize = page.iter().map(|shown| shown.body.len()).sum();
            if !is_whole || page.len() as u32 >= limit || used >= bytes {
                return Ok(page);
            }
            (latest, seq) = (key - 1, i64::MAX);
        }
    }

    /// What a conversation has used, or only one of its runs. Whatever helpers have used for it is a part of that.
    pub fn spent(&self, conversation: &Saved, run: Option<&Run>) -> Result<Spent, Refusal> {
        self.used(conversation, run.map(|run| run.key), None)
    }

    /// The same for everybody who has paid for a part of it, in the order in which they did. A question that was stopped
    /// before it began has cost nobody anything.
    pub fn shares(&self, conversation: &Saved) -> Result<Vec<(String, Spent)>, Refusal> {
        let sql = format!(
            "SELECT {PAYS} AS pays FROM run JOIN conversation ON conversation.key = run.conversation \
                WHERE conversation.key = ?1 AND work IS NOT NULL AND status NOT IN ('held', 'queued') \
                GROUP BY pays ORDER BY min(run.key)"
        );
        let payers = self.db.prepare(&sql).and_then(|mut list| {
            list.query_map([conversation.key], |row| row.get(0))?.collect::<rusqlite::Result<Vec<String>>>()
        });
        let payers = payers.map_err(refusal)?;
        let is_shared = payers.len() > 1;
        let share = |payer: String| {
            let spent = self.used(conversation, None, Some(&*payer).filter(|_| is_shared))?;
            Ok((payer, spent))
        };
        payers.into_iter().map(share).collect()
    }

    fn used(&self, conversation: &Saved, key: Option<i64>, payer: Option<&str>) -> Result<Spent, Refusal> {
        let is_paid = format!(
            "(?3 IS NULL OR work IS NOT NULL AND ?3 = \
                (SELECT {PAYS} FROM conversation WHERE conversation.key = run.conversation))"
        );
        let which = format!("run.conversation = ?1 AND (?2 IS NULL OR run.key = ?2) AND {is_paid}");
        // Helpers do not ask questions of their own, but their requests are as good as those of the question.
        let all = format!(
            "{is_paid} AND (run.conversation = ?1 AND (?2 IS NULL OR run.key = ?2) OR run.key IN ({HELPING} \
                AND (?2 IS NULL OR helper.lead = ?2)))"
        );
        let whole = |row: &Row<'_>, index| row.get::<_, f64>(index).map(|sum| sum as i64);
        let sql = format!(
            "SELECT count(*), total(attempts), total(checks), total(active), CASE count(*) WHEN 1 THEN max(cap) END FROM run \
                WHERE {which} AND status NOT IN ('held', 'queued')"
        );
        let mut spent = Spent::default();
        let read = |row: &Row<'_>| {
            (spent.runs, spent.attempts) = (row.get(0)?, whole(row, 1)?);
            (spent.checks, spent.active) = (whole(row, 2)?, whole(row, 3)?);
            row.get::<_, Option<i64>>(4)
        };
        let cap = self.db.query_row(&sql, params![conversation.key, key, payer], read).map_err(refusal)?;
        let sql = format!(
            "SELECT count(*), total(input), total(cached), total(output), total(reasoning), \
                total(state IN ('sent', 'unknown')), \
                total(state IN ('sent', 'unknown') OR state = 'answered' AND input IS NULL), \
                total(input IS NOT NULL AND cached IS NULL), total(output IS NOT NULL AND reasoning IS NULL), \
                total(cost), total(CASE WHEN cost IS NULL AND input IS NULL THEN reserved END), \
                total(written), total(input IS NOT NULL AND written IS NULL), \
                total(cost IS NULL AND (reserved IS NULL OR input IS NOT NULL) AND state <> 'rejected'), \
                total(cost > 0 OR reserved > 0 AND state <> 'rejected') > 0, \
                {LOOKED} \
                FROM dispatch WHERE state <> 'unsent' AND run IN (SELECT key FROM run WHERE {all})"
        );
        let read = |row: &Row<'_>| {
            spent.requests = row.get(0)?;
            (spent.input, spent.cached) = (whole(row, 1)?, whole(row, 2)?);
            (spent.output, spent.reasoning) = (whole(row, 3)?, whole(row, 4)?);
            (spent.unresolved, spent.unknown) = (whole(row, 5)?, whole(row, 6)?);
            (spent.unknown_cached, spent.unknown_reasoning) = (whole(row, 7)?, whole(row, 8)?);
            (spent.cost, spent.reserved) = (whole(row, 9)?, whole(row, 10)?);
            (spent.written, spent.unknown_written) = (whole(row, 11)?, whole(row, 12)?);
            (spent.unpriced, spent.is_priced) = (whole(row, 13)?, row.get(14)?);
            let number = |index| whole(row, index).map(|number| u32::try_from(number).unwrap_or(u32::MAX));
            spent.looked = Counts {
                searches: number(15)?,
                queries: number(16)?,
                pages: number(17)?,
                finds: number(18)?,
                failed: number(19)?,
                others: number(20)?,
                paid: None,
            };
            spent.unknown_looks = whole(row, 21)?;
            Ok(())
        };
        self.db.query_row(&sql, params![conversation.key, key, payer], read).map_err(refusal)?;
        spent.overrun = cap.map_or(0, |cap| (spent.cost - cap).max(0));
        Ok(spent)
    }

    /// Whether [`delete`](Self::delete) would do it. There is something else that has to go first.
    pub fn is_deletable(&self, conversation: &Saved, insist: bool) -> Result<(), Refusal> {
        is_deletable(&self.db, conversation, insist)
    }

    /// Deletes a conversation and everything about it. Only for whoever [holds](Self::hold) it. What could still go on,
    /// or may still cost something, only disappears if somebody insists. Requests without a known end or price stay on
    /// record even then, and so does the name of their question, so that it is never sent again. Returns their number.
    pub fn delete(&mut self, conversation: &Saved, insist: bool) -> Result<i64, Refusal> {
        let (transaction, _) = self.write()?;
        is_deletable(&transaction, conversation, insist)?;
        let sql = format!(
            "INSERT INTO remnant (submission, number, payer, sent, reserved) \
            SELECT submission, number, {PAYS}, sent, reserved FROM {UNRESOLVED}"
        );
        let left = transaction.execute(&sql, [conversation.key]).map_err(refusal)?;
        transaction.execute("DELETE FROM conversation WHERE key = ?1", [conversation.key]).map_err(refusal)?;
        transaction.commit().map_err(refusal)?;
        // A file that stays behind says nothing about anybody.
        if let Some(directory) = &self.directory {
            let _ = fs::remove_file(directory.join("open").join(&conversation.id).with_extension("lock"));
        }
        Ok(left as i64)
    }

    /// How many requests of deleted conversations have no known end or price.
    pub fn remnants(&self) -> Result<i64, Refusal> {
        self.db.query_row("SELECT count(*) FROM remnant", [], |row| row.get(0)).map_err(refusal)
    }
}

/// Requests of one conversation that can still cost something, with those of helpers.
const UNRESOLVED: &str = concat!(
    "dispatch JOIN run ON run.key = dispatch.run JOIN conversation ON conversation.key = run.conversation \
    WHERE (conversation.key = ?1 OR run.key IN (",
    helping!(),
    ")) AND (state IN ('sent', 'unknown') OR cost IS NULL AND reserved IS NOT NULL)"
);

fn is_deletable(db: &Connection, conversation: &Saved, insist: bool) -> Result<(), Refusal> {
    // What has come to a stop by itself is over, unless somebody goes on with it.
    let sql = "SELECT EXISTS (SELECT 1 FROM run WHERE conversation = ?1 AND (status = 'active' OR NOT ?2 \
        AND status <> 'finished' AND NOT (status = 'paused' AND reason <> 'paused')))";
    if db.query_row(sql, params![conversation.key, insist], |row| row.get(0)).map_err(refusal)? {
        return Err("run_open");
    }
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {UNRESOLVED})");
    let is_left: bool = db.query_row(&sql, [conversation.key], |row| row.get(0)).map_err(refusal)?;
    if is_left && !insist { Err("request_unresolved") } else { Ok(()) }
}

/// Brings a file up to date, or fills a new one. Returns where the file is as it was before, if it had anything in it.
/// Without a directory it is new and nobody else can have it.
fn prepare(db: &mut Connection, scope: &str, directory: Option<&Path>) -> Result<Option<PathBuf>, Refusal> {
    db.busy_timeout(MOMENT).map_err(refusal)?;
    let latest = MIGRATIONS.len() as i64;
    let check = |db: &Connection| {
        // In one statement, because another process can be about to change both.
        let sql = "SELECT application_id, user_version FROM pragma_application_id, pragma_user_version";
        match db.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?))).map_err(refusal)? {
            (0, 0) => Ok(0),
            (application, _) if application != APPLICATION => Err("history_damaged"),
            (_, version) if version > latest => Err("history_newer"),
            (_, version) => Ok(version),
        }
    };
    let version = check(db)?;
    // Somebody has put the file of another application here.
    let belongs = |db: &Connection| {
        let owner: String = db.query_row("SELECT name FROM scope", [], |row| row.get(0)).map_err(refusal)?;
        if owner == scope { Ok(()) } else { Err("history_damaged") }
    };
    // SQLite does not wait for others when a file is new.
    let lock = |directory: &Path| vault::lock(&directory.join("setup"), MOMENT);
    let is_left = |directory: &&Path| [PART, READY].iter().any(|name| directory.join(name).exists());
    let alone = match version < latest {
        true => directory.map(lock).transpose().map_err(|_| "history_busy")?,
        // Nobody has to wait for a copy that is only without its name.
        false => directory.filter(is_left).and_then(|directory| lock(directory).ok()),
    };
    // Everything stays in memory that would otherwise go to temporary files. A commit is on the disk when it returns.
    let settings = "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA temp_store = MEMORY; \
        PRAGMA cache_size = -512; PRAGMA foreign_keys = ON;";
    db.execute_batch(settings).map_err(refusal)?;
    if version < latest {
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(refusal)?;
        // Another process can have been faster.
        let version = check(&transaction)?;
        // No earlier version can read the file after this. Nobody can write anything from here on, so the copy has it all.
        if (1..latest).contains(&version) {
            belongs(&transaction)?;
            directory.map(copy).transpose()?;
        }
        let steps = MIGRATIONS[version as usize..].iter().try_for_each(|step| transaction.execute_batch(step));
        let name =
            |()| if version == 0 { transaction.execute("INSERT INTO scope VALUES (?1)", [scope]) } else { Ok(0) };
        let marks = format!("PRAGMA application_id = {APPLICATION}; PRAGMA user_version = {latest};");
        if let Err(error) = steps.and_then(name).and_then(|_| transaction.execute_batch(&marks)) {
            // The file stays as it was, so this would only be a second one.
            directory.iter().for_each(|directory| clear(directory, &[READY]));
            return Err(refusal(error));
        }
        // If this fails, nobody knows for sure what is on the disk. Whoever opens it next sees that, and what to do about
        // the copy.
        transaction.commit().map_err(refusal)?;
    }
    belongs(db)?;
    let (Some(_alone), Some(directory)) = (alone, directory) else { return Ok(None) };
    // A later version can have been here in the meantime, and then its copy is not for this one to touch.
    check(db)?;
    Ok(finish_copy(directory))
}

/// What a copy is called while somebody writes it.
const PART: &str = "conversations.part";
/// SQLite can leave this next to a copy that nobody has finished.
const PART_LOG: &str = "conversations.part-journal";
/// What a copy is called once it is whole, until the file itself is up to date. Next to a file that is not, it is worth
/// nothing.
const READY: &str = "conversations.ready";

fn clear(directory: &Path, names: &[&str]) {
    names.iter().for_each(|name| drop(fs::remove_file(directory.join(name))));
}

/// Copies the file with everything that is only in the log so far.
fn copy(directory: &Path) -> Result<(), Refusal> {
    let part = directory.join(PART);
    // Somebody can have died here.
    clear(directory, &[PART, PART_LOG, READY]);
    let write = || {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(directory.join(FILE), flags).map_err(refusal)?;
        db.busy_timeout(MOMENT).and_then(|()| db.execute_batch("PRAGMA temp_store = MEMORY")).map_err(refusal)?;
        let to = part.to_str().ok_or("history_unavailable")?;
        db.execute("VACUUM INTO ?1", [to]).map_err(refusal)?;
        // SQLite leaves that to whoever wants the copy.
        let kept = File::options().write(true).open(&part).and_then(|file| file.sync_all());
        let named = kept.and_then(|()| vault::insist(|| fs::rename(&part, directory.join(READY))));
        named.map_err(|_| "history_unavailable")
    };
    write().inspect_err(|_| clear(directory, &[PART, PART_LOG]))
}

/// Gives the copy a name that nothing has yet, now that the file is up to date. Whoever has made it can have died before
/// that. Returns where it is, if there is one.
fn finish_copy(directory: &Path) -> Option<PathBuf> {
    // Nobody has finished this one. An earlier version can have brought the file up to date without a copy.
    clear(directory, &[PART, PART_LOG]);
    let ready = directory.join(READY);
    let version = || {
        // SQLite keeps the version there. See https://sqlite.org/fileformat.html
        let mut head = [0; 64];
        File::open(&ready)?.read_exact(&mut head)?;
        Ok::<_, std::io::Error>(u32::from_be_bytes([head[60], head[61], head[62], head[63]]))
    };
    // Whatever cannot be read now stays for the next time. It can be the only copy there is.
    let version = version().ok()?;
    for number in 1.. {
        let number = if number > 1 { format!("-{number}") } else { String::new() };
        let kept = directory.join(format!("conversations.v{version}{number}.db"));
        // Without a moment in which it has both names.
        let moved = match vault::insist(|| os::move_new(&ready, &kept)) {
            Err(error) if error.kind() == ErrorKind::Unsupported => attempt::give(&ready, &kept),
            moved => moved,
        };
        match moved {
            Ok(()) => return Some(kept),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => break,
        }
    }
    Some(ready)
}

/// Creates a directory that nobody else can look into. On Windows that is so for everything in a user's profile.
fn private(directory: &Path) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn insert(
    db: &Connection,
    conversation: i64,
    question: &Question<'_>,
    status: Status,
    now: i64,
) -> Result<(i64, String), Refusal> {
    let Question { submission, request, prompt, persist, limits } = question;
    let sql = "SELECT EXISTS (SELECT 1 FROM remnant WHERE submission = ?1)";
    if db.query_row(sql, [submission], |row| row.get(0)).map_err(refusal)? {
        return Err("request_unresolved");
    }
    let time = limits.time.map(millis);
    let sql = "INSERT INTO run (id, conversation, submission, request, prompt, status, persist, max_requests, \
        max_time, created, cap, unlimited) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
    let id = name('r')?;
    let (requests, is_unlimited) = counted(limits.requests);
    let values = params![
        id,
        conversation,
        submission,
        request,
        prompt,
        status.word(),
        persist,
        requests,
        time,
        now,
        limits.cost,
        is_unlimited
    ];
    db.execute(sql, values).map_err(refusal)?;
    Ok((db.last_insert_rowid(), id))
}

/// How the store keeps a count: as a number, and whether that does not hold. An earlier version that still has the file open
/// reads only the number, and then it ends the question too early and never too late.
fn counted(requests: Option<u32>) -> (u32, bool) {
    (requests.or(Limits::standard(false).requests).unwrap_or_default(), requests.is_none())
}

/// Nobody has been asked any of these, so there is nothing to keep about them.
fn withdraw(db: &Connection, conversation: i64, submissions: &[String]) -> Result<(), Refusal> {
    let sql = "DELETE FROM run \
        WHERE conversation = ?1 AND submission = ?2 AND status IN ('held', 'queued') AND work IS NULL";
    for submission in submissions {
        db.execute(sql, params![conversation, submission]).map_err(refusal)?;
    }
    Ok(())
}

/// From here on somebody else pays for a conversation. Whatever has happened so far stays with whoever paid until now,
/// also for a version of Lemma that only knows one payer.
fn hand_over(db: &Connection, conversation: i64, payer: &str) -> Result<(), Refusal> {
    let sql = "UPDATE run SET work = json_set(work, '$.payer', conversation.payer) FROM conversation \
        WHERE run.conversation = ?1 AND conversation.key = ?1 AND conversation.payer <> ?2 \
        AND json_valid(work) AND json_extract(work, '$.payer') IS NULL";
    db.execute(sql, params![conversation, payer]).map_err(refusal)?;
    let sql = "UPDATE conversation SET payer = ?2 WHERE key = ?1 AND payer <> ?2";
    db.execute(sql, params![conversation, payer]).map(drop).map_err(refusal)
}

fn begin(
    db: &Connection,
    run: i64,
    effort: Option<&str>,
    history: &Conversation,
    work: &Work,
    now: i64,
) -> Result<Owned, Refusal> {
    let sql = "UPDATE run SET status = 'active', generation = generation + 1, seen = ?2, deadline = ?2 + max_time, \
        work = ?3 WHERE key = ?1 AND status IN ('held', 'queued')";
    let work = serde_json::to_string(work).expect("plain data");
    if db.execute(sql, params![run, now, work]).map_err(refusal)? == 0 {
        return Err("superseded");
    }
    let sql = "SELECT generation, deadline, conversation FROM run WHERE key = ?1";
    let read = |row: &Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
    let (generation, deadline, conversation) = db.query_row(sql, [run], read).map_err(refusal)?;
    append(db, conversation, history.unkept())?;
    touch(db, conversation, history.mood, Some(&history.frame), now)?;
    set_effort(db, conversation, effort)?;
    publish(db, run, &[json!({"event": "accepted"}).to_string()])?;
    Ok(Owned { run, generation, since: now, active: 0, deadline })
}

/// The effort of every request from here on.
fn set_effort(db: &Connection, conversation: i64, effort: Option<&str>) -> Result<(), Refusal> {
    let sql = "UPDATE conversation SET effort = ?2 WHERE key = ?1";
    db.execute(sql, params![conversation, effort]).map(drop).map_err(refusal)
}

/// Makes sure that a run still belongs to this owner. Returns its conversation.
fn still(db: &Connection, owned: &Owned) -> Result<i64, Refusal> {
    let sql = "SELECT conversation FROM run WHERE key = ?1 AND generation = ?2 AND status = 'active'";
    let found = db.query_row(sql, [owned.run, owned.generation], |row| row.get(0)).optional();
    found.map_err(refusal)?.ok_or("superseded")
}

fn append(db: &Connection, conversation: i64, items: &[Item]) -> Result<(), Refusal> {
    if items.is_empty() {
        return Ok(());
    }
    let sql = "SELECT items FROM conversation WHERE key = ?1";
    let mut number: i64 = db.query_row(sql, [conversation], |row| row.get(0)).map_err(refusal)?;
    let mut insert = db.prepare("INSERT INTO item VALUES (?1, ?2, ?3, ?4, ?5)").map_err(refusal)?;
    for item in items {
        number += 1;
        let written;
        let (kind, call, body) = match item {
            Item::User(text) => ("user", None, text),
            Item::Guidance(text) => ("guidance", None, text),
            Item::Offer(Tool { name, about, schema }) => {
                written = json!([name, about, schema]).to_string();
                ("offer", None, &written)
            }
            Item::Model(items) => {
                written = serde_json::to_string(items).expect("plain data");
                ("model", None, &written)
            }
            Item::Result { call, output, .. } => ("result", Some(call), output),
        };
        insert.execute(params![conversation, number, kind, call, body]).map_err(refusal)?;
        if matches!(item, Item::Result { failed: true, .. }) {
            db.execute("INSERT INTO failure VALUES (?1, ?2)", [conversation, number]).map_err(refusal)?;
        }
        if let Item::Result { picture: Some(one), .. } = item {
            let Picture { media, width, height, hash, .. } = &**one;
            let values = params![conversation, number, media.word(), width, height, hash, one.bytes()];
            db.execute("INSERT INTO picture VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", values).map_err(refusal)?;
        }
    }
    db.execute("UPDATE conversation SET items = ?2 WHERE key = ?1", [conversation, number]).map(drop).map_err(refusal)
}

/// How long a conversation is, and everything about its end that its items do not say.
fn standing(db: &Connection, conversation: i64) -> Result<(u64, Frame, Mood), Refusal> {
    let sql = "SELECT items, window, tokens, counted, notes, open, unanswered, persisting, sealed FROM conversation \
        WHERE key = ?1";
    let read = |row: &Row<'_>| {
        let number = |index| row.get::<_, i64>(index).map(i64::unsigned_abs);
        let (window, tokens, counted) = (number(1)?, number(2)?, number(3)?);
        let mood = Mood { unanswered: row.get(6)?, persisting: row.get(7)?, sealed: row.get(8)? };
        let frame = Frame { window, tokens, counted, notes: row.get(4)?, open: Vec::new() };
        Ok((number(0)?, frame, row.get::<_, String>(5)?, mood))
    };
    let (last, mut frame, open, mood) = db.query_row(sql, [conversation], read).map_err(refusal)?;
    frame.open = serde_json::from_str(&open).map_err(damaged)?;
    Ok((last, frame, mood))
}

fn touch(db: &Connection, conversation: i64, mood: Mood, frame: Option<&Frame>, now: i64) -> Result<(), Refusal> {
    // Somebody else can have sealed it since, and only [`Store::set_sealed`] takes that back.
    let sql = "UPDATE conversation SET unanswered = ?2, persisting = ?3, sealed = max(sealed, ?10), updated = max(updated, ?4), \
        revision = revision + 1, window = coalesce(?5, window), tokens = coalesce(?6, tokens), \
        counted = coalesce(?7, counted), notes = coalesce(?8, notes), open = coalesce(?9, open) WHERE key = ?1";
    let number = |number: u64| i64::try_from(number).unwrap_or(i64::MAX);
    let values = params![
        conversation,
        mood.unanswered,
        mood.persisting,
        now,
        frame.map(|frame| number(frame.window)),
        frame.map(|frame| number(frame.tokens)),
        frame.map(|frame| number(frame.counted)),
        frame.map(|frame| &frame.notes),
        frame.map(|frame| serde_json::to_string(&frame.open).expect("plain data")),
        mood.sealed,
    ];
    db.execute(sql, values).map(drop).map_err(refusal)
}

fn publish(db: &Connection, run: i64, events: &[String]) -> Result<i64, Refusal> {
    let sql = "UPDATE run SET seq = seq + ?2 WHERE key = ?1 RETURNING seq";
    let last: i64 = db.query_row(sql, params![run, events.len() as i64], |row| row.get(0)).map_err(refusal)?;
    let mut insert = db.prepare("INSERT INTO event VALUES (?1, ?2, ?3)").map_err(refusal)?;
    for (event, seq) in events.iter().zip(last - events.len() as i64 + 1..) {
        insert.execute(params![run, seq, event]).map_err(refusal)?;
    }
    Ok(last)
}

/// Writes down that a request may be on its way. If that cannot be written, or if it could cost too much, it must not
/// leave.
fn dispatch(db: &Connection, run: i64, conversation: i64, sends: &Dispatch, now: i64) -> Result<(), Refusal> {
    let sql = format!(
        "{FAMILY} SELECT cap, coalesce(sum(coalesce(cost, reserved)), 0), \
            count(*) FILTER (WHERE state IN ('answered', 'unknown') AND cost IS NULL AND \
                (reserved IS NULL OR input IS NOT NULL)), \
            unlimited = 0 AND count(dispatch.run) >= max_requests AND (SELECT count(*) FROM family) > 1 \
        FROM run LEFT JOIN dispatch ON dispatch.run IN (SELECT key FROM family) WHERE run.key = (SELECT key FROM lead)"
    );
    let read = |row: &Row<'_>| {
        Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, bool>(3)?))
    };
    let (cap, taken, uncounted, is_over) = db.query_row(&sql, [run], read).map_err(refusal)?;
    // Whoever works alone knows this by itself. Of several, two could have asked for the last one at the same time.
    if is_over {
        return Err("request_limit");
    }
    if let Some(cap) = cap {
        // Nobody knows what it could cost or what an earlier one has cost, so nobody can promise that all of them
        // together stay below the limit.
        let worst = sends.worst.filter(|worst| *worst >= 0).ok_or("cost_unknown")?;
        if uncounted > 0 {
            return Err("cost_uncounted");
        }
        if taken.checked_add(worst).is_none_or(|total| total > cap) {
            return Err("cost_limit");
        }
    }
    let sql = "INSERT INTO dispatch (run, number, attempt, items, state, sent, reserved, prices, effort, web) \
        SELECT ?1, ?2, ?3, items, 'sent', ?4, ?5, ?6, effort, ?8 FROM conversation WHERE key = ?7";
    let values =
        params![run, sends.number, sends.attempt, now, sends.worst, sends.prices, conversation, sends.web.word()];
    db.execute(sql, values).map_err(refusal)?;
    if sends.amendments > 0 {
        let sql = "UPDATE amendment SET dispatch = ?2 WHERE key IN \
            (SELECT key FROM amendment WHERE run = ?1 AND dispatch IS NULL ORDER BY key LIMIT ?3)";
        db.execute(sql, params![run, sends.number, sends.amendments as i64]).map_err(refusal)?;
    }
    Ok(())
}

/// What became of a request, for the store and for programs.
pub fn fate(fate: Option<Fate>) -> &'static str {
    match fate {
        None | Some(Fate::Ended) => "answered",
        Some(Fate::Rejected) => "rejected",
        Some(Fate::Unsent) => "unsent",
        Some(Fate::Unknown) => "unknown",
    }
}

/// Writes down how a request has ended. Only the first word about that counts, so nothing can be counted twice.
fn settle(db: &Connection, run: i64, settled: &Settled, now: i64) -> Result<(), Refusal> {
    let state = fate(settled.fate);
    let used = |count: fn(&Usage) -> Option<u64>| settled.usage.as_ref().and_then(count).map(|count| count as i64);
    let (input, cached) = (used(|usage| Some(usage.input)), used(|usage| usage.cached));
    let (output, reasoning) = (used(|usage| Some(usage.output)), used(|usage| usage.reasoning));
    let (written, model) = (used(|usage| usage.written), &settled.model);
    let sql = "UPDATE dispatch SET state = ?3, trace = ?4, input = ?5, cached = ?6, output = ?7, reasoning = ?8, \
        cost = ?9, settled = ?10, written = ?11, model = ?12, web = ?13, looked = ?14 \
        WHERE run = ?1 AND number = ?2 AND state IN ('sent', 'unknown')";
    let looked = Some(settled.looked).filter(Counts::is_any);
    let looked = looked.map(|looked| serde_json::to_string(&looked).expect("plain data"));
    let values = params![
        run,
        settled.number,
        state,
        settled.trace,
        input,
        cached,
        output,
        reasoning,
        settled.cost,
        now,
        written,
        model,
        settled.web.word(),
        looked,
    ];
    db.execute(sql, values).map(drop).map_err(refusal)
}

fn amend(db: &Connection, run: i64, text: &str) -> Result<(), Refusal> {
    db.execute("INSERT INTO amendment (run, body) VALUES (?1, ?2)", params![run, text]).map_err(refusal)?;
    // Nobody has agreed that this question goes on alone.
    db.execute("DELETE FROM consent WHERE run = ?1", [run]).map(drop).map_err(refusal)
}

/// The first time that Persist is on, the question gets these limits. They stay from then on, and only a lower amount of
/// money counts later as well.
fn set_persist(db: &Connection, run: i64, on: bool, limits: Option<&Limits>, now: i64) -> Result<(), Refusal> {
    db.execute("UPDATE run SET persist = ?2 WHERE key = ?1", params![run, on]).map_err(refusal)?;
    let Some(limits) = limits else { return Ok(()) };
    let sql = "UPDATE run SET cap = min(coalesce(cap, ?2), ?2) WHERE key = ?1 AND ?2 IS NOT NULL";
    db.execute(sql, params![run, limits.cost]).map_err(refusal)?;
    let sql = "UPDATE run SET max_requests = CASE max_requests WHEN ?5 THEN ?4 ELSE max_requests END, \
        unlimited = CASE max_requests WHEN ?5 THEN unlimited OR ?6 ELSE unlimited END, \
        deadline = CASE WHEN seen IS NOT NULL THEN max(seen, ?2) + ?3 END, \
        max_time = CASE WHEN seen IS NULL THEN ?3 END WHERE key = ?1 AND deadline IS NULL AND max_time IS NULL";
    let time = limits.time.unwrap_or(Limits::PERSIST_TIME).as_millis() as i64;
    // Whoever has set another number than the usual one has meant it.
    let (usual, _) = counted(Limits::standard(false).requests);
    let (requests, is_unlimited) = counted(limits.requests);
    db.execute(sql, params![run, now, time, requests, usual, is_unlimited]).map(drop).map_err(refusal)
}

fn receive(db: &Connection, run: i64, receipt: Option<&Receipt>) -> Result<(), Refusal> {
    let Some(Receipt { id, request, outcome }) = receipt else { return Ok(()) };
    // The first one counts. What has been done must not fail to be kept over this.
    let sql = "INSERT OR IGNORE INTO command (id, run, request, outcome) VALUES (?1, ?2, ?3, ?4)";
    db.execute(sql, params![id, run, request, outcome]).map(drop).map_err(refusal)
}

fn consented(db: &Connection, run: i64) -> Result<Option<i64>, Refusal> {
    let sql = "SELECT expires FROM consent WHERE run = ?1";
    db.query_row(sql, [run], |row| row.get(0)).optional().map_err(refusal)
}

/// The code for a run that cannot wait for anybody, because somebody has stopped it.
pub const STOPPING: Refusal = "stopping";

fn still_wanted(db: &Connection, run: i64) -> Result<(), Refusal> {
    let is_stopping = db.query_row("SELECT stopping FROM run WHERE key = ?1", [run], |row| row.get(0));
    if is_stopping.map_err(refusal)? { Err(STOPPING) } else { Ok(()) }
}

fn finish(db: &Connection, run: i64, end: &End<'_>) -> Result<(), Refusal> {
    let sql = "UPDATE run SET status = ?2, reason = ?3, code = ?4, detail = ?5, evidence = ?6 WHERE key = ?1";
    let End { status, reason, code, detail, evidence } = end;
    db.execute(sql, params![run, status.word(), reason, code, detail, evidence]).map(drop).map_err(refusal)
}

fn pause(db: &Connection, run: i64, code: &str, recovers: bool) -> Result<(), Refusal> {
    let (reason, code) = (word(Reason::Paused), Some(code));
    finish(db, run, &End { status: Status::Paused, reason, code, detail: None, evidence: None })?;
    let mut event = json!({"event": "paused", "code": code});
    if let Some(draft) = drafted(db, run)?.filter(|_| recovers) {
        event["provisional"] = provisional(draft);
    }
    publish(db, run, &[event.to_string()]).map(drop)
}

/// What there is of an answer to this question.
fn drafted(db: &Connection, run: i64) -> Result<Option<Draft>, Refusal> {
    let sql = "SELECT json_extract(work, '$.draft') FROM run WHERE key = ?1";
    let draft: Option<String> = db.query_row(sql, [run], |row| row.get(0)).map_err(refusal)?;
    draft.map(|draft| serde_json::from_str(&draft)).transpose().map_err(damaged)
}

/// A draft, as programs see it.
pub fn provisional(draft: Draft) -> Value {
    json!({"attempt": draft.attempt, "complete": draft.is_whole})
}

/// The version of the schema, for whoever has to know whether another Lemma can read it.
pub fn format() -> usize {
    MIGRATIONS.len()
}

/// The limits of a run, as programs see them.
pub fn bounds(limits: &Limits) -> Value {
    let mut bounds =
        json!({"requests": Count::from(limits.requests), "seconds": limits.time.map(|time| time.as_secs())});
    if let Some(cost) = limits.cost {
        bounds["dollars"] = price::bare(cost).into();
    }
    bounds
}

/// Lets a run use more than before, beginning with what it has used or may have used.
fn allow(db: &Connection, run: i64, more: &More) -> Result<(), Refusal> {
    let sql = format!(
        "{FAMILY} SELECT CASE WHEN unlimited = 0 THEN max_requests END, deadline, cap, seen, \
            (SELECT count(*) FROM dispatch WHERE run IN (SELECT key FROM family)), \
            (SELECT coalesce(sum(coalesce(cost, reserved)), 0) FROM dispatch WHERE run IN (SELECT key FROM family)) \
            FROM run WHERE key = ?1"
    );
    let read = |row: &Row<'_>| {
        let (requests, deadline, cap) = (row.get::<_, Option<u32>>(0)?, row.get::<_, Option<i64>>(1)?, row.get(2)?);
        Ok((requests, deadline, cap, row.get::<_, i64>(3)?, row.get::<_, u32>(4)?, row.get::<_, i64>(5)?))
    };
    let (requests, deadline, cap, now, used, spent): (_, _, Option<i64>, _, _, _) =
        db.query_row(&sql, [run], read).map_err(refusal)?;
    // Where there is no limit, there is nothing that could be more.
    let counts_more = matches!(more.requests, Some(Count::Of(_)));
    if more.time.is_some() && deadline.is_none() || more.cost.is_some() && cap.is_none() {
        return Err("no_such_limit");
    }
    if counts_more && requests.is_none() {
        return Err("no_such_limit");
    }
    let requests = match more.requests {
        Some(Count::Of(more)) => requests.map(|requests| requests.max(used).saturating_add(more)),
        Some(Count::Unlimited) => None,
        None => requests,
    };
    let (requests, is_unlimited) = counted(requests);
    let time = more.time.map(millis);
    let deadline = deadline.map(|end| time.map_or(end, |time| end.max(now).saturating_add(time)));
    // Somebody can have lowered it since, to less than what has been spent.
    let cap = cap.map(|cap| more.cost.map_or(cap, |more| cap.max(spent).saturating_add(more)));
    let sql = "UPDATE run SET max_requests = ?2, deadline = ?3, cap = ?4, max_time = max_time + ?5, unlimited = ?6 \
        WHERE key = ?1";
    let values = params![run, requests, deadline, cap, time.unwrap_or(0), is_unlimited];
    db.execute(sql, values).map(drop).map_err(refusal)
}

/// A century is as good as no end, and still leaves room to calculate with.
fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX).min(100 * 366 * 86_400_000)
}

/// What the user has added to a question and no request contains.
fn undelivered(db: &Connection, run: i64) -> Result<Vec<String>, Refusal> {
    db.prepare("SELECT body FROM amendment WHERE run = ?1 AND dispatch IS NULL ORDER BY key")
        .and_then(|mut list| list.query_map([run], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(refusal)
}

/// Ends a run that nobody works on, and leaves a history behind that a provider accepts and that nothing is missing
/// from.
fn close(
    db: &Connection,
    run: i64,
    conversation: i64,
    reason: Reason,
    code: Option<&str>,
    now: i64,
    recovers: bool,
) -> Result<(), Refusal> {
    helpers::dismiss(db, run, if reason == Reason::Interrupted { reason } else { Reason::Stopped }, now, recovers)?;
    let read = |row: &Row<'_>| Ok((row.get::<_, Option<String>>(0)?, row.get(1)?));
    let (work, persist) = db.query_row("SELECT work, persist FROM run WHERE key = ?1", [run], read).map_err(refusal)?;
    let mut event = json!({"event": "finished", "reason": word(reason)});
    let mut code = code;
    // A question that never began has left no trace in the history.
    if let Some(work) = work {
        let mut work: Work = serde_json::from_str(&work).map_err(damaged)?;
        // Nobody will find out any more whether that has happened.
        code = code.or(work.is_acting().then_some("action_unresolved"));
        work.doubt();
        let (last, frame, mood) = standing(db, conversation)?;
        let mut history = Conversation::from(last, Vec::new(), mood, frame);
        work.abandon(&mut history);
        let amendments = undelivered(db, run)?;
        work.leave(&mut history, &amendments, persist);
        append(db, conversation, history.unkept())?;
        touch(db, conversation, history.mood, Some(&history.frame), now)?;
        let mut events: Vec<_> =
            amendments.iter().map(|text| json!({"event": "amended", "text": text}).to_string()).collect();
        events.extend(work.workspace.as_ref().and_then(|workspace| workspace.get().findings()));
        publish(db, run, &events)?;
        let unaddressed = work.unaddressed(&history).len();
        if unaddressed > 0 {
            event["unaddressed"] = unaddressed.into();
        }
        let (requests, checks, attempts) = work.counts();
        for (name, count) in [("requests", requests), ("checks", checks), ("attempts", attempts)] {
            event[name] = count.into();
        }
        if let Some(draft) = work.draft.filter(|_| recovers) {
            event["provisional"] = provisional(draft);
        }
        let written = serde_json::to_string(&work).expect("plain data");
        let sql = "UPDATE run SET work = ?2, amendments = ?3 WHERE key = ?1";
        db.execute(sql, params![run, written, work.amendments]).map_err(refusal)?;
    }
    if let Some(code) = code {
        event["code"] = code.into();
    }
    finish(db, run, &End { status: Status::Finished, reason: word(reason), code, detail: None, evidence: None })?;
    publish(db, run, &[event.to_string()]).map(drop)
}

/// A tool as it was offered then. The same words have to go to the provider again, even if Lemma describes it otherwise
/// by now.
fn offered(body: &str, tools: &[Tool]) -> Result<Tool, Refusal> {
    let [name, about, schema]: [String; 3] = serde_json::from_str(body).map_err(damaged)?;
    // There are a handful of tools, so what an earlier version called them may stay in memory, once.
    static EARLIER: Mutex<Vec<Tool>> = Mutex::new(Vec::new());
    let mut earlier = lock(&EARLIER);
    let known = [REPORT, NOTE, RECALL, crate::compute::PYTHON]
        .into_iter()
        .chain(tools.iter().copied())
        .chain(workspace::known());
    let is_same = |tool: &Tool| (tool.name, tool.about, tool.schema) == (&*name, &*about, &*schema);
    if let Some(tool) = known.chain(earlier.iter().copied()).find(is_same) {
        return Ok(tool);
    }
    let keep = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let tool = Tool { name: keep(name), about: keep(about), schema: keep(schema) };
    earlier.push(tool);
    Ok(tool)
}

/// The first event of a run. The question itself is kept with the run.
fn accepted(prompt: &str, asked: Option<i64>) -> String {
    let mut event = json!({"event": "accepted", "prompt": prompt});
    if let Some(asked) = asked {
        event["asked"] = asked.into();
    }
    event.to_string()
}

/// Reads events until there are enough, but always one if there is one.
fn take(mut rows: rusqlite::Rows<'_>, run: &str, limit: u32, bytes: usize) -> Result<Vec<Shown>, Refusal> {
    let (mut list, mut used) = (Vec::new(), 0);
    while (list.len() as u32) < limit
        && (used < bytes || list.is_empty())
        && let Some(row) = rows.next().map_err(refusal)?
    {
        let (seq, body) = (row.get(0).map_err(refusal)?, row.get::<_, String>(1).map_err(refusal)?);
        used += body.len();
        list.push(Shown { run: run.to_owned(), seq, body });
    }
    Ok(list)
}

/// The reason that this is the word for.
pub fn reason(name: &str, code: Option<&str>) -> Option<Reason> {
    let limit = match code {
        Some("time") => Bound::Time,
        Some("cost") => Bound::Cost,
        _ => Bound::Requests,
    };
    let all = [
        Reason::Answered,
        Reason::Supported,
        Reason::Unverified,
        Reason::Partial,
        Reason::Blocked,
        Reason::Stopped,
        Reason::Limit(limit),
        Reason::Refused,
        Reason::Incomplete,
        Reason::Interrupted,
        Reason::Paused,
        Reason::Failed,
    ];
    all.into_iter().find(|reason| word(*reason) == name)
}

pub fn word(reason: Reason) -> &'static str {
    match reason {
        Reason::Answered => "answered",
        Reason::Supported => "supported",
        Reason::Unverified => "unverified",
        Reason::Partial => "partial",
        Reason::Blocked => "blocked",
        Reason::Stopped => "stopped",
        Reason::Limit(_) => "limit",
        Reason::Refused => "refused",
        Reason::Incomplete => "incomplete",
        Reason::Interrupted => "interrupted",
        Reason::Paused => "paused",
        Reason::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The disk can be full, and then the store is of no use either.
    #[test]
    fn a_note_that_cannot_be_written_still_counts_here() {
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        let held = Held(Mutex::new((Some(file.try_clone().unwrap()), Vec::new())));
        assert!((&file).write_all(b"x").is_err());
        held.stop(7);
        assert_eq!(held.0.lock().unwrap().1, [7]);
    }
}
