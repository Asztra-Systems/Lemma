//! What programs have made and what was checked about it. What is known stands in one SQLite file, and each content is a file
//! with the name of its hash, which never changes. Nothing of it leaves the computer, and nothing goes away because it is old or
//! large.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lemma_exec::place::{CONTENT, Lock, forget, free, is_sealed, measure, publish, remove, seal, sum, sweep};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};

use super::Halt;
use super::sandbox::hex;
pub use super::wanted::LARGEST;
use crate::store::{Refusal, Wall};
use crate::vault::{self, MOMENT, opaque};

/// The version of the schema.
pub fn format() -> usize {
    MIGRATIONS.len()
}

const MIGRATIONS: [&str; 1] = [include_str!("evidence/1.sql")];
/// Marks the file as one of Lemma's, and as this one.
const APPLICATION: i64 = 0x4c45_4556;
const FILE: &str = "evidence.db";
/// With a longer way to it, Windows could not open what is in there everywhere.
const DEEP: usize = 160;
/// So much of the disk stays free when somebody declares what a program will make.
pub const FLOOR: u64 = 2 << 30;

fn refusal(error: rusqlite::Error) -> Refusal {
    match error.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => "evidence_busy",
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => "evidence_damaged",
        Some(ErrorCode::DiskFull) => "evidence_full",
        _ => "evidence_unavailable",
    }
}

fn storage(_: impl Sized) -> Refusal {
    "evidence_unavailable"
}

pub struct Archive {
    db: Connection,
    root: PathBuf,
    wall: Wall,
    /// What checkers have said since this was opened. The file is for people and for later: somebody can have changed it, and
    /// an earlier Lemma can have been wrong. So nothing that has to be true is read from there.
    said: Vec<Verdict>,
}

/// Whoever has waited once does not wait again for as long for the same.
const SHORT: Duration = Duration::from_millis(100);

/// What a record says that belonged to a conversation which is gone. Something else still needs it.
pub const ABANDONED: &str = "";

/// Where something belongs. None of it means anything to this file.
#[derive(Clone, Debug, Default)]
pub struct Whence {
    pub conversation: Option<String>,
    pub run: Option<String>,
    pub question: u64,
    pub revision: u32,
    pub operation: u32,
}

/// What is about to be carried out.
pub struct Begin<'a> {
    pub kind: &'a str,
    pub whence: &'a Whence,
    pub program: Option<&'a str>,
    pub parameters: Value,
    pub environment: Value,
    pub uses: &'a [(&'a Artifact, &'a str)],
}

/// How it has ended.
#[derive(Debug, Default)]
pub struct Ended {
    pub outcome: String,
    pub code: Option<String>,
    pub ms: u64,
    pub cpu_ms: u64,
    pub memory: u64,
    pub printed: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub key: i64,
    pub id: String,
    /// SHA-256 in hexadecimal digits.
    pub hash: String,
    pub bytes: u64,
    pub name: String,
    pub role: String,
    pub job: Option<i64>,
    pub created: i64,
    pub gone: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub key: i64,
    pub id: String,
    pub kind: String,
    pub conversation: Option<String>,
    pub run: Option<String>,
    pub question: u64,
    pub revision: u32,
    pub operation: u32,
    pub program: Option<String>,
    pub parameters: Value,
    pub environment: Value,
    pub began: i64,
    pub outcome: String,
    pub code: Option<String>,
    pub ms: Option<u64>,
    pub cpu_ms: Option<u64>,
    pub memory: Option<u64>,
    pub printed: Value,
}

/// What a checker has said about exactly these bytes.
#[derive(Clone, Debug)]
pub struct Verdict {
    pub key: i64,
    pub id: String,
    pub job: i64,
    pub stage: String,
    pub about: String,
    pub claim: String,
    pub assumes: Vec<String>,
    pub verdict: String,
    pub why: Option<String>,
    pub created: i64,
}

impl Verdict {
    /// Whether both are about the same files under the same names and from the same checker, in whatever version.
    pub fn is_about_the_same(&self, other: &Self) -> bool {
        let read = |one: &Self| serde_json::from_str::<Value>(&one.about).unwrap_or_default();
        let (one, other) = (read(self), read(other));
        ["checker", "names", "problem", "witness", "statement", "source"].iter().all(|part| one[part] == other[part])
    }
}

/// What is to be written down about a check.
pub struct Judged<'a> {
    pub stage: &'a str,
    pub about: &'a str,
    pub claim: &'a str,
    pub assumes: &'a [&'a str],
    pub verdict: &'a str,
    pub why: Option<&'a str>,
}

/// What somebody has for one conversation, or for everything.
#[derive(Clone, Copy)]
pub enum Which<'a> {
    All,
    Conversation(&'a str),
}

/// A place for what one job will make, and the room on the disk that it needs. Both are free again once this is dropped, also
/// if this process dies.
pub struct Room {
    directory: PathBuf,
    lock: Option<Lock>,
    pub bytes: u64,
}

impl Room {
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        remove(&self.directory);
        self.lock = None;
    }
}

const JOB: &str = "job.key, id, kind, conversation, run, question, revision, operation, program, parameters, environment, began, \
    outcome, code, ms, cpu_ms, memory, printed";

fn job(row: &Row<'_>) -> rusqlite::Result<Job> {
    let json = |at: usize| -> rusqlite::Result<Value> {
        let text: Option<String> = row.get(at)?;
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    };
    Ok(Job {
        key: row.get(0)?,
        id: row.get(1)?,
        kind: row.get(2)?,
        conversation: row.get(3)?,
        run: row.get(4)?,
        question: row.get(5)?,
        revision: row.get(6)?,
        operation: row.get(7)?,
        program: row.get(8)?,
        parameters: json(9)?,
        environment: json(10)?,
        began: row.get(11)?,
        outcome: row.get(12)?,
        code: row.get(13)?,
        ms: row.get(14)?,
        cpu_ms: row.get(15)?,
        memory: row.get(16)?,
        printed: json(17)?,
    })
}

const ARTIFACT: &str = "artifact.key, artifact.id, artifact.hash, artifact.bytes, artifact.name, artifact.role, artifact.job, \
    artifact.created, artifact.gone";

fn artifact(row: &Row<'_>) -> rusqlite::Result<Artifact> {
    Ok(Artifact {
        key: row.get(0)?,
        id: row.get(1)?,
        hash: row.get(2)?,
        bytes: row.get(3)?,
        name: row.get(4)?,
        role: row.get(5)?,
        job: row.get(6)?,
        created: row.get(7)?,
        gone: row.get(8)?,
    })
}

const VERDICT: &str =
    "verdict.key, verdict.id, verdict.job, stage, about, claim, assumes, verdict.verdict, why, verdict.created";

fn verdict(row: &Row<'_>) -> rusqlite::Result<Verdict> {
    let assumes: String = row.get(6)?;
    Ok(Verdict {
        key: row.get(0)?,
        id: row.get(1)?,
        job: row.get(2)?,
        stage: row.get(3)?,
        about: row.get(4)?,
        claim: row.get(5)?,
        assumes: serde_json::from_str(&assumes).unwrap_or_default(),
        verdict: row.get(7)?,
        why: row.get(8)?,
        created: row.get(9)?,
    })
}

/// An ID that says nothing about what it stands for. People have to type it, so it is short, and the file refuses a second one.
fn fresh(kind: &str) -> Result<String, Refusal> {
    opaque().map(|name| format!("{kind}-{}", &name[..12])).map_err(storage)
}

impl Archive {
    /// Whether anything was ever kept. Files without records are something as well, and whoever opens this hears of it.
    /// If nobody can look, that is no reason to say that there is nothing.
    pub fn exists(home: &Path) -> Result<bool, Refusal> {
        let root = home.join("artifacts");
        Ok(root.join(FILE).try_exists().map_err(|_| "evidence_unreadable")? || has_contents(&root)?)
    }

    /// Removes the half files of a Lemma that has died while it made them. Nobody comes back to those.
    pub fn sweep(home: &Path) {
        let root = home.join("artifacts");
        sweep(&root.join("stage"), &root.join("locks"));
    }

    /// Opens what is there for one application, or begins it.
    pub fn open(home: &Path, scope: &str, wall: Wall) -> Result<Self, Refusal> {
        let root = home.join("artifacts");
        fs::create_dir_all(&root).map_err(storage)?;
        if root.as_os_str().len() > DEEP {
            return Err("evidence_deep");
        }
        let file = root.join(FILE);
        // A new file in this place would only be in the way of the right one.
        if !file.is_file() && has_contents(&root)? {
            return Err("evidence_missing");
        }
        let mut db = Connection::open(file).map_err(refusal)?;
        prepare(&mut db, scope, &root)?;
        let root = lemma_exec::place::real(&root).map_err(storage)?;
        Ok(Self { db, root, wall, said: Vec::new() })
    }

    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// How long it waits for others from here on.
    pub fn hurry(&self, is_hurried: bool) {
        let _ = self.db.busy_timeout(if is_hurried { SHORT } else { MOMENT });
    }

    fn write(&mut self) -> Result<(Transaction<'_>, i64), Refusal> {
        let now = (self.wall)();
        let transaction = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(refusal)?;
        Ok((transaction, now))
    }

    /// Where the bytes of an artifact are. Whoever reads them compares the hash.
    pub fn content(&self, hash: &str) -> PathBuf {
        content(&self.root, hash)
    }

    /// Whether there is a file of the right length for it. Whether that is still the same one takes much longer to say.
    pub fn has(&self, artifact: &Artifact) -> bool {
        fs::metadata(self.content(&artifact.hash)).is_ok_and(|about| about.len() == artifact.bytes)
    }

    /// Whether the bytes are still the ones that were kept. This reads all of them.
    pub fn is_intact(&self, artifact: &Artifact) -> io::Result<bool> {
        let mut file = fs::File::open(self.content(&artifact.hash))?;
        Ok(file.metadata()?.len() == artifact.bytes && hex(&sum(&mut file)?) == artifact.hash)
    }

    /// Makes room for so many bytes, if they fit on the disk together with what others have been promised and `floor`.
    pub fn reserve(&self, bytes: u64, floor: u64) -> Result<Room, Refusal> {
        let (stage, locks) = (self.root.join("stage"), self.root.join("locks"));
        fs::create_dir_all(&stage).map_err(storage)?;
        let _alone = vault::lock(&self.root.join("room"), MOMENT).map_err(|_| "evidence_busy")?;
        let others = sweep(&stage, &locks);
        let mut promised = 0_u64;
        for other in &others {
            let name = other.file_name().and_then(|name| name.to_str());
            let all = name.and_then(|name| name.split_once('-')?.1.parse::<u64>().ok()).unwrap_or(LARGEST);
            let (there, _) = measure([&**other].into_iter(), u64::MAX - 1, u64::MAX - 1);
            promised = promised.saturating_add(all.saturating_sub(there));
        }
        if others.is_empty() {
            self.tidy();
        }
        let needed = bytes.saturating_add(promised).saturating_add(floor);
        if free(&self.root).is_none_or(|free| free < needed) {
            return Err("disk_low");
        }
        let name = format!("{}-{bytes}", &opaque().map_err(storage)?[..12]);
        let lock = Lock::new(&locks, &name).map_err(storage)?;
        let directory = stage.join(&name);
        fs::create_dir(&directory).map_err(storage)?;
        Ok(Room { directory, lock: Some(lock), bytes })
    }

    /// Removes contents that no record knows: Lemma has died after it had moved a file and before it could write that down, or
    /// after somebody had removed the record. Only while nobody else has a [`Room`]. A content that is sealed was on record
    /// once. If it is not any more, then these are old records, and nobody has asked for it to go.
    fn tidy(&self) {
        for entry in fs::read_dir(self.root.join("objects")).into_iter().flatten().flatten() {
            let place = entry.path();
            match (is_needed(&self.db, &entry.file_name().to_string_lossy()), is_sealed(&place)) {
                (Ok(false), Some(false) | None) => drop(forget(&place)),
                (Ok(true), Some(false)) => drop(seal(&place, true)),
                _ => {}
            }
        }
    }

    fn place(&self, hash: &str) -> PathBuf {
        self.root.join("objects").join(hash)
    }

    /// Writes down what is about to be carried out, before it is. Returns its key and its ID.
    pub fn begin(&mut self, begin: &Begin<'_>) -> Result<(i64, String), Refusal> {
        let id = fresh("job")?;
        let hash =
            begin.program.map(|text| sum(&mut text.as_bytes()).map(|hash| hex(&hash))).transpose().map_err(storage)?;
        let (transaction, now) = self.write()?;
        if let (Some(hash), Some(text)) = (&hash, begin.program) {
            transaction
                .execute("INSERT OR IGNORE INTO program VALUES (?1, ?2)", params![hash, text])
                .map_err(refusal)?;
        }
        let Whence { conversation, run, question, revision, operation } = begin.whence;
        // A check that was cut short is done again when somebody goes on. Whatever was open about it is over then.
        lost(&transaction, run.as_deref(), *operation)?;
        let sql = "INSERT INTO job (id, kind, conversation, run, question, revision, operation, program, parameters, \
            environment, began) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";
        let (parameters, environment) = (begin.parameters.to_string(), begin.environment.to_string());
        let values = params![
            id,
            begin.kind,
            conversation,
            run,
            question,
            revision,
            operation,
            hash,
            parameters,
            environment,
            now
        ];
        transaction.execute(sql, values).map_err(refusal)?;
        let key = transaction.last_insert_rowid();
        for (artifact, role) in begin.uses {
            let values = params![key, artifact.key, role];
            transaction.execute("INSERT OR IGNORE INTO used VALUES (?1, ?2, ?3)", values).map_err(refusal)?;
        }
        transaction.commit().map_err(refusal)?;
        Ok((key, id))
    }

    /// Writes down how it has ended, together with what it has made.
    pub fn end(&mut self, job: i64, ended: &Ended, made: &[(String, String, u64)]) -> Result<Vec<Artifact>, Refusal> {
        let ids = made.iter().map(|_| fresh("art")).collect::<Result<Vec<_>, _>>()?;
        let root = self.root.clone();
        let (transaction, now) = self.write()?;
        let sql =
            "UPDATE job SET outcome = ?2, code = ?3, ms = ?4, cpu_ms = ?5, memory = ?6, printed = ?7 WHERE key = ?1";
        let Ended { outcome, code, ms, cpu_ms, memory, printed } = ended;
        let values = params![job, outcome, code, ms, cpu_ms, memory, printed.to_string()];
        transaction.execute(sql, values).map_err(refusal)?;
        for (id, (name, hash, bytes)) in ids.iter().zip(made) {
            is_there(&content(&root, hash), *bytes)?;
            insert(&transaction, id, hash, *bytes, name, "output", Some(job), now)?;
        }
        transaction.commit().map_err(refusal)?;
        made.iter().for_each(|(_, hash, _)| drop(seal(&self.place(hash), true)));
        ids.iter().map(|id| self.find(id)?.ok_or("evidence_damaged")).collect()
    }

    /// Nobody knows how these have ended, and nobody will. Returns what is there of them all the same.
    pub fn lose(&mut self, run: &str, operation: u32) -> Result<Vec<Artifact>, Refusal> {
        lost(&self.db, Some(run), operation)?;
        let sql = format!(
            "SELECT {ARTIFACT} FROM artifact JOIN job ON job.key = artifact.job \
            WHERE run = ?1 AND operation = ?2 AND gone IS NULL ORDER BY artifact.key"
        );
        let mut statement = self.db.prepare(&sql).map_err(refusal)?;
        let rows = statement.query_map(params![run, operation], artifact).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// Takes a file with at most so many bytes that a program has made, see [`publish`]. It counts once [`end`](Self::end) has
    /// written it down.
    pub fn take(&self, file: &Path, most: u64) -> io::Result<(String, u64)> {
        let (hash, bytes) = publish(file, most, &self.root.join("objects"))?;
        Ok((hex(&hash), bytes))
    }

    /// Keeps a copy of a file of the user, unless somebody ends that.
    pub fn add(&mut self, file: &Path, name: &str, floor: u64, halt: &Halt) -> Result<Artifact, Refusal> {
        let mut from = fs::File::open(file).map_err(|_| "file_unreadable")?;
        let about = from.metadata().map_err(|_| "file_unreadable")?;
        if !about.is_file() || about.len() > LARGEST {
            return Err("file_unfit");
        }
        // Somebody can still be writing to it. No more than this is taken, and the hash is that of the copy.
        let room = self.reserve(about.len(), floor)?;
        let to = room.directory().join("copy");
        let mut from = halt.over(io::Read::take(&mut from, about.len()));
        let copied = fs::File::create_new(&to).and_then(|mut to| io::copy(&mut from, &mut to));
        if halt.is_over() {
            return Err("stopped");
        }
        if copied.map_err(storage)? != about.len() {
            return Err("file_changed");
        }
        let (hash, bytes) = self.take(&to, room.bytes).map_err(storage)?;
        let id = fresh("art")?;
        let content = self.content(&hash);
        let (transaction, now) = self.write()?;
        is_there(&content, bytes)?;
        insert(&transaction, &id, &hash, bytes, name, "input", None, now)?;
        transaction.commit().map_err(refusal)?;
        let _ = seal(&self.place(&hash), true);
        self.find(&id)?.ok_or("evidence_damaged")
    }

    pub fn find(&self, id: &str) -> Result<Option<Artifact>, Refusal> {
        let sql = format!("SELECT {ARTIFACT} FROM artifact WHERE id = ?1");
        self.db.query_row(&sql, [id], artifact).optional().map_err(refusal)
    }

    /// Whether a program has left these bytes, and they are still kept.
    pub fn has_made(&self, hash: &str) -> Result<bool, Refusal> {
        let sql =
            format!("SELECT {ARTIFACT} FROM artifact WHERE hash = ?1 AND job IS NOT NULL AND gone IS NULL LIMIT 1");
        let made = self.db.query_row(&sql, [hash], artifact).optional().map_err(refusal)?;
        Ok(made.is_some_and(|one| self.has(&one)))
    }

    pub fn artifacts(&self, which: Which<'_>) -> Result<Vec<Artifact>, Refusal> {
        let sql = format!(
            "SELECT {ARTIFACT} FROM artifact LEFT JOIN job ON job.key = artifact.job \
            WHERE ?1 IS NULL OR conversation = ?1 ORDER BY artifact.key"
        );
        self.rows(&sql, which, artifact)
    }

    pub fn verdicts(&self, which: Which<'_>) -> Result<Vec<Verdict>, Refusal> {
        let sql = format!(
            "SELECT {VERDICT} FROM verdict JOIN job ON job.key = verdict.job \
            WHERE ?1 IS NULL OR conversation = ?1 ORDER BY verdict.key"
        );
        self.rows(&sql, which, verdict)
    }

    pub fn jobs(&self, which: Which<'_>) -> Result<Vec<Job>, Refusal> {
        let sql = format!("SELECT {JOB} FROM job WHERE ?1 IS NULL OR conversation = ?1 ORDER BY key");
        self.rows(&sql, which, job)
    }

    fn rows<T>(
        &self,
        sql: &str,
        which: Which<'_>,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, Refusal> {
        let one = if let Which::Conversation(one) = which { Some(one) } else { None };
        let mut statement = self.db.prepare(sql).map_err(refusal)?;
        let rows = statement.query_map([one], read).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// All rows that have to do with one other thing.
    fn about<T>(
        &self,
        sql: &str,
        key: i64,
        read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, Refusal> {
        let mut statement = self.db.prepare(sql).map_err(refusal)?;
        let rows = statement.query_map([key], read).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// What a job has left.
    pub fn made_by(&self, job: i64) -> Result<Vec<Artifact>, Refusal> {
        self.about(&format!("SELECT {ARTIFACT} FROM artifact WHERE job = ?1 ORDER BY key"), job, artifact)
    }

    /// Everything that has read an artifact, and as what.
    pub fn used_in(&self, artifact: &Artifact) -> Result<Vec<(Job, String)>, Refusal> {
        let sql = format!(
            "SELECT {JOB}, used.role FROM used JOIN job ON job.key = used.job WHERE used.artifact = ?1 ORDER BY job.key"
        );
        self.about(&sql, artifact.key, |row| Ok((job(row)?, row.get(18)?)))
    }

    pub fn verdicts_about(&self, artifact: &Artifact) -> Result<Vec<Verdict>, Refusal> {
        let sql = format!(
            "SELECT DISTINCT {VERDICT} FROM verdict JOIN used ON used.job = verdict.job WHERE used.artifact = ?1 \
            ORDER BY verdict.key"
        );
        self.about(&sql, artifact.key, verdict)
    }

    /// What a checker has said when it was carried out as this.
    pub fn verdicts_of(&self, job: i64) -> Result<Vec<Verdict>, Refusal> {
        self.about(&format!("SELECT {VERDICT} FROM verdict WHERE job = ?1 ORDER BY key"), job, verdict)
    }

    /// The IDs of what was accepted there.
    pub fn accepted_by(&self, job: i64) -> Result<Vec<String>, Refusal> {
        let accepted = self.verdicts_of(job)?.into_iter().filter(|one| one.verdict == "accepted");
        Ok(accepted.map(|one| one.id).collect())
    }

    pub fn job_named(&self, id: &str) -> Result<Option<Job>, Refusal> {
        let sql = format!("SELECT {JOB} FROM job WHERE id = ?1");
        self.db.query_row(&sql, [id], job).optional().map_err(refusal)
    }

    pub fn job(&self, key: i64) -> Result<Job, Refusal> {
        self.db.query_row(&format!("SELECT {JOB} FROM job WHERE key = ?1"), [key], job).map_err(refusal)
    }

    pub fn program(&self, hash: &str) -> Result<String, Refusal> {
        self.db.query_row("SELECT text FROM program WHERE hash = ?1", [hash], |row| row.get(0)).map_err(refusal)
    }

    /// What went into a job, and as what.
    pub fn uses(&self, job: i64) -> Result<Vec<(Artifact, String)>, Refusal> {
        let sql = format!(
            "SELECT {ARTIFACT}, used.role FROM used JOIN artifact ON artifact.key = used.artifact WHERE used.job = ?1 \
            ORDER BY CAST(used.role AS INTEGER), used.role"
        );
        let mut statement = self.db.prepare(&sql).map_err(refusal)?;
        let rows = statement.query_map([job], |row| Ok((artifact(row)?, row.get(9)?))).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    pub fn verdict(&self, id: &str) -> Result<Option<Verdict>, Refusal> {
        let sql = format!("SELECT {VERDICT} FROM verdict WHERE id = ?1");
        self.db.query_row(&sql, [id], verdict).optional().map_err(refusal)
    }

    /// What the same checker has said to this process in this conversation about the same files before. One without a result
    /// says nothing, and neither do two that contradict each other. Those of other conversations go with them.
    pub fn judged(&self, about: &str, conversation: Option<&str>) -> Result<Vec<Verdict>, Refusal> {
        let same = self.said.iter().filter(|one| one.about == about && one.verdict != "inconclusive");
        let same: Vec<_> = same.collect();
        if same.iter().any(|one| one.verdict != same[0].verdict) {
            return Ok(Vec::new());
        }
        // Somebody can have removed the record of it, and then nobody could look at what an answer cites.
        let sql = "SELECT EXISTS (SELECT 1 FROM verdict JOIN job ON job.key = verdict.job WHERE verdict.id = ?1 AND \
            job.conversation IS ?2)";
        let mut all = Vec::new();
        for one in same {
            if self.db.query_row(sql, params![one.id, conversation], |row| row.get(0)).map_err(refusal)? {
                all.push(one.clone());
            }
        }
        Ok(all)
    }

    /// What was said under this name since this was opened.
    pub fn heard(&self, id: &str) -> Option<&Verdict> {
        self.said.iter().find(|one| one.id == id)
    }

    /// Writes down what a checker has said, together with how it has ended.
    pub fn judge(&mut self, job: i64, ended: &Ended, judged: &Judged<'_>) -> Result<Verdict, Refusal> {
        let id = fresh("ev")?;
        let (transaction, now) = self.write()?;
        let sql =
            "UPDATE job SET outcome = ?2, code = ?3, ms = ?4, cpu_ms = ?5, memory = ?6, printed = ?7 WHERE key = ?1";
        let Ended { outcome, code, ms, cpu_ms, memory, printed } = ended;
        let values = params![job, outcome, code, ms, cpu_ms, memory, printed.to_string()];
        transaction.execute(sql, values).map_err(refusal)?;
        let Judged { stage, about, claim, assumes, verdict, why } = judged;
        let sql = "INSERT INTO verdict (id, job, stage, about, claim, assumes, verdict, why, created) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let values = params![id, job, stage, about, claim, json!(assumes).to_string(), verdict, why, now];
        transaction.execute(sql, values).map_err(refusal)?;
        let key = transaction.last_insert_rowid();
        transaction.commit().map_err(refusal)?;
        let [stage, about, claim, verdict] = [stage, about, claim, verdict].map(|text| (*text).to_owned());
        let (assumes, why) = (assumes.iter().map(|text| (*text).to_owned()).collect(), why.map(str::to_owned));
        let verdict = Verdict { key, id, job, stage, about, claim, assumes, verdict, why, created: now };
        self.said.push(verdict.clone());
        Ok(verdict)
    }

    /// Somebody has asked for this verdict for this version of a question. Returns whether that is new. The same said about the
    /// same bytes under other names is not.
    pub fn apply(&mut self, verdict: &Verdict, run: &str, revision: u32) -> Result<bool, Refusal> {
        let (transaction, _) = self.write()?;
        let sql = "SELECT NOT EXISTS (SELECT 1 FROM applied JOIN verdict ON verdict.key = applied.verdict WHERE run = ?1 AND \
            revision = ?2 AND verdict.verdict = ?3 AND json_remove(about, '$.names') = json_remove(?4, '$.names'))";
        let values = params![run, revision, verdict.verdict, verdict.about];
        let is_new = transaction.query_row(sql, values, |row| row.get(0)).map_err(refusal)?;
        let sql = "INSERT OR IGNORE INTO applied VALUES (?1, ?2, ?3)";
        transaction.execute(sql, params![verdict.key, run, revision]).map_err(refusal)?;
        transaction.commit().map_err(refusal)?;
        Ok(is_new)
    }

    /// The programs in this language that have run for this question, the first of them first.
    pub fn earlier(&self, run: &str, kind: &str) -> Result<Vec<String>, Refusal> {
        let sql = "SELECT id FROM job WHERE run = ?1 AND kind = ?2 ORDER BY key";
        let mut statement = self.db.prepare(sql).map_err(refusal)?;
        let rows = statement.query_map([run, kind], |row| row.get(0)).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// The jobs of this kind that are about the formula with this SHA-256: those of the same conversation, or of the same
    /// question if that is saved nowhere. The latest first.
    pub fn about_formula(&self, whence: &Whence, kind: &str, formula: &str) -> Result<Vec<Job>, Refusal> {
        let sql = format!(
            "SELECT {JOB} FROM job WHERE kind = ?1 AND json_extract(parameters, '$.formula') = ?2 AND conversation IS ?3 AND \
            (?3 IS NOT NULL OR run IS ?4) ORDER BY key DESC"
        );
        let mut statement = self.db.prepare(&sql).map_err(refusal)?;
        let rows =
            statement.query_map(params![kind, formula, whence.conversation, whence.run], job).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// For which versions of which questions somebody has asked for it.
    pub fn applied(&self, verdict: &Verdict) -> Result<Vec<(String, u32)>, Refusal> {
        let sql = "SELECT run, revision FROM applied WHERE verdict = ?1 ORDER BY run, revision";
        let mut statement = self.db.prepare(sql).map_err(refusal)?;
        let rows = statement.query_map([verdict.key], |row| Ok((row.get(0)?, row.get(1)?))).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// The accepted checks that need the bytes of this artifact, whoever else has the same.
    pub fn needed_by(&self, artifact: &Artifact) -> Result<Vec<String>, Refusal> {
        let sql = "SELECT DISTINCT verdict.id FROM verdict JOIN used ON used.job = verdict.job JOIN artifact ON \
            artifact.key = used.artifact WHERE artifact.key = ?1 AND verdict.verdict = 'accepted' ORDER BY verdict.key";
        let mut statement = self.db.prepare(sql).map_err(refusal)?;
        let rows = statement.query_map([artifact.key], |row| row.get(0)).map_err(refusal)?;
        rows.collect::<rusqlite::Result<_>>().map_err(refusal)
    }

    /// Removes the bytes of an artifact. That it was there, and what was said about it, stays on record, unless nothing was ever
    /// done with it. Returns how many bytes are free now: none if another artifact has the same, and nothing at all if somebody has
    /// it open, so that it goes later.
    pub fn remove(&mut self, artifact: &Artifact) -> Result<Option<u64>, Refusal> {
        let root = self.root.join("objects");
        let _alone = vault::lock(&self.root.join("room"), MOMENT).map_err(|_| "evidence_busy")?;
        let (transaction, now) = self.write()?;
        let place = root.join(&artifact.hash);
        let sql = "UPDATE artifact SET gone = ?2 WHERE key = ?1 AND gone IS NULL";
        transaction.execute(sql, params![artifact.key, now]).map_err(refusal)?;
        let sql = "DELETE FROM artifact WHERE key = ?1 AND job IS NULL AND NOT EXISTS (SELECT 1 FROM used WHERE \
            used.artifact = artifact.key)";
        transaction.execute(sql, [artifact.key]).map_err(refusal)?;
        let is_needed = is_needed(&transaction, &artifact.hash)?;
        if !is_needed {
            // If Lemma dies after this, the bytes go the next time that somebody tidies up.
            let _ = seal(&place, false);
        }
        transaction.commit().map_err(refusal)?;
        Ok(match is_needed {
            true => Some(0),
            false => self.free(&artifact.hash)?.then_some(artifact.bytes),
        })
    }

    /// Removes bytes that no record knows any more. Returns whether they are gone.
    fn free(&mut self, hash: &str) -> Result<bool, Refusal> {
        let place = self.place(hash);
        // Whoever is about to write down that the same bytes are there again has to wait, and then sees that they are not.
        let (transaction, _) = self.write()?;
        Ok(is_needed(&transaction, hash)? || forget(&place).is_ok())
    }

    /// Removes everything that belongs to a conversation, with its records. What others use as well stays until they are gone too.
    pub fn delete(&mut self, conversation: &str) -> Result<(), Refusal> {
        self.abandon("conversation = ?1", conversation)
    }

    /// Removes the record of a program or of a check. What others need of it stays until they are gone too.
    pub fn forget(&mut self, job: &Job) -> Result<(), Refusal> {
        self.abandon("id = ?1", &job.id)
    }

    fn abandon(&mut self, which: &str, value: &str) -> Result<(), Refusal> {
        let _alone = vault::lock(&self.root.join("room"), MOMENT).map_err(|_| "evidence_busy")?;
        let (root, mut hashes) = (self.root.join("objects"), BTreeSet::new());
        let (transaction, _) = self.write()?;
        let sql = format!("UPDATE job SET conversation = '{ABANDONED}', run = NULL WHERE {which}");
        transaction.execute(&sql, [value]).map_err(refusal)?;
        // The last ones first: what they have read is needed by nobody after that.
        loop {
            let of = format!(
                "(SELECT key FROM job WHERE conversation = '{ABANDONED}' AND NOT EXISTS (SELECT 1 FROM artifact WHERE \
                artifact.job = job.key))"
            );
            let own = format!(
                "artifact WHERE job IN (SELECT key FROM job WHERE conversation = '{ABANDONED}') AND NOT EXISTS (SELECT 1 FROM \
                used WHERE used.artifact = artifact.key)"
            );
            {
                let mut statement = transaction.prepare(&format!("SELECT hash FROM {own}")).map_err(refusal)?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0)).map_err(refusal)?;
                hashes.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(refusal)?);
            }
            let steps = [
                format!("DELETE FROM {own}"),
                format!("DELETE FROM applied WHERE verdict IN (SELECT key FROM verdict WHERE job IN {of})"),
                format!("DELETE FROM verdict WHERE job IN {of}"),
                format!("DELETE FROM used WHERE job IN {of}"),
                format!("DELETE FROM job WHERE key IN {of}"),
            ];
            let mut count = 0;
            for step in &steps {
                count += transaction.execute(step, []).map_err(refusal)?;
            }
            if count == 0 {
                break;
            }
        }
        let sql = "DELETE FROM program WHERE NOT EXISTS (SELECT 1 FROM job WHERE job.program = program.hash)";
        transaction.execute(sql, []).map_err(refusal)?;
        let mut left = Vec::new();
        for hash in hashes {
            if !is_needed(&transaction, &hash)? {
                let _ = seal(&root.join(&hash), false);
                left.push(hash);
            }
        }
        transaction.commit().map_err(refusal)?;
        // What somebody has open goes the next time that somebody tidies up.
        left.iter().try_for_each(|hash| self.free(hash).map(drop))
    }
}

/// Whether a record says that these bytes are there.
fn is_needed(db: &Connection, hash: &str) -> Result<bool, Refusal> {
    let sql = "SELECT EXISTS (SELECT 1 FROM artifact WHERE hash = ?1 AND gone IS NULL)";
    db.query_row(sql, [hash], |row| row.get(0)).map_err(refusal)
}

/// Whether there are kept files, whoever knows of them.
fn has_contents(root: &Path) -> Result<bool, Refusal> {
    match fs::read_dir(root.join("objects")) {
        Ok(mut all) => Ok(all.next().is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("evidence_unreadable"),
    }
}

fn lost(db: &Connection, run: Option<&str>, operation: u32) -> Result<(), Refusal> {
    let sql = "UPDATE job SET outcome = 'lost' WHERE outcome = 'open' AND run = ?1 AND operation = ?2";
    db.execute(sql, params![run, operation]).map(drop).map_err(refusal)
}

fn content(root: &Path, hash: &str) -> PathBuf {
    root.join("objects").join(hash).join(CONTENT)
}

/// Whether the bytes are where a record is about to say that they are. Nobody removes them while that is being written, but
/// somebody can have done so right before, because they were those of another artifact as well.
fn is_there(content: &Path, bytes: u64) -> Result<(), Refusal> {
    if fs::metadata(content).is_ok_and(|about| about.len() == bytes) { Ok(()) } else { Err("storage") }
}

#[expect(clippy::too_many_arguments, reason = "each of them is a column")]
fn insert(
    db: &Connection,
    id: &str,
    hash: &str,
    bytes: u64,
    name: &str,
    role: &str,
    job: Option<i64>,
    now: i64,
) -> Result<(), Refusal> {
    let sql = "INSERT INTO artifact (id, hash, bytes, name, role, job, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
    db.execute(sql, params![id, hash, bytes, name, role, job, now]).map(drop).map_err(refusal)
}

fn prepare(db: &mut Connection, scope: &str, root: &Path) -> Result<(), Refusal> {
    db.busy_timeout(MOMENT).map_err(refusal)?;
    let latest = MIGRATIONS.len() as i64;
    let check = |db: &Connection| {
        let sql = "SELECT application_id, user_version FROM pragma_application_id, pragma_user_version";
        match db.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?))).map_err(refusal)? {
            (0, 0) => Ok(0),
            (application, _) if application != APPLICATION => Err("evidence_damaged"),
            (_, version) if version > latest => Err("evidence_newer"),
            (_, version) => Ok(version),
        }
    };
    // SQLite does not wait for others when a file is new.
    let _alone = match check(db)? < latest {
        true => Some(vault::lock(&root.join("setup"), MOMENT).map_err(|_| "evidence_busy")?),
        false => None,
    };
    // Somebody has moved the records away or lost them. New ones would know nothing of these files.
    if check(db)? == 0 && has_contents(root)? {
        return Err("evidence_missing");
    }
    let settings = "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA temp_store = MEMORY; \
        PRAGMA cache_size = -512; PRAGMA foreign_keys = ON;";
    db.execute_batch(settings).map_err(refusal)?;
    if check(db)? < latest {
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(refusal)?;
        // Another process can have been faster.
        let version = check(&transaction)?;
        for step in &MIGRATIONS[version as usize..] {
            transaction.execute_batch(step).map_err(refusal)?;
        }
        if version == 0 {
            transaction.execute("INSERT INTO scope VALUES (?1)", [scope]).map_err(refusal)?;
        }
        let marks = format!("PRAGMA application_id = {APPLICATION}; PRAGMA user_version = {latest};");
        transaction.execute_batch(&marks).map_err(refusal)?;
        transaction.commit().map_err(refusal)?;
    }
    let owner: String = db.query_row("SELECT name FROM scope", [], |row| row.get(0)).map_err(refusal)?;
    if owner == scope { Ok(()) } else { Err("evidence_damaged") }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::sync::Arc;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let place = std::env::temp_dir().join(format!("lemma-evidence-{name}-{}", std::process::id()));
            remove(&place);
            fs::create_dir_all(&place).unwrap();
            Self(place)
        }

        fn open(&self) -> Archive {
            Archive::open(&self.0, "cli", Arc::new(|| 7)).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            remove(&self.0);
        }
    }

    fn whence(conversation: &str) -> Whence {
        let (conversation, run) = (Some(conversation.to_owned()), Some(format!("run-{conversation}")));
        Whence { conversation, run, question: 3, revision: 1, operation: 2 }
    }

    /// One program of a conversation that has made this.
    fn made(archive: &mut Archive, conversation: &str, text: &str, uses: &[(&Artifact, &str)]) -> Artifact {
        let whence = whence(conversation);
        let program = Some("print(1)");
        let (parameters, environment) = (json!({"seconds": 5}), json!({"python": "3.14"}));
        let begin = Begin { kind: "python", whence: &whence, program, parameters, environment, uses };
        let (job, _) = archive.begin(&begin).unwrap();
        let room = archive.reserve(100, 0).unwrap();
        let file = room.directory().join("out.json");
        fs::write(&file, text).unwrap();
        let (hash, bytes) = archive.take(&file, room.bytes).unwrap();
        let ended = Ended { outcome: "completed".into(), code: Some("0".into()), ms: 5, ..Ended::default() };
        archive.end(job, &ended, &[("out.json".into(), hash, bytes)]).unwrap().pop().unwrap()
    }

    #[test]
    fn what_was_made_is_there_with_where_it_comes_from() {
        let scratch = Scratch::new("made");
        let mut archive = scratch.open();
        let first = made(&mut archive, "a", "one", &[]);
        let second = made(&mut archive, "a", "one", &[(&first, "0")]);
        let other = made(&mut archive, "b", "two", &[]);
        assert!(first.id != second.id && first.hash == second.hash && archive.is_intact(&first).unwrap());
        drop(archive);
        let archive = scratch.open();
        assert_eq!(archive.find(&second.id).unwrap().as_ref(), Some(&second));
        assert_eq!(archive.artifacts(Which::Conversation("a")).unwrap(), [first.clone(), second.clone()]);
        assert_eq!(archive.artifacts(Which::All).unwrap().len(), 3);
        let job = archive.job(second.job.unwrap()).unwrap();
        assert_eq!((&*job.outcome, job.revision, job.question, job.ms), ("completed", 1, 3, Some(5)));
        assert_eq!(archive.program(job.program.as_ref().unwrap()).unwrap(), "print(1)");
        assert_eq!(archive.uses(job.key).unwrap(), [(first, "0".to_owned())]);
        assert_eq!(fs::read_to_string(archive.content(&other.hash)).unwrap(), "two");
        assert_eq!(fs::read_dir(archive.folder().join("stage")).unwrap().count(), 0);
        assert!(matches!(Archive::open(&scratch.0, "host-x", Arc::new(|| 7)), Err("evidence_damaged")));
    }

    #[test]
    fn nobody_gets_room_that_somebody_else_was_promised() {
        let scratch = Scratch::new("room");
        let archive = scratch.open();
        let there = free(archive.folder()).unwrap();
        // Others use this disk as well while this runs.
        let (most, slack) = (there / 2, there / 10);
        let first = archive.reserve(most, slack).unwrap();
        assert_eq!(archive.reserve(most, slack).err(), Some("disk_low"));
        assert_eq!(archive.reserve(0, u64::MAX).err(), Some("disk_low"));
        drop(first);
        drop(archive.reserve(most, slack).unwrap());
        // A Lemma that has died has left this, and nobody has a lock for it.
        fs::create_dir(archive.folder().join(format!("stage/dead-{there}"))).unwrap();
        drop(archive.reserve(most, slack).unwrap());
        assert_eq!(fs::read_dir(archive.folder().join("stage")).unwrap().count(), 0);
    }

    #[test]
    fn a_file_that_nobody_has_written_down_goes_and_every_other_one_stays() {
        let scratch = Scratch::new("tidy");
        let mut archive = scratch.open();
        let kept = made(&mut archive, "a", "kept", &[]);
        let room = archive.reserve(100, 0).unwrap();
        fs::write(room.directory().join("x"), "lost").unwrap();
        let (lost, _) = archive.take(&room.directory().join("x"), 100).unwrap();
        // As long as somebody works, nobody knows whether it will be written down.
        drop(archive.reserve(100, 0).unwrap());
        assert!(archive.content(&lost).exists());
        drop(room);
        drop(archive.reserve(100, 0).unwrap());
        assert!(!archive.content(&lost).exists() && archive.is_intact(&kept).unwrap());
    }

    /// Whoever keeps nothing at all, or has used up all that was promised, is somebody as well.
    #[test]
    fn nothing_is_tidied_up_while_anybody_works() {
        let scratch = Scratch::new("alone");
        let archive = scratch.open();
        let (empty, full) = (archive.reserve(0, 0).unwrap(), archive.reserve(4, 0).unwrap());
        fs::write(empty.directory().join("x"), "").unwrap();
        let (hash, _) = archive.take(&empty.directory().join("x"), 0).unwrap();
        fs::write(full.directory().join("x"), "full").unwrap();
        drop(archive.reserve(1, 0).unwrap());
        assert!(archive.content(&hash).exists());
        drop(empty);
        drop(archive.reserve(1, 0).unwrap());
        assert!(archive.content(&hash).exists());
    }

    /// The same bytes were there already, and somebody removes them right before they get another name.
    #[test]
    fn nothing_is_written_down_that_is_not_there() {
        let scratch = Scratch::new("there");
        let mut archive = scratch.open();
        let first = made(&mut archive, "a", "same", &[]);
        let room = archive.reserve(100, 0).unwrap();
        fs::write(room.directory().join("x"), "same").unwrap();
        let (hash, bytes) = archive.take(&room.directory().join("x"), 100).unwrap();
        archive.remove(&first).unwrap();
        let ended = Ended { outcome: "completed".into(), ..Ended::default() };
        let made = [("x".to_owned(), hash, bytes)];
        assert_eq!(archive.end(first.job.unwrap(), &ended, &made).err(), Some("storage"));
        assert_eq!(archive.artifacts(Which::All).unwrap().len(), 1);
    }

    #[test]
    fn removing_one_leaves_what_others_need() {
        let scratch = Scratch::new("remove");
        let mut archive = scratch.open();
        let (one, same) = (made(&mut archive, "a", "same", &[]), made(&mut archive, "b", "same", &[]));
        assert_eq!(archive.remove(&one).unwrap(), Some(0));
        assert!(archive.is_intact(&same).unwrap());
        assert!(archive.find(&one.id).unwrap().unwrap().gone.is_some());
        // Somebody reads it without letting others remove it, or has something else in that folder.
        let place = archive.place(&same.hash);
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(archive.content(&same.hash)).unwrap();
        fs::write(place.join("note.txt"), "mine").unwrap();
        assert_eq!(archive.remove(&same).unwrap(), None);
        assert!(archive.find(&same.id).unwrap().unwrap().gone.is_some() && archive.content(&same.hash).exists());
        drop(archive.reserve(1, 0).unwrap());
        assert!(archive.content(&same.hash).exists());
        drop(held);
        drop(archive.reserve(1, 0).unwrap());
        assert!(!archive.content(&same.hash).exists());
        assert_eq!(fs::read_to_string(place.join("note.txt")).unwrap(), "mine");
        // The same can come back after that.
        let again = made(&mut archive, "b", "same", &[]);
        assert!(archive.is_intact(&again).unwrap() && archive.find(&same.id).unwrap().unwrap().gone.is_some());
        // Nobody has ever done anything with this one, so nothing is left to say about it.
        let own = scratch.0.join("own.txt");
        fs::write(&own, "own").unwrap();
        let mine = archive.add(&own, "own.txt", 0, &Halt::default()).unwrap();
        assert_eq!((archive.remove(&mine).unwrap(), archive.find(&mine.id).unwrap()), (Some(3), None));
    }

    /// Without the records nobody knows what these files are. That is no reason to take them away.
    #[test]
    fn nothing_goes_because_the_records_are_gone_or_old() {
        let scratch = Scratch::new("lost");
        let mut archive = scratch.open();
        let first = made(&mut archive, "a", "first", &[]);
        drop(archive);
        let (file, old) = (scratch.0.join("artifacts").join(FILE), scratch.0.join("old.db"));
        fs::copy(&file, &old).unwrap();
        let mut archive = scratch.open();
        let second = made(&mut archive, "a", "second", &[]);
        let contents = [&first, &second].map(|one| archive.content(&one.hash));
        drop(archive);
        let new = scratch.0.join("new.db");
        fs::rename(&file, &new).unwrap();
        for is_there in [false, true] {
            if is_there {
                fs::write(&file, "").unwrap();
            }
            assert!(Archive::exists(&scratch.0).unwrap());
            assert!(matches!(Archive::open(&scratch.0, "cli", Arc::new(|| 7)), Err("evidence_missing")));
            assert_eq!(fs::metadata(&file).ok().map(|about| about.len()), is_there.then_some(0));
            assert!(contents.iter().all(|content| content.exists()));
        }
        // A copy from before the second one was made.
        fs::copy(&old, &file).unwrap();
        let mut archive = scratch.open();
        drop(archive.reserve(1, 0).unwrap());
        assert!(contents.iter().all(|content| content.exists()));
        // Whoever makes the same again has it again.
        let again = made(&mut archive, "a", "second", &[]);
        assert!(archive.is_intact(&again).unwrap());
        drop(archive);
        fs::copy(&new, &file).unwrap();
        let archive = scratch.open();
        assert!(archive.is_intact(&first).unwrap() && archive.is_intact(&second).unwrap());
    }

    #[test]
    fn a_folder_that_windows_could_not_reach_is_refused_at_once() {
        let scratch = Scratch::new("deep");
        let deep = scratch.0.join("x".repeat(160));
        fs::create_dir_all(&deep).unwrap();
        assert!(matches!(Archive::open(&deep, "cli", Arc::new(|| 7)), Err("evidence_deep")));
    }

    #[test]
    fn whoever_stops_adding_a_file_keeps_nothing() {
        let scratch = Scratch::new("halt");
        let mut archive = scratch.open();
        let own = scratch.0.join("own.txt");
        fs::write(&own, "own").unwrap();
        let halt = Halt::default();
        halt.cancel.trip();
        assert_eq!(archive.add(&own, "own.txt", 0, &halt).err(), Some("stopped"));
        assert!(archive.artifacts(Which::All).unwrap().is_empty());
        assert_eq!(fs::read_dir(archive.folder().join("stage")).unwrap().count(), 0);
    }

    /// B has read what A has left, and C what B has left.
    #[test]
    fn what_a_deleted_conversation_leaves_goes_with_the_last_one_that_needs_it() {
        for order in [["a", "b", "c"], ["c", "b", "a"], ["b", "a", "c"], ["a", "c", "b"]] {
            let scratch = Scratch::new("chain");
            let mut archive = scratch.open();
            let first = made(&mut archive, "a", "first", &[]);
            let alone = made(&mut archive, "a", "alone", &[]);
            let second = made(&mut archive, "b", "second", &[(&first, "1")]);
            let third = made(&mut archive, "c", "third", &[(&second, "1")]);
            let all = [("a", first), ("b", second), ("c", third)];
            let mut deleted = Vec::new();
            for name in order {
                archive.delete(name).unwrap();
                deleted.push(name);
                assert_eq!(archive.content(&alone.hash).exists(), !deleted.contains(&"a"));
                for (at, (own, artifact)) in all.iter().enumerate() {
                    // It stays as long as anybody is there who stands on it.
                    let is_needed = all[at..].iter().any(|(other, _)| !deleted.contains(other));
                    assert_eq!(archive.content(&artifact.hash).exists(), is_needed, "{order:?} {name} {own}");
                    assert_eq!(archive.find(&artifact.id).unwrap().is_some(), is_needed);
                }
            }
            assert!(archive.jobs(Which::All).unwrap().is_empty());
            let programs = archive.db.query_row("SELECT count(*) FROM program", [], |row| row.get::<_, i64>(0));
            assert_eq!(programs.unwrap(), 0);
        }
    }

    #[test]
    fn inputs_keep_the_order_in_which_a_program_got_them() {
        let scratch = Scratch::new("order");
        let mut archive = scratch.open();
        let all: Vec<_> = (1..=12).map(|at| made(&mut archive, "a", &format!("{at}"), &[])).collect();
        let roles: Vec<_> = (1..=12).map(|at| at.to_string()).collect();
        let uses: Vec<_> = all.iter().zip(roles.iter().map(|role| &**role)).collect();
        let last = made(&mut archive, "a", "sum", &uses);
        let used = archive.uses(last.job.unwrap()).unwrap();
        assert_eq!(
            used.iter().map(|(one, _)| &one.id).collect::<Vec<_>>(),
            all.iter().map(|one| &one.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_verdict_is_about_these_bytes_and_these_questions() {
        let scratch = Scratch::new("verdict");
        let mut archive = scratch.open();
        let (graph, witness) = (made(&mut archive, "a", "graph", &[]), made(&mut archive, "a", "witness", &[]));
        let mut check = |verdict: &str, about: &str| {
            let uses: &[(&Artifact, &str)] = &[(&graph, "problem"), (&witness, "witness")];
            let (whence, nothing) = (whence("a"), Value::Null);
            let (parameters, environment) = (nothing.clone(), nothing);
            let begin = Begin { kind: "coloring", whence: &whence, program: None, parameters, environment, uses };
            let (job, _) = archive.begin(&begin).unwrap();
            let assumes = &["nobody has looked at the question"];
            let judged = Judged { stage: "checked", about, claim: "it is proper", assumes, verdict, why: None };
            archive.judge(job, &Ended { outcome: "completed".into(), ..Ended::default() }, &judged).unwrap()
        };
        let [x, y, z, w] = ["x", "y", "z", "w"].map(|hash| json!({"problem": hash, "names": ["1", "2"]}).to_string());
        check("inconclusive", &x);
        let accepted = check("accepted", &x);
        check("rejected", &y);
        // Only one of these can be right.
        check("accepted", &z);
        check("rejected", &z);
        let renamed = check("accepted", &json!({"problem": "x", "names": ["3", "4"]}).to_string());
        assert_eq!(archive.judged(&x, Some("a")).unwrap()[0].id, accepted.id);
        for (about, conversation) in [(&z, Some("a")), (&w, Some("a")), (&x, Some("b")), (&x, None)] {
            assert!(archive.judged(about, conversation).unwrap().is_empty(), "{about}");
        }
        assert_eq!(archive.needed_by(&graph).unwrap()[0], accepted.id);
        assert!(archive.apply(&accepted, "r1", 0).unwrap() && !archive.apply(&accepted, "r1", 0).unwrap());
        assert!(archive.apply(&accepted, "r1", 1).unwrap());
        // The same bytes under other names are no news, but whoever looks for this verdict finds what asked for it.
        assert!(!archive.apply(&renamed, "r1", 1).unwrap() && archive.apply(&renamed, "r2", 1).unwrap());
        assert_eq!(archive.applied(&renamed).unwrap(), [("r1".to_owned(), 1), ("r2".to_owned(), 1)]);
        assert_eq!(archive.applied(&accepted).unwrap(), [("r1".to_owned(), 0), ("r1".to_owned(), 1)]);
        assert_eq!(archive.verdicts(Which::Conversation("a")).unwrap().len(), 6);
        // Whoever opens the file later finds the record, and has heard nothing. Whatever becomes of that changes nothing here.
        assert!(scratch.open().verdict(&accepted.id).unwrap().is_some());
        assert!(
            scratch.open().judged(&x, Some("a")).unwrap().is_empty() && scratch.open().heard(&accepted.id).is_none()
        );
        archive
            .db
            .execute("UPDATE verdict SET verdict = 'rejected', claim = 'it is none' WHERE id = ?1", [&accepted.id])
            .unwrap();
        let heard = &archive.judged(&x, Some("a")).unwrap()[0];
        assert_eq!((&*heard.id, &*heard.verdict, &*heard.claim), (&*accepted.id, "accepted", "it is proper"));
        // Another conversation has made something of it.
        let later = made(&mut archive, "b", "later", &[(&graph, "0")]);
        archive.delete("a").unwrap();
        assert!(archive.verdict(&accepted.id).unwrap().is_none() && archive.find(&witness.id).unwrap().is_none());
        assert!(!archive.content(&witness.hash).exists() && archive.is_intact(&graph).unwrap());
        let left = archive.job(graph.job.unwrap()).unwrap();
        assert_eq!((left.conversation.as_deref(), left.run), (Some(ABANDONED), None));
        archive.delete("b").unwrap();
        assert!(archive.find(&later.id).unwrap().is_none() && archive.find(&graph.id).unwrap().is_none());
        assert!(!archive.content(&graph.hash).exists());
    }
}
