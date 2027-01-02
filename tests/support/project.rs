//! A host program with a small mathematical project in it. It keeps to everything that docs/protocol.md asks of a host,
//! and it does nothing to a real document: there is only what is in here.

use std::collections::BTreeMap;

use aws_lc_rs::digest::{SHA256, digest};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use lemma::compute::hex;
use serde_json::{Value, json};

/// The most bytes that this host gives out at once, whatever it is asked for.
const PIECE: usize = 32 * 1024;

pub struct Project {
    pub id: &'static str,
    pub documents: BTreeMap<String, Document>,
    /// Which document is selected, and what of it.
    pub selection: Option<(String, usize, usize)>,
    pub notebook: Notebook,
    pub artifacts: BTreeMap<String, String>,
    /// Each with the ID of the kept file that it was made from.
    pub figures: BTreeMap<String, String>,
    pub lean_session: u32,
    pub papers: BTreeMap<String, Paper>,
    pub builds: Vec<Build>,
    /// The user decides when something is built.
    pub is_manual: bool,
    /// Nobody may work here any more.
    pub is_revoked: bool,
    /// Everything with effects that was ever asked for, and what has become of it. This outlives every session.
    pub operations: BTreeMap<String, Value>,
    /// What has really changed something, in order.
    pub effects: Vec<String>,
}

/// A PDF file or a picture, as its host knows it.
pub struct Paper {
    pub name: String,
    pub role: &'static str,
    pub state: &'static str,
    pub revision: u32,
    /// What is printed there as the number, what is known about the page, and its words.
    pub pages: Vec<(&'static str, &'static str, String)>,
    /// How wide each picture of it is.
    pub width: u32,
}

impl Paper {
    pub fn new(name: &str, pages: &[(&'static str, &'static str, &str)]) -> Self {
        let pages = pages.iter().map(|(label, state, text)| (*label, *state, (*text).to_owned())).collect();
        Self { name: name.into(), role: "paper", state: "ready", revision: 1, pages, width: 600 }
    }

    pub fn revision(&self) -> String {
        format!("pdf-{}", self.revision)
    }
}

/// A picture of this size, as far as anybody looks who does not open it. What follows its head is different for each.
pub fn picture(width: u32, height: u32, more: &str) -> Value {
    let head = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    let bytes = [&head[..], &width.to_be_bytes(), &height.to_be_bytes(), b"\x08\x02\0\0\0", more.as_bytes()].concat();
    json!({"media": "image/png", "sha256": hex(digest(&SHA256, &bytes).as_ref()), "bytes": bytes.len(),
        "data": BASE64_STANDARD.encode(bytes)})
}

#[derive(Default)]
pub struct Document {
    pub text: String,
    /// It is another one each time that the document is opened.
    session: u32,
    changes: Vec<Change>,
}

struct Change {
    /// Bytes of the earlier text, and what stands there instead.
    places: Vec<(usize, usize, String)>,
    before: String,
    group: Option<String>,
    is_undone: bool,
}

#[derive(Clone)]
pub struct Build {
    pub document: String,
    pub revision: String,
    /// Everything that it has read, with the revision of each.
    reads: Vec<(String, String)>,
    pub errors: Vec<(String, usize)>,
}

/// The name of a cell, its source, and what has run last with what came out.
pub type Cell = (String, String, Option<(String, String)>);

#[derive(Default)]
pub struct Notebook {
    pub revision: u32,
    pub session: u32,
    /// The name, the source and what came out of it, with the execution.
    pub cells: Vec<Cell>,
    pub executions: u32,
}

impl Document {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), session: 1, changes: Vec::new() }
    }

    pub fn revision(&self) -> String {
        format!("r{}.{}", self.session, self.changes.len())
    }

    /// How many changes there had been by a revision of this session.
    fn number(&self, revision: &str) -> Option<usize> {
        let (session, number) = revision.strip_prefix('r')?.split_once('.')?;
        let number = number.parse().ok()?;
        (session.parse() == Ok(self.session) && number <= self.changes.len()).then_some(number)
    }

    fn at(&self, number: usize) -> &str {
        self.changes.get(number).map_or(&self.text, |change| &change.before)
    }

    /// Where a passage of an earlier revision is now, if nobody has touched it.
    fn now(&self, number: usize, mut start: usize, mut end: usize) -> Option<(usize, usize)> {
        for change in &self.changes[number..] {
            let mut shift = 0;
            for (from, to, text) in &change.places {
                if *to <= start {
                    shift += text.len() as isize - (to - from) as isize;
                } else if *from < end {
                    return None;
                }
            }
            (start, end) = (start.checked_add_signed(shift)?, end.checked_add_signed(shift)?);
        }
        Some((start, end))
    }

    fn apply(&mut self, mut places: Vec<(usize, usize, String)>, group: Option<String>) {
        places.sort();
        let before = self.text.clone();
        for (start, end, text) in places.iter().rev() {
            self.text.replace_range(*start..*end, text);
        }
        self.changes.push(Change { places, before, group, is_undone: false });
    }

    /// Who has made each change, in order: the run and what the user had said by then, or nobody but the user.
    pub fn authors(&self) -> Vec<Option<&str>> {
        self.changes.iter().map(|change| change.group.as_deref()).collect()
    }

    /// Somebody types.
    pub fn human(&mut self, old: &str, new: &str) {
        let start = self.text.find(old).unwrap_or_else(|| panic!("{old:?} is not there"));
        self.apply(vec![(start, start + old.len(), new.into())], None);
    }

    pub fn insert(&mut self, at: usize, text: &str) {
        self.apply(vec![(at, at, text.into())], None);
    }

    /// The document comes back as another one, whatever it says.
    pub fn reopen(&mut self, text: &str) {
        *self = Self { text: text.into(), session: self.session + 1, changes: Vec::new() };
    }

    /// Takes back everything with this group, or nothing at all if somebody has changed any of it since.
    pub fn undo(&mut self, group: &str) -> Result<(), &'static str> {
        let mut places = Vec::new();
        for number in 0..self.changes.len() {
            let change = &self.changes[number];
            if change.group.as_deref() != Some(group) || change.is_undone {
                continue;
            }
            let mut shift = 0;
            for (start, end, text) in &change.places {
                let from = start.checked_add_signed(shift).unwrap();
                let (from, to) = self.now(number + 1, from, from + text.len()).ok_or("somebody has changed this")?;
                places.push((from, to, change.before[*start..*end].to_owned()));
                shift += text.len() as isize - (end - start) as isize;
            }
        }
        if places.is_empty() {
            return Err("nothing to undo");
        }
        self.changes.iter_mut().filter(|change| change.group.as_deref() == Some(group)).for_each(|change| {
            change.is_undone = true;
        });
        self.apply(places, None);
        Ok(())
    }
}

fn completed(result: Value) -> Value {
    json!({"outcome": "completed", "result": result})
}

fn refused(code: &str) -> Value {
    json!({"outcome": "refused", "code": code})
}

/// What somebody would call a document with this name.
fn kind(name: &str) -> &'static str {
    if name.ends_with(".lean") { "lean" } else { "tex" }
}

fn floor(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

impl Project {
    pub fn new(documents: &[(&str, &str)]) -> Self {
        Self {
            id: "p-synthetic",
            documents: documents.iter().map(|(name, text)| ((*name).into(), Document::new(text))).collect(),
            selection: None,
            notebook: Notebook::default(),
            artifacts: BTreeMap::new(),
            figures: BTreeMap::new(),
            lean_session: 1,
            papers: BTreeMap::new(),
            builds: Vec::new(),
            is_manual: false,
            is_revoked: false,
            operations: BTreeMap::new(),
            effects: Vec::new(),
        }
    }

    pub fn document(&mut self, name: &str) -> &mut Document {
        self.documents.get_mut(name).unwrap()
    }

    pub fn text(&self, name: &str) -> &str {
        &self.documents[name].text
    }

    /// What this host says about a request. It never asks what a model wants with it: it only looks whether the request
    /// is about something that is open here.
    pub fn answer(&mut self, request: &Value) -> Value {
        let operation = request["operation"].as_str().unwrap().to_owned();
        if request["event"] == "reconcile" {
            // It has never got here, so nothing has happened, and from now on it never can.
            return self.operations.entry(operation).or_insert_with(|| refused("cancelled")).clone();
        }
        if let Some(known) = self.operations.get(&operation) {
            return known.clone();
        }
        const WITH_EFFECTS: [&str; 7] = [
            "edit_document",
            "edit_notebook",
            "run_cell",
            "create_document",
            "move_document",
            "delete_document",
            "insert_figure",
        ];
        let has_effects = request["tool"].as_str().is_some_and(|tool| WITH_EFFECTS.contains(&tool));
        let answer =
            if self.is_revoked || request["project"] != self.id { refused("not_allowed") } else { self.act(request) };
        if has_effects {
            if answer["outcome"] == "completed" {
                self.effects.push(operation.clone());
            }
            self.operations.insert(operation, answer.clone());
        }
        answer
    }

    fn act(&mut self, request: &Value) -> Value {
        let arguments = &request["arguments"];
        let word = |name: &str| arguments[name].as_str().unwrap_or_default().to_owned();
        let name = word("document");
        match request["tool"].as_str().unwrap() {
            "list_documents" => {
                let show = |(name, _): (&String, _)| json!({"document": name, "name": name, "kind": kind(name)});
                completed(json!({"documents": self.documents.iter().map(show).collect::<Vec<_>>()}))
            }
            "read_document" => {
                let start = arguments["start"].as_u64().unwrap() as usize;
                match self.documents.get(&name) {
                    None => refused("not_found"),
                    Some(document) if !document.text.is_char_boundary(start) => refused("invalid"),
                    Some(_) => completed(self.passage(&name, start, usize::MAX)),
                }
            }
            "read_selection" => match self.selection.clone() {
                None => refused("unavailable"),
                Some((name, start, end)) => completed(self.passage(&name, start, end)),
            },
            "read_changes" => {
                let Some(document) = self.documents.get(&name) else { return refused("not_found") };
                let (now, run) = (document.revision(), request["run"].as_str().unwrap());
                let lean = format!("lean-{}", self.lean_session);
                let Some(number) = document.number(&word("revision")) else {
                    return completed(json!({"document": name, "revision": now, "reset": true}));
                };
                let changes = document.since(number, run);
                if changes.len() > 200 {
                    return completed(json!({"document": name, "revision": now, "reset": true}));
                }
                let mut result = json!({"document": name, "revision": now, "changes": changes});
                if name.ends_with(".lean") {
                    result["session"] = lean.into();
                }
                completed(result)
            }
            "edit_document" => self.edit(request),
            "create_document" => {
                let name = word("name");
                if self.documents.contains_key(&name) {
                    return refused("conflict");
                }
                let document = Document::new(&word("text"));
                let revision = document.revision();
                self.documents.insert(name.clone(), document);
                completed(json!({"document": name, "name": name, "revision": revision}))
            }
            "move_document" | "delete_document" => {
                let Some(document) = self.documents.get(&name) else { return refused("not_found") };
                let to = word("name");
                if document.revision() != word("revision") || self.documents.contains_key(&to) {
                    return refused("conflict");
                }
                let document = self.documents.remove(&name).unwrap();
                if request["tool"] == "delete_document" {
                    return completed(json!({"document": name}));
                }
                let revision = document.revision();
                self.documents.insert(to.clone(), document);
                completed(json!({"document": to, "name": to, "revision": revision}))
            }
            "insert_figure" => {
                let figure = word("name");
                if self.figures.contains_key(&figure) {
                    return refused("conflict");
                }
                // Both or nothing.
                let answer = self.edit(request);
                if answer["outcome"] == "completed" {
                    self.figures.insert(figure, request["figure"]["item"].as_str().unwrap().into());
                }
                answer
            }
            "build_document" | "read_build" => self.build(&name, request["tool"] == "build_document"),
            "read_lean" => {
                let Some(document) = self.documents.get(&name) else { return refused("not_found") };
                if document.revision() != word("revision") {
                    return refused("outdated");
                }
                completed(json!({"document": name, "revision": word("revision"), "start": arguments["start"],
                    "session": format!("lean-{}", self.lean_session), "goals": [{"text": "⊢ x ^ 2 = 0"}],
                    "type": "Prop", "messages": []}))
            }
            "read_notebook" => {
                let show = |(cell, source, output): &(String, String, Option<(String, String)>)| {
                    let mut cell = json!({"cell": cell, "kind": "code", "source": source, "current": output.is_some()});
                    if let Some((execution, text)) = output {
                        cell["execution"] = execution.as_str().into();
                        cell["outputs"] = json!([{"kind": "text", "text": text}]);
                    }
                    cell
                };
                let cells: Vec<_> = self.notebook.cells.iter().map(show).collect();
                completed(json!({"notebook": word("notebook"), "revision": self.notebook.name(),
                    "session": format!("kernel-{}", self.notebook.session), "cells": cells}))
            }
            "edit_notebook" => {
                if word("revision") != self.notebook.name() {
                    return refused("conflict");
                }
                let (mut cells, mut changed) = (self.notebook.cells.clone(), Vec::new());
                for change in arguments["changes"].as_array().unwrap() {
                    let source = change["source"].as_str().unwrap().to_owned();
                    let place = |name: &str| cells.iter().position(|cell| change[name] == cell.0);
                    let is_new = change["cell"] == "";
                    let at = match (is_new, change["after"].as_str()) {
                        (true, Some("")) => Some(0),
                        (true, _) => place("after").map(|before| before + 1),
                        (false, _) => place("cell"),
                    };
                    let Some(at) = at else { return refused("not_found") };
                    if is_new {
                        cells.insert(at, (format!("c{}", cells.len() + 1), source, None));
                    } else {
                        (cells[at].1, cells[at].2) = (source, None);
                    }
                    changed.push(json!({"cell": cells[at].0}));
                }
                self.notebook.cells = cells;
                self.notebook.revision += 1;
                completed(json!({"notebook": word("notebook"), "revision": self.notebook.name(), "cells": changed}))
            }
            "run_cell" => {
                if word("session") != format!("kernel-{}", self.notebook.session) {
                    return refused("outdated");
                }
                if word("revision") != self.notebook.name() {
                    return refused("conflict");
                }
                self.notebook.executions += 1;
                let execution = format!("x{}", self.notebook.executions);
                let cell = self.notebook.cells.iter_mut().find(|cell| cell.0 == word("cell")).unwrap();
                cell.2 = Some((execution.clone(), "0".into()));
                completed(
                    json!({"notebook": word("notebook"), "revision": word("revision"), "session": word("session"),
                    "cell": word("cell"), "execution": execution, "state": "succeeded",
                    "outputs": [{"kind": "text", "text": "0"}]}),
                )
            }
            "read_artifact" => {
                let Some(text) = self.artifacts.get(&word("artifact")) else { return refused("not_found") };
                let start = arguments["start"].as_u64().unwrap() as usize;
                if !text.is_char_boundary(start) {
                    return refused("invalid");
                }
                let end = floor(text, start + PIECE);
                completed(json!({"artifact": word("artifact"), "media": "text/plain", "from": "x1", "start": start,
                    "end": end, "total": text.len(), "text": &text[start..end]}))
            }
            "list_papers" => {
                let after = word("after");
                let show = |(document, paper): (&String, &Paper)| {
                    json!({"document": document, "name": paper.name, "role": paper.role, "state": paper.state,
                        "pages": paper.pages.len(), "title": format!("About {}", paper.name)})
                };
                let mut papers: Vec<_> = self.papers.iter().filter(|(name, _)| **name > after).map(show).collect();
                let is_all = papers.len() <= 200;
                papers.truncate(200);
                let next = papers.last().map(|paper| paper["document"].clone()).filter(|_| !is_all);
                let mut result = json!({"papers": papers});
                next.into_iter().for_each(|next| result["next"] = next);
                completed(result)
            }
            "search_papers" => {
                let (mut matches, mut unread, mut searched) = (Vec::new(), Vec::new(), 0);
                let query = word("query").to_lowercase();
                for (document, paper) in self.papers.iter().filter(|(known, _)| name.is_empty() || **known == name) {
                    if paper.state != "ready" {
                        unread.push(json!({"document": document, "name": paper.name, "why": paper.state}));
                        continue;
                    }
                    searched += 1;
                    for (number, (label, state, text)) in (1..).zip(&paper.pages) {
                        if *state == "scan" {
                            unread.push(json!({"document": document, "name": paper.name, "page": number,
                                "why": "only a picture"}));
                        } else if text.to_lowercase().contains(&query) {
                            matches.push(json!({"document": document, "name": paper.name, "page": number,
                                "revision": paper.revision(), "label": label, "text": text}));
                        }
                    }
                }
                completed(json!({"matches": matches, "searched": searched, "unread": unread}))
            }
            "read_pages" | "view_page" => {
                let Some(paper) = self.papers.get(&name) else { return refused("not_found") };
                if !["", &*paper.revision()].contains(&&*word("revision")) {
                    return refused("outdated");
                }
                let number = |name: &str| arguments[name].as_u64().unwrap() as usize;
                if request["tool"] == "view_page" {
                    let (page, width) = (number("page"), paper.width);
                    if page > paper.pages.len() {
                        return refused("not_found");
                    }
                    let more = format!("{name} {page} {}", paper.pages[page - 1].2);
                    return completed(json!({"document": name, "name": paper.name, "revision": paper.revision(),
                        "page": page, "width": width, "height": 800, "image": picture(width, 800, &more)}));
                }
                if number("first") > paper.pages.len() {
                    return refused("not_found");
                }
                let pages = (1..).zip(&paper.pages).skip(number("first") - 1).take(8);
                let pages = pages.take_while(|(page, _)| *page <= number("last"));
                let show = |(page, (label, state, text)): (usize, &(&str, &str, String))| {
                    let mut page = json!({"page": page, "label": label, "state": state});
                    if !text.is_empty() {
                        page["text"] = text.as_str().into();
                    }
                    page
                };
                completed(json!({"document": name, "name": paper.name, "revision": paper.revision(),
                    "total": paper.pages.len(), "pages": pages.map(show).collect::<Vec<_>>()}))
            }
            other => panic!("nobody has offered {other}"),
        }
    }

    fn passage(&self, name: &str, start: usize, end: usize) -> Value {
        let document = &self.documents[name];
        let text = &document.text;
        let read = floor(text, start.saturating_add(PIECE).min(end));
        let end = if end == usize::MAX { read } else { end };
        json!({"document": name, "kind": kind(name), "revision": document.revision(), "start": start, "end": end,
            "line": text[..start].matches('\n').count() + 1, "total": text.len(), "text": &text[start..read]})
    }

    fn edit(&mut self, request: &Value) -> Value {
        let arguments = &request["arguments"];
        // Lean would run whatever a model writes there.
        if kind(arguments["document"].as_str().unwrap()) == "lean" {
            return refused("not_allowed");
        }
        let Some(document) = self.documents.get_mut(arguments["document"].as_str().unwrap()) else {
            return refused("not_found");
        };
        let Some(number) = document.number(arguments["revision"].as_str().unwrap()) else { return refused("conflict") };
        let mut places = Vec::new();
        for change in arguments["changes"].as_array().unwrap() {
            let (old, new) = (change["old"].as_str().unwrap(), change["new"].as_str().unwrap());
            let text = document.at(number);
            let Some(start) = text.find(old) else { return refused("no_match") };
            // The next one can begin before the end of this one.
            let next = start + text[start..].chars().next().map_or(0, char::len_utf8);
            if text[next..].contains(old) && next > start {
                return refused("ambiguous");
            }
            let Some((start, end)) = document.now(number, start, start + old.len()) else { return refused("conflict") };
            places.push((start, end, new.to_owned()));
        }
        // They are applied in the order of the text, and the answer has the order of the request.
        let mut order: Vec<usize> = (0..places.len()).collect();
        order.sort_by_key(|index| &places[*index]);
        if order.windows(2).any(|two| places[two[0]].1 > places[two[1]].0) {
            return refused("invalid");
        }
        let (mut shift, mut changed) = (0, vec![Value::Null; places.len()]);
        for index in order {
            let (start, end, text) = &places[index];
            let from = start.checked_add_signed(shift).unwrap();
            changed[index] = json!({"start": from, "end": from + text.len()});
            shift += text.len() as isize - (end - start) as isize;
        }
        // What belongs to one version of the question is undone together.
        let group = format!("{} {}", request["run"].as_str().unwrap(), request["group"]["amendments"]);
        document.apply(places, Some(group));
        completed(json!({"document": arguments["document"], "revision": document.revision(), "changes": changed}))
    }

    fn build(&mut self, name: &str, begins: bool) -> Value {
        let Some(document) = self.documents.get(name) else { return refused("not_found") };
        let revision = document.revision();
        let mut reads = vec![(name.to_owned(), revision.clone())];
        let included = document.text.split("\\input{").skip(1).filter_map(|rest| rest.split_once('}'));
        reads.extend(included.filter_map(|(name, _)| Some((name.to_owned(), self.documents.get(name)?.revision()))));
        let last = self.builds.iter().rposition(|build| build.document == name);
        let is_current = last.is_some_and(|last| self.builds[last].reads == reads);
        if begins && !is_current {
            if self.is_manual {
                return refused("manual");
            }
            // Its only command that is not known.
            let errors = document.text.match_indices("\\undefinedmacro");
            let errors = errors.map(|(at, _)| ("Undefined control sequence.".to_owned(), at)).collect();
            self.builds.push(Build { document: name.into(), revision, reads, errors });
        } else if !begins && last.is_none() {
            return refused("not_found");
        }
        let number = self.builds.iter().rposition(|build| build.document == name).unwrap();
        let build = &self.builds[number];
        let good = self.builds.iter().rposition(|build| build.document == name && build.errors.is_empty());
        let show = |(message, start): &(String, usize)| json!({"severity": "error", "message": message, "document": name, "start": start});
        let mut result = json!({"document": name, "revision": build.revision, "build": format!("b{}", number + 1),
            "state": if build.errors.is_empty() { "succeeded" } else { "failed" },
            "current": begins || is_current, "diagnostics": build.errors.iter().map(show).collect::<Vec<_>>()});
        if let Some(good) = good {
            result["last_good"] = format!("b{}", good + 1).into();
        }
        completed(result)
    }
}

impl Notebook {
    pub fn name(&self) -> String {
        format!("n{}", self.revision)
    }
}

impl Document {
    /// Every change since then as one list in the text of that time. What stands next to each other becomes one change,
    /// and that is only Lemma's own if all of it is.
    fn since(&self, number: usize, run: &str) -> Vec<Value> {
        /// So many bytes of that time, and what is there now: the same, or something else.
        struct Part {
            then: usize,
            now: usize,
            is_same: bool,
            is_own: bool,
        }
        let length = self.at(number).len();
        let mut parts = vec![Part { then: length, now: length, is_same: true, is_own: true }];
        for change in &self.changes[number..] {
            let is_own = change.group.as_ref().is_some_and(|group| group.split(' ').next() == Some(run));
            let mut shift = 0;
            for (start, end, text) in &change.places {
                let (from, to) = (start.checked_add_signed(shift).unwrap(), end.checked_add_signed(shift).unwrap());
                shift += text.len() as isize - (to - from) as isize;
                let (mut next, mut at, mut is_there) = (Vec::new(), 0, false);
                for part in parts {
                    let (begin, end) = (at, at + part.now);
                    at = end;
                    let (left, right) = (from.clamp(begin, end) - begin, end - to.clamp(begin, end));
                    let cut = part.now - left - right;
                    let same = |length| Part { then: length, now: length, ..part };
                    if part.is_same {
                        next.extend((left > 0).then(|| same(left)));
                    } else {
                        next.push(Part { now: left + right, is_own: part.is_own && (is_own || cut == 0), ..part });
                    }
                    if from <= end && !is_there {
                        is_there = true;
                        next.push(Part { then: 0, now: text.len(), is_same: false, is_own });
                    }
                    if part.is_same {
                        next.extend((cut > 0).then_some(Part { then: cut, now: 0, is_same: false, is_own }));
                        next.extend((right > 0).then(|| same(right)));
                    }
                }
                parts = next;
            }
        }
        let (mut at, mut changes) = (0, Vec::new());
        for parts in parts.chunk_by(|one, next| one.is_same == next.is_same) {
            let (then, now) =
                (parts.iter().map(|part| part.then).sum::<usize>(), parts.iter().map(|part| part.now).sum::<usize>());
            if !parts[0].is_same {
                let is_own = parts.iter().all(|part| part.is_own);
                changes.push(json!({"start": at, "end": at + then, "length": now, "own": is_own}));
            }
            at += then;
        }
        changes
    }
}
