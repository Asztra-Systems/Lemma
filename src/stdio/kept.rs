//! What programs of a host have left, what was checked about it, and the tools that they share with everybody here. A host gets
//! to all of that by its ID and never by a path of its own. Nothing in here asks a model or runs a program of one.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use lemma_exec::place::free;
use serde_json::{Value, json};

use super::bench::Place;
use super::durable::{Desk, clipped};
use super::errands::{Failed, Given, failed, troubled};
use crate::cancel::lock;
use crate::compute::evidence::{Artifact, FLOOR, Job, LARGEST, Verdict, Which};
use crate::compute::{Halt, Install, Leave, Requirement, Shelf, Step, Trouble, WANTED, usually};
use crate::connect::is_profile;
use crate::records::{self, Found};
use crate::store::Refusal;
use crate::tools;
use crate::vault::opaque;

const LISTED: u64 = 50;
const MOST_LISTED: u64 = 200;
/// What one answer has of a file. As text that is a third more.
const PIECE: u64 = 192 * 1024;
/// What one command can bring.
const BROUGHT: usize = 512 * 1024;
/// How much of a program or of its output one answer has.
const TEXT: usize = 64 * 1024;
/// Whatever a host has not finished by then was given up.
const STALE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const WRONG: Refusal = "invalid_request";

/// How long each file is that is on its way here, by its hash.
pub(super) type Transfers = Mutex<HashMap<String, u64>>;

fn refused(trouble: &Trouble) -> Refusal {
    if trouble.code == "artifact_unknown" { "unknown_item" } else { trouble.code }
}

fn short(one: &Artifact, has: bool) -> Value {
    let state = match one.gone {
        Some(_) => "removed",
        None if has => "present",
        None => "missing",
    };
    json!({"item": one.id, "name": one.name, "bytes": one.bytes, "sha256": one.hash, "created": one.created,
        "state": state, "brought": one.job.is_none()})
}

fn program(job: &Job) -> Value {
    let is_check = crate::compute::adapter(&job.kind).is_some() || job.kind == crate::compute::LEAN_CHECK;
    json!({"item": job.id, "kind": job.kind, "check": is_check, "conversation": job.conversation, "run": job.run,
        "amendments": job.revision, "operation": job.operation, "began": job.began, "outcome": job.outcome,
        "code": job.code, "ms": job.ms})
}

fn check(one: &Verdict) -> Value {
    json!({"item": one.id, "verdict": one.verdict, "claim": one.claim, "not_checked": one.assumes, "why": one.why,
        "created": one.created})
}

impl Desk {
    pub(super) fn kept(self: &Arc<Self>, id: &str, op: &str, given: &mut Given) -> Result<(), Refusal> {
        let place = self.bench.place.as_ref().ok_or("evidence_unavailable")?;
        let (Some(install), Some(compute)) = (place.install.clone(), self.bench.compute.clone()) else {
            return Err("computation_unavailable");
        };
        let (own, desk) = (place.own(), self.clone());
        match op {
            "evidence" => {
                let (conversation, offset, limit) =
                    (given.maybe("conversation")?, given.count("offset")?, given.count("limit")?);
                given.end()?;
                let limit = limit.unwrap_or(LISTED);
                if !(1..=MOST_LISTED).contains(&limit) {
                    return Err(WRONG);
                }
                let list = list(place, conversation.as_deref(), offset.unwrap_or_default() as usize, limit as usize)?;
                self.tell(id, op, list)
            }
            "inspect" => {
                let item = given.text("item")?;
                given.end()?;
                self.tell(id, op, inspect(place, &item).map_err(|trouble| refused(&trouble))?)
            }
            "read_kept" => {
                let (item, offset, most) = (given.text("item")?, given.count("offset")?, given.count("most")?);
                given.end()?;
                self.tell(id, op, read(place, &item, offset.unwrap_or_default(), most.unwrap_or(PIECE))?)
            }
            "import" => {
                let (hash, bytes) = (given.text("sha256")?, given.count("bytes")?.ok_or(WRONG)?);
                given.end()?;
                let offset = self.begin_transfer(&own, &hash, bytes)?;
                self.tell(id, op, json!({"transfer": hash, "offset": offset, "bytes": bytes, "most": BROUGHT}))
            }
            "import_data" => {
                let (hash, offset) = (given.text("transfer")?, given.count("offset")?.ok_or(WRONG)?);
                let data = BASE64_STANDARD.decode(given.text("data")?).map_err(|_| WRONG)?;
                given.end()?;
                let offset = self.transfer(&own, &hash, offset, &data)?;
                self.tell(id, op, json!({"transfer": hash, "offset": offset}))
            }
            "drop_import" => {
                let hash = given.text("transfer")?;
                given.end()?;
                let part = part(&own, &hash)?;
                lock(&self.transfers).remove(&hash);
                let is_gone = fs::remove_file(part).is_ok();
                self.tell(id, op, json!({"transfer": hash, "was_there": is_gone}))
            }
            "keep" => {
                let (hash, name) = (given.text("transfer")?, given.text("name")?);
                given.end()?;
                if !crate::compute::is_name(&name) {
                    return Err(WRONG);
                }
                let bytes = *lock(&self.transfers).get(&hash).ok_or("unknown_transfer")?;
                self.chore(id, op, move |halt, _| desk.keep(&own, &hash, bytes, &name, halt))
            }
            "remove_kept" => {
                let (item, insist) = (given.text("item")?, given.flag("insist")?);
                given.end()?;
                let said = records::remove(place.at(&own), &item, insist).map_err(|trouble| refused(&trouble))?;
                if !said.is_good() {
                    // Something that is still here needs it.
                    return Err("still_needed");
                }
                self.tell(id, op, json!({"item": item, "about": said.lines}))
            }
            "verify" => {
                let item = given.text("item")?;
                given.end()?;
                self.chore(id, op, move |halt, tell| {
                    let _turn = compute.after_others(halt).ok_or_else(|| failed("cancelled"))?;
                    let at = desk.bench.place.as_ref().ok_or_else(|| failed("evidence_unavailable"))?.at(&own);
                    let said = records::check_again(Some(&install), at, &item, None, halt, tell).map_err(troubled)?;
                    Ok(outcome(&said, json!({"item": item})))
                })
            }
            "check" => {
                let (checker, items) = (given.text("checker")?, given.names("items")?);
                let conversation = given.maybe("conversation")?;
                given.end()?;
                let items: [String; 2] = items.try_into().map_err(|_| WRONG)?;
                if crate::compute::adapter(&checker).is_none() {
                    return Err("unknown_checker");
                }
                if let Some(conversation) = &conversation {
                    self.find(&lock(&self.store), conversation)?;
                }
                let about = conversation.clone();
                self.chore(id, op, move |halt, tell| {
                    let _turn = compute.after_others(halt).ok_or_else(|| failed("cancelled"))?;
                    tell(Step::Checking);
                    let at = desk.bench.place.as_ref().ok_or_else(|| failed("evidence_unavailable"))?.at(&own);
                    let said = records::check(Some(&install), at, &checker, &items, conversation.as_deref(), halt);
                    let mut done = outcome(&said.map_err(troubled)?, json!({"items": items}));
                    // Nothing was claimed before that this could confirm.
                    match done["outcome"].as_str() {
                        Some("confirmed") => done["outcome"] = "accepted".into(),
                        Some("refuted") => done["outcome"] = "rejected".into(),
                        _ => {}
                    }
                    Ok(done)
                })?;
                self.chore_is_for(about);
                Ok(())
            }
            "export" => {
                let item = given.text("item")?;
                given.end()?;
                // It becomes a part of a path.
                if !is_profile(&item) {
                    return Err("unknown_item");
                }
                self.chore(id, op, move |halt, _| desk.export(&own, &item, halt))
            }
            "tools" => {
                given.end()?;
                let is_plain = self.can("acquisition");
                let shelf = Shelf::new(install.clone(), &place.home);
                let (kept, is_used) = (shelf.kept(), is_plain && shelf.is_used());
                let absent = WANTED.iter().filter(|name| is_plain && kept.iter().all(|one| one.name != **name));
                let absent = absent.filter_map(|name| usually(name)).map(|one| {
                    json!({"name": one.name, "title": one.title, "installed": false, "in_use": false,
                        "downloads": one.bytes(), "comes_when_needed": true})
                });
                let packages = kept.iter().map(|one| {
                    let mut told = json!({"name": one.name, "version": one.version, "bytes": one.bytes});
                    if is_plain {
                        told["title"] = usually(&one.name).map_or(&*one.name, |one| one.title).into();
                        (told["installed"], told["in_use"]) = (true.into(), is_used.into());
                    }
                    told
                });
                let packages: Vec<_> = packages.chain(absent).collect();
                self.tell(id, op, json!({"tools": tools::list(&install, &place.home, is_plain), "packages": packages}))
            }
            "check_installation" => {
                given.end()?;
                // A program checks that as well before it runs. This is for whoever wants to know now.
                self.chore(id, op, move |_, tell| {
                    tell(Step::Checking);
                    install.verified().map(|()| json!({"state": "ready"})).map_err(failed)
                })
            }
            "add_tool" => {
                let (names, packages) = (given.names("names")?, given.names("packages")?);
                let care = match self.can("acquisition") {
                    true => tools::Care { most: given.count("most_download")?, repair: given.flag("repair")? },
                    false => tools::Care::default(),
                };
                given.end()?;
                if names.is_empty() == packages.is_empty() {
                    return Err(WRONG);
                }
                let home = place.home.clone();
                self.chore(id, op, move |halt, tell| add(&install, &home, (&names, &packages), care, halt, tell))
            }
            "remove_tool" => {
                let (name, package) = (given.maybe("name")?, given.maybe("package")?);
                given.end()?;
                let was_there = match (&name, package) {
                    (Some(name), None) => tools::remove(&install, &place.home, name)?,
                    (None, Some(package)) => {
                        let wanted = Requirement::read_all(&[package]).ok_or("unknown_package")?;
                        let removed = Shelf::new(install, &place.home).remove(Some(&wanted));
                        removed.map_err(|_| "tools_locked")?.ok_or("tools_busy")?
                    }
                    _ => return Err(WRONG),
                };
                self.tell(id, op, json!({"was_there": was_there}))
            }
            _ => Err("unsupported_operation"),
        }
    }

    /// Returns how much of it is here already, from whatever session.
    fn begin_transfer(&self, own: &Path, hash: &str, bytes: u64) -> Result<u64, Refusal> {
        let part = part(own, hash)?;
        if bytes == 0 || bytes > LARGEST {
            return Err("file_unfit");
        }
        let folder = part.parent().ok_or(WRONG)?;
        fs::create_dir_all(folder).map_err(|_| "storage")?;
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let age = entry.metadata().and_then(|about| about.modified()).ok().and_then(|at| at.elapsed().ok());
            if age.is_some_and(|age| age > STALE) && entry.path() != part {
                let _ = fs::remove_file(entry.path());
            }
        }
        let here = fs::metadata(&part).map(|about| about.len()).unwrap_or_default();
        let here = if here > bytes {
            fs::remove_file(&part).map_err(|_| "storage")?;
            0
        } else {
            here
        };
        // There will be two copies for a moment.
        let needed = (bytes - here).saturating_add(bytes).saturating_add(FLOOR);
        if free(folder).is_some_and(|free| free < needed) {
            return Err("disk_full");
        }
        lock(&self.transfers).insert(hash.to_owned(), bytes);
        Ok(here)
    }

    fn transfer(&self, own: &Path, hash: &str, offset: u64, data: &[u8]) -> Result<u64, Refusal> {
        let bytes = *lock(&self.transfers).get(hash).ok_or("unknown_transfer")?;
        let path = part(own, hash)?;
        let mut file = File::options().create(true).write(true).truncate(false).open(path).map_err(|_| "storage")?;
        // Another Lemma of this host can bring the same.
        file.try_lock().map_err(|_| "busy")?;
        let here = file.seek(SeekFrom::End(0)).map_err(|_| "storage")?;
        if offset != here {
            return Err("invalid_cursor");
        }
        if data.is_empty() || data.len() > BROUGHT || here + data.len() as u64 > bytes {
            return Err(WRONG);
        }
        if file.write_all(data).is_err() {
            // Half a piece would never fit again.
            let _ = file.set_len(here);
            return Err("storage");
        }
        Ok(here + data.len() as u64)
    }

    /// Only what has arrived as it was announced gets an ID.
    fn keep(&self, own: &Path, hash: &str, bytes: u64, name: &str, halt: &Halt) -> Result<Value, Failed> {
        let path = part(own, hash).map_err(failed)?;
        let mut file = File::open(&path).map_err(|_| failed("incomplete"))?;
        if file.metadata().map_err(|_| failed("storage"))?.len() != bytes {
            return Err(failed("incomplete"));
        }
        let sum = lemma_exec::place::sum(&mut halt.over(&mut file));
        if halt.is_over() {
            return Err(failed("cancelled"));
        }
        drop(file);
        if crate::compute::hex(&sum.map_err(|_| failed("storage"))?) != hash {
            // What is here is something else, and nothing that comes after it could change that.
            let _ = fs::remove_file(&path);
            lock(&self.transfers).remove(hash);
            return Err(failed("hash_differs"));
        }
        let place = self.bench.place.as_ref().ok_or_else(|| failed("evidence_unavailable"))?;
        let mut archive = place.archive().map_err(failed)?;
        let one = archive.add(&path, name, FLOOR, halt).map_err(|code| troubled(Trouble::new(code)))?;
        if one.hash != hash {
            // Somebody has written to it in between.
            let _ = archive.remove(&one);
            return Err(failed("hash_differs"));
        }
        let _ = fs::remove_file(&path);
        lock(&self.transfers).remove(hash);
        Ok(short(&one, true))
    }

    /// Into a new folder among the exports of this host, with everything that it comes from.
    fn export(&self, own: &Path, item: &str, halt: &Halt) -> Result<Value, Failed> {
        let place = self.bench.place.as_ref().ok_or_else(|| failed("evidence_unavailable"))?;
        let archive = place.archive().map_err(failed)?;
        let folder = own.join("exports");
        fs::create_dir_all(&folder).map_err(|_| failed("storage"))?;
        let name = opaque().map_err(|_| failed("storage"))?;
        let to = folder.join(format!("{item}-{}", &name[..8]));
        let done = records::export_to(&archive, item, &to, halt).map_err(troubled)?;
        Ok(json!({"item": item, "location": to.display().to_string(), "files": done.files, "records": done.records,
            "checks": done.checks, "missing": done.missing}))
    }
}

/// Where a file is as long as it is not all here. The name is that of what it is to become.
fn part(own: &Path, hash: &str) -> Result<PathBuf, Refusal> {
    let is_hash = hash.len() == 64 && hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if is_hash { Ok(own.join("incoming").join(format!("{hash}.part"))) } else { Err(WRONG) }
}

fn outcome(said: &records::Said, mut about: Value) -> Value {
    about["outcome"] = said.outcome().into();
    about["about"] = said.lines.clone().into();
    // A check of its own has a name of its own.
    let first = said.lines.first().and_then(|line| line.split(' ').next()).filter(|name| name.starts_with("ev-"));
    about["evidence"] = first.into();
    about
}

fn list(place: &Place, conversation: Option<&str>, offset: usize, limit: usize) -> Result<Value, Refusal> {
    if !crate::compute::evidence::Archive::exists(&place.own())? {
        return Ok(
            json!({"files": [], "checks": [], "programs": [], "totals": {"files": 0, "checks": 0, "programs": 0}}),
        );
    }
    let archive = place.archive()?;
    let which = conversation.map_or(Which::All, Which::Conversation);
    let (files, checks, programs) = (archive.artifacts(which)?, archive.verdicts(which)?, archive.jobs(which)?);
    // The latest one first.
    let files_shown: Vec<_> =
        files.iter().rev().skip(offset).take(limit).map(|one| short(one, archive.has(one))).collect();
    let checks_shown: Vec<_> = checks.iter().rev().skip(offset).take(limit).map(check).collect();
    let programs_shown: Vec<_> = programs.iter().rev().skip(offset).take(limit).map(program).collect();
    Ok(json!({"files": files_shown, "checks": checks_shown, "programs": programs_shown, "offset": offset,
        "totals": {"files": files.len(), "checks": checks.len(), "programs": programs.len()}}))
}

/// One thing with everything that it comes from and that has come from it. What was removed still says where it came from.
fn inspect(place: &Place, item: &str) -> Result<Value, Trouble> {
    let archive = place.archive().map_err(Trouble::new)?;
    let read = |job: i64| -> Result<Vec<Value>, Trouble> {
        let uses = archive.uses(job).map_err(Trouble::new)?;
        Ok(uses.iter().map(|(one, role)| json!({"file": short(one, archive.has(one)), "role": role})).collect())
    };
    Ok(match records::find(&archive, item)? {
        Found::Artifact(one) => {
            let maker = one.job.map(|job| archive.job(job)).transpose().map_err(Trouble::new)?;
            let used = archive.used_in(&one).map_err(Trouble::new)?;
            let checks = archive.verdicts_about(&one).map_err(Trouble::new)?;
            json!({"kind": "file", "file": short(&one, archive.has(&one)), "made_by": maker.as_ref().map(program),
                "removed": one.gone, "read_by": used.iter().map(|(job, _)| &job.id).collect::<Vec<_>>(),
                "checks": checks.iter().map(check).collect::<Vec<_>>(),
                "needed_by": archive.needed_by(&one).map_err(Trouble::new)?})
        }
        Found::Verdict(one) => {
            let job = archive.job(one.job).map_err(Trouble::new)?;
            let applied = archive.applied(&one).map_err(Trouble::new)?;
            let asked: Vec<_> =
                applied.iter().map(|(run, revision)| json!({"run": run, "amendments": revision})).collect();
            json!({"kind": "check", "check": check(&one), "stage": one.stage,
                "about": serde_json::from_str::<Value>(&one.about).unwrap_or_default(), "asked_for": asked,
                "program": program(&job), "environment": job.environment, "files": read(job.key)?,
                "statement": job.printed["read_by_nanoda"]})
        }
        Found::Job(one) => {
            let text = one.program.as_ref().map(|hash| archive.program(hash)).transpose().map_err(Trouble::new)?;
            let text = text.map(|text| records::listing(&one, &text)).unwrap_or_default();
            let said = |name: &str| one.printed[name].as_str().map(|text| clipped(text, TEXT).to_owned());
            let made = archive.made_by(one.key).map_err(Trouble::new)?;
            json!({"kind": "program", "program": program(&one), "sha256": one.program, "text": clipped(&text, TEXT),
                "text_bytes": text.len(), "cpu_ms": one.cpu_ms, "memory_bytes": one.memory,
                "parameters": bounded(&one.parameters), "environment": bounded(&one.environment),
                "stdout": said("stdout"), "stderr": said("stderr"), "files": read(one.key)?,
                "left": made.iter().map(|one| short(one, archive.has(one))).collect::<Vec<_>>()})
        }
    })
}

/// Nobody has to take an answer that is larger than any other.
fn bounded(value: &Value) -> Value {
    if value.to_string().len() <= TEXT { value.clone() } else { json!({"left_out": true}) }
}

fn read(place: &Place, item: &str, offset: u64, most: u64) -> Result<Value, Refusal> {
    if !(1..=PIECE).contains(&most) {
        return Err(WRONG);
    }
    let archive = place.archive()?;
    let one = archive.find(item)?.ok_or("unknown_item")?;
    if one.gone.is_some() {
        return Err("item_removed");
    }
    if !archive.has(&one) {
        return Err("item_damaged");
    }
    if offset > one.bytes {
        return Err("invalid_cursor");
    }
    let mut file = File::open(archive.content(&one.hash)).map_err(|_| "item_damaged")?;
    let mut piece = Vec::with_capacity(most.min(one.bytes - offset) as usize);
    let done = file.seek(SeekFrom::Start(offset)).and_then(|_| file.take(most).read_to_end(&mut piece));
    done.map_err(|_| "item_damaged")?;
    // Whoever has all of it compares it with the hash.
    Ok(json!({"item": one.id, "name": one.name, "sha256": one.hash, "offset": offset, "total": one.bytes,
        "data": BASE64_STANDARD.encode(&piece), "end": offset + piece.len() as u64 >= one.bytes}))
}

fn add(
    install: &Arc<Install>,
    home: &Path,
    (names, packages): (&[String], &[String]),
    care: tools::Care,
    halt: &Halt,
    tell: &dyn Fn(Step),
) -> Result<Value, Failed> {
    if packages.is_empty() {
        return Ok(json!({"about": tools::add(install, home, names, care, halt, tell).map_err(troubled)?}));
    }
    let wanted = Requirement::read_all(packages).ok_or_else(|| failed("unknown_package"))?;
    let shelf = Shelf::new(install.clone(), home);
    install.missing().map_or(Ok(()), |why| Err(failed(why)))?;
    // Whoever has a list of names in front of them has to know which of them few people use.
    let unfamiliar = shelf.unfamiliar(&wanted);
    // It compares all files of these with their lists in any case, and what was changed comes again.
    let leave = care.most.map_or(Leave::Any, Leave::Most);
    let ready = shelf.prepare(&wanted, &leave, halt, &tell).map_err(troubled)?;
    Ok(json!({"packages": ready.list(), "downloaded": ready.got.1, "unfamiliar": unfamiliar}))
}
