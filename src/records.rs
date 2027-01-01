//! What programs have left and what was checked about it, for whoever wants to see it, check it again or pass it on:
//! `lemma artifacts`, `lemma verify` and `lemma export`, and the same inside a conversation. None of this needs an account or
//! asks a model, and none of it runs a program that a model has written.

use std::path::PathBuf;

#[cfg(not(windows))]
use crate::connect::Services;

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    /// The latest of everything, all of it, or one thing with where it comes from.
    Show {
        id: Option<String>,
        all: bool,
    },
    /// Keeps a copy of a file of the user, so that programs and checkers can read it.
    Add(PathBuf),
    Remove {
        id: String,
        insist: bool,
    },
    /// Has the same checker look again, or compares a file with what was kept.
    Verify(String),
    /// Has a checker look at two files.
    Check {
        checker: String,
        ids: [String; 2],
    },
    Export {
        id: String,
        to: Option<PathBuf>,
    },
}

#[cfg(not(windows))]
pub fn run(_: &Services, _: &Act) -> i32 {
    crate::once::note("Lemma cannot run programs on this system yet, so nothing was kept of any.");
    2
}

#[cfg(windows)]
pub use here::{
    At, Found, Said, check, check_again, checks, delete, export_to, find, holds, list, listing, remove, run, show,
};

#[cfg(windows)]
mod here {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt::Write as _;
    use std::fs::{self, File};
    use std::io::{self, Read, Write as _};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use lemma_exec::place::{free, sum};
    use serde_json::{Value, json};

    use super::Act;
    use crate::cli;
    use crate::compute::evidence::{ABANDONED, Archive, Artifact, FLOOR, Job, Verdict, Whence, Which};
    use crate::compute::{
        CADICAL, DEFINITIONS, Dropped, Halt, Install, LEAN_CHECK, Lab, OWN_CPP, SCOPE, SOLVER, Step, Trouble, adapter,
        exported, hex, is_name, own_cpp, read_statement, size, unavailable, undecided,
    };
    use crate::connect::Services;
    use crate::history::ago;
    use crate::once::note;
    use crate::os;
    use crate::screen::{self, escape};
    use crate::store::{self, Refusal};

    /// How many of each a list shows unless somebody wants all of them.
    const LISTED: usize = 40;
    const NOTHING: &str = "Programs have left nothing here yet.";

    /// What `lemma verify` ends with if nobody knows. What was accepted or is as it was ends with 0, and the opposite with 1.
    const OPEN: i32 = 3;

    /// Lines for people, and what the command ends with.
    #[derive(Debug)]
    pub struct Said {
        pub lines: Vec<String>,
        code: i32,
        /// It answers the question, whatever the answer is.
        is_answer: bool,
    }

    impl Said {
        pub fn good(lines: Vec<String>) -> Self {
            Self { lines, code: 0, is_answer: true }
        }

        fn bad(line: impl Into<String>) -> Self {
            Self { lines: vec![line.into()], code: 1, is_answer: false }
        }

        fn open(line: impl Into<String>) -> Self {
            Self { code: OPEN, ..Self::bad(line) }
        }

        /// What it comes to, for programs.
        pub fn outcome(&self) -> &'static str {
            match self.code {
                0 => "confirmed",
                OPEN => "undecided",
                _ if self.is_answer => "refuted",
                _ => "undecided",
            }
        }

        /// Whether it is what somebody has hoped for.
        pub fn is_good(&self) -> bool {
            self.code == 0
        }
    }

    fn why(code: &str) -> String {
        unavailable(code).trim_start_matches("Not run. ").to_owned()
    }

    /// Whose records these are, and where. Those of each host are in a place of their own.
    #[derive(Clone, Copy)]
    pub struct At<'a> {
        pub home: &'a Path,
        /// Where the tools are that everybody here shares.
        pub tools: &'a Path,
        pub scope: &'a str,
    }

    impl<'a> At<'a> {
        /// Those of the command line.
        pub fn own(home: &'a Path) -> Self {
            Self { home, tools: home, scope: SCOPE }
        }

        pub fn open(self) -> Result<Archive, Refusal> {
            Archive::open(self.home, self.scope, store::wall())
        }

        fn lab(self, install: &Arc<Install>) -> Lab {
            Lab::at(Arc::clone(install), self.tools, self.home, self.scope)
        }
    }

    pub fn run(services: &Services, act: &Act) -> i32 {
        let halt = Halt::default();
        let cancel = halt.cancel.clone();
        // Files can be large, and a checker can take its time.
        os::on_interrupt(Some(Box::new(move || cancel.trip())));
        let at = At::own(&services.home);
        let done = match act {
            Act::Show { id: None, all } => list(at, Which::All, *all),
            Act::Show { id: Some(id), .. } => show(at, id),
            Act::Add(file) => add(at, file, &halt),
            Act::Remove { id, insist } => remove(at, id, *insist),
            Act::Verify(id) => {
                // A proof in Lean can take many minutes.
                let tell = |step: Step| step.words().iter().for_each(|words| note(words));
                check_again(services.compute.as_ref(), at, id, None, &halt, &tell)
            }
            Act::Check { checker, ids } => check(services.compute.as_ref(), at, checker, ids, None, &halt),
            Act::Export { id, to } => export(at, id, to.as_deref(), &halt),
        };
        os::on_interrupt(None);
        match done {
            Ok(said) if said.is_answer => match cli::print(&(said.lines.join("\n") + "\n")) {
                0 => said.code,
                // To a script, any other code would be a word about what was checked.
                _ if matches!(act, Act::Verify(_) | Act::Check { .. }) => OPEN,
                failed => failed,
            },
            Ok(said) => {
                said.lines.iter().for_each(|line| note(line));
                said.code
            }
            Err(trouble) if trouble.code == "stopped" => {
                note("Stopped.");
                130
            }
            Err(trouble) => {
                note(format!("{} {}", why(trouble.code), trouble.more).trim_end());
                if matches!(act, Act::Verify(_) | Act::Check { .. }) { OPEN } else { 1 }
            }
        }
    }

    /// What there is, the latest last, so that it stands where people look first.
    pub fn list(at: At<'_>, which: Which<'_>, all: bool) -> Result<Said, Trouble> {
        Archive::sweep(at.home);
        if !Archive::exists(at.home).map_err(Trouble::new)? {
            return Ok(Said::good(vec![NOTHING.into()]));
        }
        let archive = at.open().map_err(Trouble::new)?;
        let (artifacts, verdicts) = (archive.artifacts(which), archive.verdicts(which));
        let (artifacts, verdicts) = (artifacts.map_err(Trouble::new)?, verdicts.map_err(Trouble::new)?);
        let mut programs = archive.jobs(which).map_err(Trouble::new)?;
        // A checker of Lemma stands there with what it has said.
        programs.retain(|job| adapter(&job.kind).is_none());
        if artifacts.is_empty() && verdicts.is_empty() && programs.is_empty() {
            return Ok(Said::good(vec![NOTHING.into()]));
        }
        let now = (store::wall())();
        let mut lines = Vec::new();
        let first = |count: usize| if all { 0 } else { count.saturating_sub(LISTED) };
        let earlier = first(artifacts.len()) + first(programs.len()) + first(verdicts.len());
        for one in &artifacts[first(artifacts.len())..] {
            let bytes = match one.gone {
                Some(_) => "removed".into(),
                None if !archive.has(one) => "missing".into(),
                None => size(one.bytes),
            };
            lines.push(format!("{}  {bytes:>8}  {:>8}  {}", one.id, ago(now - one.created), escape(&one.name)));
        }
        let part = |lines: &mut Vec<String>, is_there: bool| {
            if is_there && !lines.is_empty() {
                lines.push(String::new());
            }
        };
        part(&mut lines, !programs.is_empty());
        for one in &programs[first(programs.len())..] {
            let language = match &*one.kind {
                "cpp" => "C++",
                kind if kind == SOLVER => CADICAL,
                "lean" | LEAN_CHECK => "Lean",
                _ => "Python",
            };
            let (time, how) = (ago(now - one.began), ended(one));
            let text = one.program.as_ref().map(|hash| archive.program(hash)).transpose().map_err(Trouble::new)?;
            let begins = begins(&listing(one, &text.unwrap_or_default()));
            lines.push(format!("{}  {language:>8}  {time:>8}  {how}{begins}", one.id));
        }
        part(&mut lines, !verdicts.is_empty());
        for one in &verdicts[first(verdicts.len())..] {
            let word = word(one);
            lines.push(format!("{}   {word:>8}  {:>8}  {}", one.id, ago(now - one.created), screen::flat(&one.claim)));
        }
        lines.push(String::new());
        if earlier > 0 {
            lines.push(format!("There are {earlier} earlier ones. `lemma artifacts --all` lists them."));
        }
        let mut seen = BTreeSet::new();
        let kept = artifacts.iter().filter(|one| one.gone.is_none() && seen.insert(&one.hash));
        let bytes = kept.map(|one| one.bytes).sum::<u64>();
        lines.push(format!("{} in {}", size(bytes), archive.folder().display()));
        Ok(Said::good(lines))
    }

    /// How a program has ended, in few words.
    fn ended(job: &Job) -> String {
        if let Some(claim) = job.printed["says"].as_str() {
            return format!("says {}", escape(claim));
        }
        let code = job.code.as_ref().filter(|code| *code != "0").map(|code| format!(" {}", code.trim_matches('"')));
        let words =
            if job.outcome == "open" { "nobody knows how it ended".into() } else { job.outcome.replace('_', " ") };
        words + &escape(&code.unwrap_or_default())
    }

    /// The program as people read it. One in C++ is kept as a list of files, and for a solver there is what the formula means.
    pub fn listing(job: &Job, text: &str) -> String {
        if job.kind == SOLVER {
            return job.parameters["meaning"].as_str().unwrap_or_default().to_owned();
        }
        let mark = match &*job.kind {
            "cpp" => "//",
            LEAN_CHECK => "--",
            _ => return text.to_owned(),
        };
        let Ok(files) = serde_json::from_str::<Vec<Value>>(text) else { return text.to_owned() };
        let part = |file: &Value| {
            let [name, text] = ["name", "text"].map(|key| file[key].as_str().unwrap_or_default());
            format!("{mark} {name}\n{}\n", text.trim_end())
        };
        files.iter().map(part).collect::<Vec<_>>().join("\n")
    }

    /// The first words of a program that say something about it.
    fn begins(text: &str) -> String {
        const MOST: usize = 50;
        let says = |line: &&str| {
            !(line.is_empty()
                || line.starts_with("import ")
                || line.starts_with("from ")
                || line.starts_with("#include"))
        };
        // The name of the file comes first in one of several.
        let is_file = |line: &str| line.strip_prefix("// ").is_some_and(|name| is_name(name) && name.contains('.'));
        let line = text.lines().map(str::trim).filter(|line| !is_file(line)).find(says);
        let line = screen::visible(&escape(line.unwrap_or_default()));
        match line.char_indices().nth(MOST) {
            _ if line.is_empty() => line,
            Some((end, _)) => format!(" · {}…", &line[..end]),
            None => format!(" · {line}"),
        }
    }

    /// What was checked in a conversation, word for word. First come those that say something, and then those that came to no result.
    pub fn checks(at: At<'_>, conversation: &str) -> Result<[Vec<String>; 2], Trouble> {
        let mut both = [Vec::new(), Vec::new()];
        if !Archive::exists(at.home).map_err(Trouble::new)? {
            return Ok(both);
        }
        let archive = at.open().map_err(Trouble::new)?;
        let verdicts = archive.verdicts(Which::Conversation(conversation)).map_err(Trouble::new)?;
        let now = (store::wall())();
        for verdict in &verdicts {
            let lines = &mut both[usize::from(verdict.verdict == "inconclusive")];
            lines.push(format!("{} · {} · {}", verdict.id, word(verdict), since(now - verdict.created)));
            lines.extend(verdict_lines(verdict));
            lines.push(asked(&archive, verdict)?);
            lines.extend(proof_lines(&archive, verdict, 40)?);
            lines.push(String::new());
        }
        for lines in &mut both {
            lines.pop();
        }
        Ok(both)
    }

    /// For which version of the question somebody has asked for it. After a change nobody knows whether it still matters.
    fn asked(archive: &Archive, verdict: &Verdict) -> Result<String, Trouble> {
        let applied = archive.applied(verdict).map_err(Trouble::new)?;
        let first = applied.first().map(|(run, _)| run.clone());
        let one = |(run, revision): &(String, u32)| {
            let which = if Some(run) == first.as_ref() { "the question" } else { "a later question" };
            match revision {
                0 => format!("{which} as it was asked"),
                count => format!("{which} as it was after {}", screen::count((*count).into(), "change")),
            }
        };
        let asked = applied.iter().map(one).collect::<Vec<_>>().join(", ");
        Ok(line("Asked for", if asked.is_empty() { "no question of a conversation".into() } else { asked }))
    }

    /// In one word. It is about the claim of this check and about nothing else.
    fn word(verdict: &Verdict) -> &'static str {
        match &*verdict.verdict {
            "accepted" => "accepted",
            "rejected" => "rejected",
            _ => "nothing",
        }
    }

    fn unknown(id: &str) -> Trouble {
        let id = if crate::connect::is_profile(id) { id } else { "that name" };
        Trouble::new("artifact_unknown")
            .with(format!("There is nothing with {id}. `lemma artifacts` lists what there is."))
    }

    pub enum Found {
        Artifact(Artifact),
        Verdict(Verdict),
        Job(Job),
    }

    pub fn find(archive: &Archive, id: &str) -> Result<Found, Trouble> {
        let found = match id.split_once('-').map(|(kind, _)| kind) {
            Some("art") => archive.find(id).map(|one| one.map(Found::Artifact)),
            Some("ev") => archive.verdict(id).map(|one| one.map(Found::Verdict)),
            Some("job") => archive.job_named(id).map(|one| one.map(Found::Job)),
            _ => Ok(None),
        };
        found.map_err(Trouble::new)?.ok_or_else(|| unknown(id))
    }

    fn existing(at: At<'_>, id: &str) -> Result<Archive, Trouble> {
        let is_there = Archive::exists(at.home).map_err(Trouble::new)?;
        if is_there { at.open().map_err(Trouble::new) } else { Err(unknown(id)) }
    }

    fn line(name: &str, text: impl AsRef<str>) -> String {
        format!("{name:<12}{}", escape(text.as_ref()))
    }

    /// One thing, where it comes from and what else has to do with it.
    pub fn show(at: At<'_>, id: &str) -> Result<Said, Trouble> {
        let archive = existing(at, id)?;
        let now = (store::wall())();
        let mut lines = Vec::new();
        match find(&archive, id)? {
            Found::Artifact(one) => {
                let state = match one.gone {
                    Some(at) => format!("removed {}", since(now - at)),
                    None if !archive.has(&one) => "missing from the disk, or not as long as it was".into(),
                    None => format!("kept {}", since(now - one.created)),
                };
                lines.push(format!("{} · {} · {} · {state}", one.id, escape(&one.name), size(one.bytes)));
                lines.push(line("SHA-256", &one.hash));
                if one.gone.is_none() {
                    lines.push(line("File", archive.content(&one.hash).display().to_string()));
                }
                match one.job {
                    Some(key) => {
                        let job = archive.job(key).map_err(Trouble::new)?;
                        lines.push(line("Made by", brief(&job)));
                        lines.extend(file_lines(&job, Some(&one.name)));
                    }
                    None => lines.push(line("Made by", "nobody here. You have brought it.")),
                }
                for (job, role) in archive.used_in(&one).map_err(Trouble::new)? {
                    let role = if role.bytes().all(|byte| byte.is_ascii_digit()) { "" } else { &format!(" as {role}") };
                    lines.push(line("Read by", format!("{}{role}", brief(&job))));
                }
                for verdict in archive.verdicts_about(&one).map_err(Trouble::new)? {
                    let claim = screen::flat(&verdict.claim);
                    lines.push(line("Check", format!("{} {}: {claim}", verdict.id, word(&verdict))));
                }
            }
            Found::Verdict(one) => {
                let job = archive.job(one.job).map_err(Trouble::new)?;
                lines.push(format!("{} · {} · {}", one.id, word(&one), since(now - one.created)));
                lines.extend(verdict_lines(&one));
                let about: Value = serde_json::from_str(&one.about).unwrap_or_default();
                let part = |name: &str| about[name].as_str().unwrap_or("unknown").to_owned();
                let (name, version) = (part("checker"), &about["version"]);
                match about["cake_lpr"].is_string() {
                    true => {
                        let (own, other) = (part("lemma"), part("cake_lpr"));
                        lines.push(line("Checker", format!("{name} {version}, in Lemma {own}")));
                        lines.push(line("", format!("and cake_lpr, SHA-256 {other}")));
                    }
                    false => {
                        lines.push(line("Checker", format!("{name} {version}, SHA-256 {}", part("script"))));
                        if job.kind != LEAN_CHECK {
                            lines.push(line("Python", format!("the one with the list {}", part("runtime"))));
                        }
                    }
                }
                lines.extend(lean_lines(&job));
                lines.push(asked(&archive, &one)?);
                lines.extend(read_lines(&archive, &job)?);
                lines.push(line("Carried out", format!("{} ({})", job.id, took(&job))));
                lines.extend(proof_lines(&archive, &one, usize::MAX)?);
            }
            Found::Job(one) => {
                lines.push(format!("{} · {} · {}", one.id, kind(&one), since(now - one.began)));
                lines.push(line("Ended", ended(&one)));
                if one.printed["ended_with_it"].is_string() {
                    lines.push(line("", "Processes that it had started were ended with it."));
                }
                lines.push(line("Took", took(&one)));
                lines.push(line("Belongs to", place(&one)));
                lines.push(line("With", with(&one.environment)));
                lines.extend(file_lines(&one, None));
                lines.extend(lean_lines(&one));
                lines.extend(read_lines(&archive, &one)?);
                lines.extend(solver_lines(&one));
                let past = after(&one);
                if !past.is_empty() {
                    let past = past.join(", ");
                    lines.push(line(
                        "Came after",
                        format!("{past}, in the same folder. It can have used what they left there"),
                    ));
                }
                for made in archive.made_by(one.key).map_err(Trouble::new)? {
                    lines.push(line("Has left", format!("{} {}, {}", made.id, made.name, size(made.bytes))));
                }
                for (name, text) in [("Printed", &one.printed["stdout"]), ("Errors", &one.printed["stderr"])] {
                    if let Some(text) = text.as_str().filter(|text| !text.trim().is_empty()) {
                        lines.push(String::new());
                        lines.push(format!("{name}:"));
                        lines.extend(
                            text.trim_end().lines().map(|line| format!("    {}", screen::visible(&escape(line)))),
                        );
                    }
                }
                if let Some(hash) = &one.program {
                    lines.push(String::new());
                    lines.push(format!("Program, SHA-256 {hash}:"));
                    let text = listing(&one, &archive.program(hash).map_err(Trouble::new)?);
                    lines.extend(text.lines().map(|line| format!("    {}", screen::visible(&escape(line)))));
                }
            }
        }
        Ok(Said::good(lines))
    }

    /// What a solver was asked, word for word.
    fn solver_lines(job: &Job) -> Vec<String> {
        if job.kind != SOLVER {
            return Vec::new();
        }
        let (of, asked) = (&job.parameters, &job.parameters["asked"]);
        let size =
            format!("{} variables, {} clauses, SHA-256 {}", of["variables"], of["clauses"], text(&of["formula"]));
        let limits = format!(
            "{} s, {} GiB of memory, {} MB for a proof",
            asked["seconds"], asked["memory_gb"], asked["proof_megabytes"]
        );
        let left = |what: &str| of["left_out"][what].as_u64().unwrap_or_default();
        let left = Dropped { literals: left("literals"), clauses: left("clauses") }.words();
        let mut lines = vec![line("Formula", size)];
        lines.extend(left.map(|left| line("Left out", left)));
        lines.extend([
            line("Options", options(job)),
            line("At most", limits),
            line("Meaning", screen::visible(text(&of["meaning"])).replace('\n', " ")),
            line("", "Nobody has checked that the formula means this."),
        ]);
        lines
    }

    fn text(value: &Value) -> &str {
        value.as_str().unwrap_or("unknown")
    }

    fn options(job: &Job) -> String {
        let all = job.parameters["options"].as_array().into_iter().flatten();
        all.filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
    }

    /// The programs that have worked in the same folder before this one.
    fn after(job: &Job) -> Vec<String> {
        let all = job.parameters["after"].as_array().into_iter().flatten();
        all.filter_map(Value::as_str).filter(|id| crate::connect::is_profile(id)).map(str::to_owned).collect()
    }

    fn since(milliseconds: i64) -> String {
        match ago(milliseconds) {
            now if now == "just now" => now,
            time => format!("{time} ago"),
        }
    }

    fn verdict_lines(verdict: &Verdict) -> Vec<String> {
        let mut lines = vec![line("Claim", screen::flat(&verdict.claim))];
        match (&*verdict.verdict, &verdict.why) {
            ("rejected", Some(why)) => lines.push(line("Not so", screen::flat(why))),
            ("inconclusive", why) => {
                lines.push(line("No result", undecided(why.as_deref().unwrap_or_default())));
            }
            _ => {}
        }
        lines.extend(verdict.assumes.iter().map(|text| line("Not checked", screen::flat(text))));
        lines
    }

    /// For a proof in Lean, everything that decides what it proves, and how somebody else reads that. The claim has only a part of it.
    /// Each line has a mark, so nothing in there looks like a line of Lemma's own. More than `most` of them are for whoever looks at
    /// this verdict alone.
    fn proof_lines(archive: &Archive, verdict: &Verdict, most: usize) -> Result<Vec<String>, Trouble> {
        let job = archive.job(verdict.job).map_err(Trouble::new)?;
        if job.kind != LEAN_CHECK {
            return Ok(Vec::new());
        }
        let uses = archive.uses(job.key).map_err(Trouble::new)?;
        let kept = uses.iter().find(|(one, role)| role == "statement" && one.gone.is_none());
        let text = kept.and_then(|(one, _)| read_statement(&archive.content(&one.hash), &one.hash));
        let text = text.unwrap_or_else(|| "It is not here any more, or somebody has changed it.".into());
        let mut lines = Vec::new();
        for (name, text) in [
            ("What was to be proven", &*text),
            ("What nanoda has read as that", job.printed["read_by_nanoda"].as_str().unwrap_or_default()),
        ] {
            if text.is_empty() {
                continue;
            }
            lines.push(format!("    {name}:"));
            let all = text.trim_end().lines().count();
            lines.extend(
                text.lines().take(most.min(all)).map(|line| format!("    | {}", screen::visible(&escape(line)))),
            );
            if all > most {
                let more = screen::count((all - most) as i64, "more line");
                lines.push(format!("    {more}: lemma artifacts {}", verdict.id));
            }
        }
        Ok(lines)
    }

    fn read_lines(archive: &Archive, job: &Job) -> Result<Vec<String>, Trouble> {
        let uses = archive.uses(job.key).map_err(Trouble::new)?;
        let shown = |(one, role): (Artifact, String)| {
            let role = if role.bytes().all(|byte| byte.is_ascii_digit()) { String::new() } else { format!(", {role}") };
            let gone = match one.gone {
                Some(_) => ", removed since",
                None if !archive.has(&one) => ", missing",
                None => "",
            };
            line("Has read", format!("{} {}, {}{role}{gone}, SHA-256 {}", one.id, one.name, size(one.bytes), one.hash))
        };
        Ok(uses.into_iter().map(shown).collect())
    }

    fn kind(job: &Job) -> String {
        match &*job.kind {
            "python" => "a Python program".into(),
            "cpp" => "a C++ program".into(),
            kind if kind == SOLVER => format!("a search by {CADICAL}"),
            "lean" => "a source for Lean".into(),
            LEAN_CHECK => "a proof in Lean and its two checkers".into(),
            checker => format!("Lemma's checker {checker}"),
        }
    }

    /// For a program that was a file in somebody's folder: which one, with what, and where its results have gone. The files there can
    /// have changed since, and these are the hashes of what has run.
    fn file_lines(job: &Job, left: Option<&str>) -> Vec<String> {
        let project = &job.parameters["project"];
        let Some(file) = project["file"].as_str() else { return Vec::new() };
        let mut lines = vec![line("Program", format!("{} in the folder of the conversation", escape(file)))];
        if project["arguments"].as_array().is_some_and(|all| !all.is_empty()) {
            lines.push(line("Arguments", escape(&project["arguments"].to_string())));
        }
        for one in project["files"].as_array().into_iter().flatten().filter(|_| left.is_none()) {
            lines.push(line("Was there", format!("{}, SHA-256 {}", escape(text(&one[0])), text(&one[1]))));
        }
        for one in project["into"].as_array().into_iter().flatten() {
            if left.is_none_or(|name| one[0] == name) {
                lines.push(line("Written to", escape(text(&one[1]))));
            }
        }
        lines
    }

    /// Whether this is a way to a source file below some folder.
    fn is_source_path(name: &str) -> bool {
        let is_part = |part: &str| !part.is_empty() && !part.ends_with(['.', ' ']) && !part.contains([':', '\\', '\0']);
        name.split('/').all(is_part) && !name.ends_with(".exe")
    }

    /// What has read a proof, and how somebody else can do the same. Nothing for everything that is no proof.
    fn lean_lines(job: &Job) -> Vec<String> {
        let part = |name: &str| job.environment[name].as_str().unwrap_or("unknown").to_owned();
        if job.environment["lean"].is_null() {
            return Vec::new();
        }
        let mut lines = vec![
            line("Lean", format!("{} (its files: {})", part("lean"), part("lean_files"))),
            line("Mathlib", part("mathlib")),
            line("Checkers", part("checkers")),
        ];
        let commands = job.parameters["commands"].as_array().into_iter().flatten().filter_map(Value::as_str);
        lines.extend(commands.map(|command| line("Command", command)));
        lines
    }

    fn brief(job: &Job) -> String {
        format!("{}, {}, {}", job.id, kind(job), job.outcome.replace('_', " "))
    }

    fn place(job: &Job) -> String {
        let changes = match job.revision {
            0 => String::new(),
            count => format!(", a question as it was after {}", screen::count(count.into(), "change")),
        };
        match &job.conversation {
            Some(id) if id == ABANDONED => "a conversation that was deleted. Something else still needs this".into(),
            Some(id) => format!("conversation {id}{changes}"),
            None => "no saved conversation".into(),
        }
    }

    fn took(job: &Job) -> String {
        match (job.ms, job.cpu_ms, job.memory) {
            (Some(ms), Some(cpu), Some(memory)) => format!(
                "{:.1} s, {:.1} s of processor time, at most {} of memory",
                ms as f64 / 1e3,
                cpu as f64 / 1e3,
                size(memory)
            ),
            _ => "nobody knows how long".into(),
        }
    }

    fn with(environment: &Value) -> String {
        let part = |name: &str| environment[name].as_str().unwrap_or("?");
        let own = |name: &str, hash: &str| format!("Lemma {}, {} (SHA-256 {})", part("lemma"), part(name), part(hash));
        let mut text = match environment["compiler"].as_str() {
            Some(compiler) => format!("Lemma {}, {compiler} (its files: {})", part("lemma"), part("tools")),
            None if environment["solver"].is_string() => own("solver", "cadical"),
            None if environment["checker"].is_string() => own("checker", "cake_lpr"),
            // What belongs to it has lines of its own.
            None if environment["lean"].is_string() => format!("Lemma {}, Lean {}", part("lemma"), part("lean")),
            None => format!("Lemma {}, Python {} (its files: {})", part("lemma"), part("python"), part("runtime")),
        };
        let all = |name: &str| environment[name].as_array().into_iter().flatten();
        for package in all("packages").chain(all("libraries")) {
            let part = |at: usize| escape(package[at].as_str().unwrap_or("?"));
            let _ = write!(text, ", {} {}", part(0), part(1));
        }
        for source in all("sources") {
            let part = |name: &str| escape(source[name].as_str().unwrap_or("?"));
            let _ = write!(text, ", {} {} (commit {})", part("repository"), part("revision"), part("commit"));
        }
        text
    }

    fn add(at: At<'_>, file: &Path, halt: &Halt) -> Result<Said, Trouble> {
        let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let kept = at.open().and_then(|mut archive| archive.add(file, &name, FLOOR, halt));
        match kept {
            Ok(one) => {
                // Whoever reads this in a script wants the first line.
                note(
                    "Whatever a program prints of it goes to the provider of the model. Programs can only read it once somebody names its ID.",
                );
                Ok(Said::good(vec![format!("{}  {}  {}", one.id, size(one.bytes), escape(&one.name))]))
            }
            Err("file_unreadable") => Ok(Said::bad("This file cannot be read, so nothing was kept.")),
            Err("file_unfit") => {
                Ok(Said::bad("This is no ordinary file, or it has more than 8 GiB. Nothing was kept."))
            }
            Err("file_changed") => Ok(Said::bad("Somebody was still writing to this file, so nothing was kept.")),
            Err(code) => Err(Trouble::new(code)),
        }
    }

    pub fn remove(at: At<'_>, id: &str, insist: bool) -> Result<Said, Trouble> {
        let mut archive = existing(at, id)?;
        let one = match find(&archive, id)? {
            Found::Artifact(one) => one,
            Found::Verdict(one) => {
                let job = archive.job(one.job).map_err(Trouble::new)?;
                return remove_record(archive, &job, id, insist);
            }
            Found::Job(one) => return remove_record(archive, &one, id, insist),
        };
        if one.gone.is_some() {
            return Ok(Said::good(vec![format!("{id} was removed before.")]));
        }
        let needed = archive.needed_by(&one).map_err(Trouble::new)?;
        if !needed.is_empty() && !insist {
            return Ok(Said::bad(format!(
                "Without it nobody can check {} again. `lemma export` keeps a copy elsewhere, and `lemma artifacts remove {id} \
                    --anyway` removes it.",
                needed.join(", ")
            )));
        }
        let left = archive.remove(&one).map_err(Trouble::new)?;
        let record = if archive.find(id).map_err(Trouble::new)?.is_some() { " Its record stays." } else { "" };
        Ok(Said::good(vec![match left {
            Some(0) => format!("Removed {id}. Another file has the same content, so no room was won.{record}"),
            Some(bytes) => format!("Removed {id}, {}.{record}", size(bytes)),
            None => {
                format!("Removed {id}. Another program has it open, so the room is free a while after that.{record}")
            }
        }]))
    }

    /// The record of a program, or that of a check with what was said there.
    fn remove_record(mut archive: Archive, job: &Job, id: &str, insist: bool) -> Result<Said, Trouble> {
        let made = archive.made_by(job.key).map_err(Trouble::new)?;
        let kept: Vec<_> = made.iter().filter(|one| one.gone.is_none()).map(|one| &*one.id).collect();
        if !kept.is_empty() {
            return Ok(Said::bad(format!("It says where {} comes from. Remove that first.", kept.join(", "))));
        }
        for one in &made {
            if let Some((other, _)) = archive.used_in(one).map_err(Trouble::new)?.first() {
                return Ok(Said::bad(format!(
                    "{} has read what this has left, so its record needs this one.",
                    other.id
                )));
            }
        }
        let accepted = archive.accepted_by(job.key).map_err(Trouble::new)?;
        if !accepted.is_empty() && !insist {
            return Ok(Said::bad(format!(
                "{} has accepted something. `lemma artifacts remove {id} --anyway` removes the record of that.",
                accepted.join(", ")
            )));
        }
        if job.outcome == "open" && !insist {
            return Ok(Said::bad(format!(
                "It can still be running. If you know that it is not, `lemma artifacts remove {id} --anyway` removes this record."
            )));
        }
        archive.forget(job).map_err(Trouble::new)?;
        Ok(Said::good(vec![format!("Removed the record {id}.")]))
    }

    /// Compares a file with what was kept, or has the same checker look at the same files again. To run a program of the model
    /// again is something else, and nothing here does that.
    pub fn check_again(
        install: Option<&Arc<Install>>,
        at: At<'_>,
        id: &str,
        conversation: Option<&str>,
        halt: &Halt,
        tell: &dyn Fn(Step),
    ) -> Result<Said, Trouble> {
        let archive = existing(at, id)?;
        let verdict = match find(&archive, id)? {
            Found::Artifact(one) if one.gone.is_some() => {
                return Ok(Said::open(format!("{id} was removed. Only its record is left.")));
            }
            Found::Artifact(one) => {
                return match Lab::intact(&archive, &one, halt)? {
                    true => Ok(Said::good(vec![
                        format!("{id} is what was kept, byte for byte: {}, SHA-256 {}.", size(one.bytes), one.hash),
                        "This says nothing about what it means.".into(),
                    ])),
                    false => Ok(Said {
                        is_answer: true,
                        ..Said::bad(format!("{id} is missing or was changed since it was kept."))
                    }),
                };
            }
            Found::Job(one) => {
                let verdicts = archive.verdicts_of(one.key).map_err(Trouble::new)?;
                return Ok(Said::open(match verdicts.first() {
                    Some(verdict) => format!("This is the record of a check. `lemma verify {}` does it again.", verdict.id),
                    None => "This is the record of a program and no check. Lemma does not run a program again by itself. Ask for \
                        that in a conversation, or export it."
                        .into(),
                }));
            }
            Found::Verdict(verdict) => verdict,
        };
        let job = archive.job(verdict.job).map_err(Trouble::new)?;
        let uses = archive.uses(verdict.job).map_err(Trouble::new)?;
        drop(archive);
        let of = |role: &str| uses.iter().find(|(_, own)| own == role).map(|(one, _)| one.id.clone());
        let mut said = if job.kind == LEAN_CHECK {
            let (Some(statement), Some(source)) = (of("statement"), of("source")) else {
                return Err(Trouble::new("evidence_damaged"));
            };
            let conversation = conversation.map(str::to_owned).or(job.conversation);
            prove(install, at, &[statement, source], conversation, halt, tell)?
        } else {
            let Some(checker) = adapter(&job.kind) else {
                return Ok(Said::open(format!("This Lemma has no checker with the name {}.", escape(&job.kind))));
            };
            let [Some(problem), Some(witness)] = checker.roles.map(of) else {
                return Err(Trouble::new("evidence_damaged"));
            };
            check(install, at, checker.name, &[problem, witness], conversation, halt)?
        };
        let about = |text: &str| -> Value { serde_json::from_str(text).unwrap_or_default() };
        if let Some(again) = said.lines.first().and_then(|line| line.split(' ').next()).map(str::to_owned) {
            let archive = at.open().map_err(Trouble::new)?;
            if let Some(again) = archive.verdict(&again).map_err(Trouble::new)? {
                let (now, then) = (about(&again.about), about(&verdict.about));
                // Somebody has changed the records since. What the checker says now is right, and about something else.
                said.lines.push(match (again.verdict == verdict.verdict, &*again.verdict) {
                    (_, "inconclusive") => format!("So {id} was neither confirmed nor refuted by this."),
                    _ if !again.is_about_the_same(&verdict) => {
                        said.code = OPEN;
                        format!("These are not the files that {id} is about, so nothing was confirmed.")
                    }
                    (true, _) if again.claim != verdict.claim => {
                        said.code = OPEN;
                        format!(
                            "The record of {id} says something else about these files, and nobody has confirmed that."
                        )
                    }
                    (true, _) => format!("That is what {id} says."),
                    (false, _) => format!("THAT IS NOT WHAT {id} SAYS. One of the two is wrong."),
                });
                let parts = ["version", "script", "lemma", "cake_lpr", "lean", "mathlib", "checkers"];
                if parts.iter().any(|part| now[part] != then[part]) {
                    said.lines.push(format!("The checker is another version than the one of {id}."));
                }
            }
        }
        Ok(said)
    }

    /// Has Lean and its two checkers go through a proof again. Nobody has to have switched that on, because no model has a part in it.
    fn prove(
        install: Option<&Arc<Install>>,
        at: At<'_>,
        ids: &[String; 2],
        conversation: Option<String>,
        halt: &Halt,
        tell: &dyn Fn(Step),
    ) -> Result<Said, Trouble> {
        let Some(install) = install else {
            return Ok(Said::open("This Lemma came without the parts that run programs, so it cannot run Lean."));
        };
        let whence = Whence { conversation, ..Whence::default() };
        let verdict = at.lab(install).prove_again(at.tools, ids, &whence, halt, tell)?;
        let mut said = said_of(&verdict);
        said.lines.extend(proof_lines(&at.open().map_err(Trouble::new)?, &verdict, usize::MAX)?);
        Ok(said)
    }

    fn said_of(verdict: &Verdict) -> Said {
        let mut lines = vec![format!("{} · {}", verdict.id, word(verdict))];
        lines.extend(verdict_lines(verdict));
        let code = match &*verdict.verdict {
            "accepted" => 0,
            "rejected" => 1,
            _ => OPEN,
        };
        Said { lines, code, is_answer: true }
    }

    pub fn check(
        install: Option<&Arc<Install>>,
        at: At<'_>,
        checker: &str,
        ids: &[String; 2],
        conversation: Option<&str>,
        halt: &Halt,
    ) -> Result<Said, Trouble> {
        let Some(install) = install else {
            return Ok(Said::open("This Lemma came without the parts that run programs, so it cannot run a checker."));
        };
        let Some(checker) = adapter(checker) else {
            let names = crate::compute::checkers().collect::<Vec<_>>().join(", ");
            return Ok(Said { code: 2, ..Said::bad(format!("There is no such checker. These are there: {names}.")) });
        };
        // It goes with the conversation in which somebody asks for it, or else with the one that has made the files. Otherwise it
        // would keep them when that one is deleted.
        let archive = existing(at, &ids[0])?;
        let conversation = conversation.map(str::to_owned).or_else(|| {
            ids.iter().find_map(|id| {
                let one = archive.find(id).ok()??;
                archive.job(one.job?).ok()?.conversation
            })
        });
        drop(archive);
        let whence = Whence { conversation, ..Whence::default() };
        let lab = at.lab(install);
        let (verdict, _) = lab.check(checker, ids, &whence, true, halt)?;
        Ok(said_of(&verdict))
    }

    /// Whether there is something of a conversation that nobody could make again: files, or checks that were accepted.
    pub fn holds(at: At<'_>, conversation: &str) -> Result<bool, Refusal> {
        if !Archive::exists(at.home)? {
            return Ok(false);
        }
        let (archive, which) = (at.open()?, Which::Conversation(conversation));
        Ok(archive.artifacts(which)?.iter().any(|one| one.gone.is_none())
            || archive.verdicts(which)?.iter().any(|one| one.verdict == "accepted"))
    }

    /// Removes everything that belongs to a conversation. Returns whether there was anything.
    pub fn delete(at: At<'_>, conversation: &str) -> Result<bool, Refusal> {
        Archive::sweep(at.home);
        if !Archive::exists(at.home)? {
            return Ok(false);
        }
        let mut archive = at.open()?;
        let is_there = !archive.jobs(Which::Conversation(conversation))?.is_empty();
        if is_there {
            archive.delete(conversation)?;
        }
        Ok(is_there)
    }

    /// What has become of each file of an export: `present`, `removed` or `damaged`.
    type States = BTreeMap<i64, &'static str>;

    /// Everything that somebody needs to understand one thing, and what it comes from.
    #[derive(Default)]
    struct Parcel {
        jobs: BTreeMap<i64, Job>,
        artifacts: BTreeMap<i64, Artifact>,
        verdicts: BTreeMap<i64, Verdict>,
        /// Programs that something in here can depend on, and whose records somebody has removed.
        lost: BTreeSet<String>,
    }

    impl Parcel {
        fn add_job(&mut self, archive: &Archive, key: i64) -> Result<(), Refusal> {
            let mut open = vec![key];
            while let Some(key) = open.pop() {
                if self.jobs.contains_key(&key) {
                    continue;
                }
                let job = archive.job(key)?;
                for id in after(&job) {
                    match archive.job_named(&id)? {
                        Some(one) => open.push(one.key),
                        None => drop(self.lost.insert(id)),
                    }
                }
                self.jobs.insert(key, job);
                let others = archive.uses(key)?.into_iter().map(|(one, _)| one);
                for one in others.chain(archive.made_by(key)?) {
                    open.extend(one.job);
                    self.artifacts.insert(one.key, one);
                }
            }
            Ok(())
        }

        fn add(&mut self, archive: &Archive, found: Found) -> Result<(), Refusal> {
            match found {
                Found::Job(one) => self.add_job(archive, one.key)?,
                Found::Verdict(one) => {
                    self.add_job(archive, one.job)?;
                    self.verdicts.insert(one.key, one);
                }
                Found::Artifact(one) => {
                    for verdict in archive.verdicts_about(&one)? {
                        self.add(archive, Found::Verdict(verdict))?;
                    }
                    one.job.into_iter().try_for_each(|key| self.add_job(archive, key))?;
                    self.artifacts.insert(one.key, one);
                }
            }
            Ok(())
        }
    }

    /// A name that every system takes, and that does nothing when somebody opens the folder or this file. With some endings
    /// Windows already acts when it only shows them.
    fn plain(name: &str) -> String {
        const HARMLESS: [&str; 18] = [
            "txt", "json", "jsonl", "csv", "tsv", "md", "tex", "log", "cnf", "lrat", "drat", "g6", "s6", "d6", "dat",
            "bin", "npy", "png",
        ];
        let is_plain = |character: char| character.is_ascii_alphanumeric() || "._-".contains(character);
        let name: String = name.chars().map(|one| if is_plain(one) { one } else { '_' }).take(80).collect();
        let name = name.trim_matches('.');
        match name.rsplit_once('.') {
            Some((_, end)) if !HARMLESS.contains(&&*end.to_ascii_lowercase()) => format!("{name}.data"),
            _ => name.to_owned(),
        }
    }

    fn export(at: At<'_>, id: &str, to: Option<&Path>, halt: &Halt) -> Result<Said, Trouble> {
        let archive = existing(at, id)?;
        let to = to.map_or_else(|| PathBuf::from(format!("lemma-{id}")), Path::to_owned);
        let place = escape(&to.display().to_string());
        let Exported { files, records, checks, missing } = match export_to(&archive, id, &to, halt) {
            Err(trouble) if trouble.code == "place_taken" => {
                return Ok(Said::bad(format!("{place} has to be a new folder in one that exists.")));
            }
            done => done?,
        };
        let mut lines = vec![format!(
            "{place}: {}, {}, {}",
            screen::count(files as i64, "file"),
            screen::count(records as i64, "record"),
            screen::count(checks as i64, "check"),
        )];
        if missing > 0 {
            let files = screen::count(missing as i64, "file");
            lines.push(format!(
                "{files} could not be added, because somebody has removed or changed them. record.json says which."
            ));
        }
        lines.push("README.txt says how anybody can check this. The conversation itself is not in there.".into());
        Ok(Said::good(lines))
    }

    /// What is in an export.
    pub struct Exported {
        pub files: usize,
        pub records: usize,
        pub checks: usize,
        pub missing: usize,
    }

    /// Writes one thing, or everything of a conversation, into a new folder, with all that it comes from.
    pub fn export_to(archive: &Archive, id: &str, to: &Path, halt: &Halt) -> Result<Exported, Trouble> {
        let mut parcel = Parcel::default();
        let of = Which::Conversation(id);
        let gathered = match id.contains('-') {
            true => parcel.add(archive, find(archive, id)?),
            false => (|| {
                archive.jobs(of)?.iter().try_for_each(|job| parcel.add_job(archive, job.key))?;
                parcel.verdicts.extend(archive.verdicts(of)?.into_iter().map(|one| (one.key, one)));
                Ok(())
            })(),
        };
        gathered.map_err(Trouble::new)?;
        if parcel.jobs.is_empty() && parcel.artifacts.is_empty() {
            return Err(unknown(id));
        }
        let bytes = parcel.artifacts.values().filter(|one| one.gone.is_none()).map(|one| one.bytes).sum::<u64>();
        // Whatever is there already is not ours.
        if fs::create_dir(to).is_err() || !fs::symlink_metadata(to).is_ok_and(|about| about.is_dir()) {
            return Err(Trouble::new("place_taken"));
        }
        let written = match free(to).is_some_and(|free| free >= bytes.saturating_add(FLOOR / 8)) {
            true => write_parcel(archive, &parcel, id, to, halt),
            false => Err(Trouble::new("disk_low")),
        };
        match written {
            Ok(states) => {
                let missing = states.values().filter(|state| **state != "present").count();
                let (records, checks) = (parcel.jobs.len(), parcel.verdicts.len());
                Ok(Exported { files: parcel.artifacts.len() - missing, records, checks, missing })
            }
            Err(trouble) => {
                // Half of it would look like all of it.
                lemma_exec::place::remove(to);
                Err(trouble)
            }
        }
    }

    /// Returns what has become of each file.
    fn write_parcel(archive: &Archive, parcel: &Parcel, id: &str, to: &Path, halt: &Halt) -> Result<States, Trouble> {
        let storage = |_: io::Error| Trouble::new("storage");
        for folder in ["artifacts", "programs", "checkers"] {
            fs::create_dir(to.join(folder)).map_err(storage)?;
        }
        let mut sums = BTreeMap::new();
        let mut files = Vec::new();
        let mut states = States::new();
        for one in parcel.artifacts.values() {
            let name = format!("artifacts/{}-{}", one.id, plain(&one.name));
            let state = match one.gone.is_some() {
                true => "removed",
                false => match copy(&archive.content(&one.hash), &to.join(&name), halt)? {
                    Some(hash) if hash == one.hash => "present",
                    _ => {
                        let _ = fs::remove_file(to.join(&name));
                        "damaged"
                    }
                },
            };
            if state == "present" {
                sums.insert(name.clone(), one.hash.clone());
            }
            states.insert(one.key, state);
            let job = one.job.and_then(|key| parcel.jobs.get(&key)).map(|job| &job.id);
            files.push(json!({"id": one.id, "file": name, "state": state, "name": one.name, "bytes": one.bytes,
                "sha256": one.hash, "role": one.role, "made_by": job, "created_ms": one.created}));
        }
        let mut programs = BTreeMap::new();
        let mut jobs = Vec::new();
        for job in parcel.jobs.values() {
            let mut file = None;
            if let Some(hash) = &job.program {
                let text = archive.program(hash).map_err(Trouble::new)?;
                let sources = (job.kind == "cpp").then(|| serde_json::from_str::<Vec<Value>>(&text).ok()).flatten();
                let name = match (adapter(&job.kind), &sources) {
                    (Some(_), _) => format!("checkers/{}-{}.py", plain(&job.kind), &hash[..12]),
                    (None, Some(_)) => format!("programs/{}", &hash[..12]),
                    (None, None) if job.kind == LEAN_CHECK => format!("checkers/{LEAN_CHECK}-{}", &hash[..12]),
                    // Its end says that nobody has to run it, and what it is stands in the record.
                    (None, None) => format!("programs/{}.txt", &hash[..12]),
                };
                for one in sources.iter().flatten() {
                    // They have to be called as they were, or none of them finds another one.
                    let [file, text] = ["name", "text"].map(|key| one[key].as_str().unwrap_or_default());
                    if is_name(file) || job.parameters["project"].is_object() && is_source_path(file) {
                        programs.insert(format!("{name}/{file}"), text.to_owned());
                    }
                }
                if job.kind == LEAN_CHECK {
                    let axioms =
                        serde_json::from_value::<Vec<String>>(job.printed["axioms"].clone()).unwrap_or_default();
                    let files = exported(&text, &axioms).ok_or(Trouble::new("evidence_damaged"))?;
                    programs.extend(files.into_iter().map(|(file, text)| (format!("{name}/{file}"), text)));
                } else if sources.is_none() {
                    programs.insert(name.clone(), text);
                }
                file = Some(name);
            }
            let read: Vec<_> = archive
                .uses(job.key)
                .map_err(Trouble::new)?
                .into_iter()
                .map(|(one, role)| json!({"id": one.id, "role": role, "sha256": one.hash}))
                .collect();
            jobs.push(json!({"id": job.id, "kind": job.kind, "program": file, "program_sha256": job.program,
                "conversation": job.conversation, "position_of_the_question": job.question, "changes_of_the_question": job.revision,
                "operation": job.operation, "parameters": job.parameters, "environment": job.environment, "read": read,
                "outcome": job.outcome, "exit_code": job.code, "ms": job.ms, "cpu_ms": job.cpu_ms, "peak_memory": job.memory,
                "printed": job.printed, "began_ms": job.began}));
        }
        if parcel.jobs.values().any(is_current_cpp) {
            programs.extend(OWN_CPP.map(|(name, text)| (format!("lemma/{name}"), text.to_owned())));
        }
        for (name, text) in &programs {
            fs::create_dir_all(to.join(name).parent().unwrap_or(to)).map_err(storage)?;
            fs::write(to.join(name), text).map_err(storage)?;
            sums.insert(name.clone(), hex(&sum(&mut text.as_bytes()).map_err(storage)?));
        }
        let checks: Vec<_> = parcel
            .verdicts
            .values()
            .map(|one| {
                let about: Value = serde_json::from_str(&one.about).unwrap_or_default();
                let job = parcel.jobs.get(&one.job).map(|job| &job.id);
                json!({"id": one.id, "stage": one.stage, "verdict": one.verdict, "why": one.why, "claim": one.claim,
                    "not_checked": one.assumes, "about": about, "carried_out_by": job, "created_ms": one.created})
            })
            .collect();
        let record = json!({"format": "lemma-export-1", "of": id, "lemma": env!("CARGO_PKG_VERSION"), "artifacts": files,
            "jobs": jobs, "checks": checks, "removed_jobs": parcel.lost});
        let record = serde_json::to_string_pretty(&record).unwrap_or_default() + "\n";
        fs::write(to.join("record.json"), &record).map_err(storage)?;
        sums.insert("record.json".into(), hex(&sum(&mut record.as_bytes()).map_err(storage)?));
        let about = readme(archive, parcel, &states, id)?;
        fs::write(to.join("README.txt"), &about).map_err(storage)?;
        sums.insert("README.txt".into(), hex(&sum(&mut about.as_bytes()).map_err(storage)?));
        let sums: String = sums.iter().map(|(name, hash)| format!("{hash} *{name}\n")).collect();
        fs::write(to.join("SHA256SUMS"), sums).map_err(storage)?;
        Ok(states)
    }

    /// Whether this Lemma has what was added to this program.
    fn is_current_cpp(job: &Job) -> bool {
        job.kind == "cpp" && job.environment["own"].as_str() == Some(&own_cpp())
    }

    /// How to compile the public source code that these programs have used.
    fn public_sources(parcel: &Parcel) -> String {
        let words = |list: &Value| -> Vec<String> {
            list.as_array().into_iter().flatten().filter_map(|one| one.as_str().map(str::to_owned)).collect()
        };
        let (mut text, mut seen) = (String::new(), Vec::new());
        for one in parcel.jobs.values().filter_map(|job| job.environment["sources"].as_array()).flatten() {
            let (Some(name), Some(commit)) = (one["repository"].as_str(), one["commit"].as_str()) else { continue };
            if seen.contains(&one) {
                continue;
            }
            seen.push(one);
            if seen.len() == 1 {
                text += "\nThis is the public source code that they use, with a library for LIBRARIES of each that has more than headers. Carry\n\
                    it out in this folder and in this order.\n";
            }
            let _ =
                write!(text, "\n    git clone https://github.com/{name} {name}\n    git -C {name} checkout {commit}\n");
            let (files, told) = (words(&one["files"]), &one["compiled"]);
            // The first of these say how the compiler shall call a folder of this computer.
            let around = told["around"].as_str().unwrap_or_default().lines();
            let around: Vec<_> = around.filter(|line| !line.starts_with("\"-ffile-prefix-map=")).collect();
            let mut objects: Vec<String> = Vec::new();
            for (language, compiler) in [("c++", "g++"), ("c", "gcc")] {
                let mut start = vec![compiler.to_owned()];
                start.extend(words(&told[language]));
                start.extend(around.iter().map(|line| (*line).to_owned()));
                let start = start.join(" ");
                let mut together = String::new();
                for file in files.iter().filter(|file| file.ends_with(".c") == (language == "c")) {
                    let object = |name: &str| format!("{}.o", name.rsplit_once('.').map_or(name, |(name, _)| name));
                    let short = object(file.rsplit('/').next().unwrap_or(file));
                    if objects.iter().any(|one| one.eq_ignore_ascii_case(&short)) {
                        objects.push(object(&file.replace('/', "-")));
                        let _ = writeln!(text, "    {start} \"{name}/{file}\" -o \"{}\"", objects[objects.len() - 1]);
                    } else {
                        objects.push(short);
                        let _ = write!(together, " \"{name}/{file}\"");
                    }
                }
                if !together.is_empty() {
                    let _ = writeln!(text, "    {start}{together}");
                }
            }
            if !objects.is_empty() {
                let objects = objects.iter().map(|one| format!(" \"{one}\"")).collect::<String>();
                let _ = writeln!(text, "    ar qcs {}-{}.a{objects}", name.replace('/', "-"), seen.len());
            }
        }
        text
    }

    /// How somebody checks a proof who has Lean and not Lemma.
    fn proof_steps(archive: &Archive, job: &Job, count: usize) -> Result<String, Trouble> {
        let hash = job.program.as_deref().unwrap_or_default();
        let compile = |file: &str| format!("    lean --setup {file}.json -o {file}.olean {file}.lean.data\n");
        let write = |text: &str| format!("    leanexport Answer -- lemma_check > ../{text}.ndjson\n");
        let has_definitions = archive.program(hash).map_err(Trouble::new)?.contains(&format!("\"{DEFINITIONS}\""));
        let own = if has_definitions { compile("Main") } else { String::new() };
        let more =
            if count > 1 { "The other folders of this kind have others, and it is the same with each.\n" } else { "" };
        Ok(format!(
            "\nA proof in Lean can be checked again by anybody who has the same version of Lean and, if the proof imports any of it, of\n\
            Mathlib. record.json names both. In checkers/{LEAN_CHECK}-{short} the folder `statement` has what was to be proven, with\n\
            its definitions in a file of their own if there are any. `proof` has the source and the same statement with the theorem of\n\
            the source as its proof. {more}What stands in `statement` decides what is proven, so read that first. Lean runs what is in a\n\
            source while it reads it, and an editor for Lean does that as soon as it opens one. So these files end with .data, and all of\n\
            this belongs where it can do no harm.\n\n\
            Lean finds everything if LEAN_PATH names `.` and the folders of Mathlib and of what that needs. In a project that has\n\
            Mathlib, `lake env` says which. PowerShell can change what `>` writes, so use cmd or another shell:\n\n\
            \x20   cd checkers/{LEAN_CHECK}-{short}/statement\n{own}{answer}{asked}\
            \x20   cd ../proof\n{main}{answer}{given}\
            \x20   cd ..\n\
            \x20   nanoda_bin nanoda.json\n\
            \x20   con-ron --jobs=4 --compare statement.ndjson answer.ndjson\n\n\
            It is a proof if each of these ends with the exit code 0, nanoda_bin prints the theorem lemma_check and at last that it has\n\
            found no errors, and con-ron prints the line `con-ron: theorem lemma_check justified by the solution` and no other one with\n\
            that end. All of these programs come with Lean. That Lean itself accepts a source is no such check.\n",
            short = &hash[..12],
            answer = compile("Answer"),
            main = compile("Main"),
            asked = write("statement"),
            given = write("answer"),
        ))
    }

    fn readme(archive: &Archive, parcel: &Parcel, states: &States, id: &str) -> Result<String, Trouble> {
        let mut text = format!(
            "What Lemma has kept of a computation ({id})\n\n\
            artifacts\\   what programs have made and read\n\
            programs\\    these programs, as a model has written them\n\
            checkers\\    the text of Lemma's own checkers\n\
            record.json  where each of these comes from, with what it ran, and what was checked\n\
            SHA256SUMS   the hash of each file. `sha256sum -c SHA256SUMS` compares them, and so does this in PowerShell:\n\n\
            \x20   Get-Content SHA256SUMS | ForEach-Object {{ $hash, $name = $_ -split ' \\*', 2\n\
            \x20       if ((Get-FileHash $name).Hash -ne $hash) {{ \"$name is not what it was\" }} }}\n\n\
            Nothing in here runs by itself. The programs come from a language model, and nobody has read them for you. Treat them\n\
            and all other files as what they are, data of somebody else. An ending that Windows would act on has `.data` after it. What\n\
            Lemma itself has written, in checkers and lemma, is under the Apache License 2.0.\n"
        );
        let is_there = |one: &Artifact| states.get(&one.key) == Some(&"present");
        let missing: Vec<_> = parcel.artifacts.values().filter(|one| !is_there(one)).collect();
        if !missing.is_empty() {
            text += "\nMISSING, because somebody has removed or changed it:\n";
            for one in missing {
                let state = states.get(&one.key).copied().unwrap_or_default();
                let _ = writeln!(text, "    {} {} ({state}), SHA-256 {}", one.id, plain(&one.name), one.hash);
            }
        }
        if !parcel.lost.is_empty() {
            let lost = parcel.lost.iter().cloned().collect::<Vec<_>>().join(", ");
            let _ = writeln!(
                text,
                "\nSomebody has removed the records of {lost}. Programs in here came after these and can have used what\nthey left."
            );
        }
        let is_lean = |job: &Job| !job.environment["lean"].is_null();
        let programs: Vec<_> =
            parcel.jobs.values().filter(|job| adapter(&job.kind).is_none() && !is_lean(job)).collect();
        if !programs.is_empty() {
            text += "\nTo carry out a program again is more than a check, and it needs more. Read it before you do that, and run it where it\n\
                can do no harm. It gets the paths of the files that it reads, in the order of record.json, and then of those that it writes.\n";
        }
        let projects: Vec<_> = programs.iter().filter(|job| job.parameters["project"].is_object()).collect();
        if !projects.is_empty() {
            text += "Some of them were files of a folder, and worked in a copy of it. Put them and the files that `project` in record.json names to\n\
                where they were, start them in the folder above with its arguments, and make the folders for what they write:\n";
            for job in projects {
                let _ = writeln!(
                    text,
                    "    {}  {}",
                    job.id,
                    escape(job.parameters["project"]["file"].as_str().unwrap_or("?"))
                );
            }
        }
        if programs.iter().any(|job| job.kind == "python") {
            text += "For Python: `python -I programs/NAME.txt INPUT... OUTPUT...`, with the version and the packages that record.json names.\n\
                Python puts sets of words into another order every time, so a program that depends on that can print something else.\n";
        }
        if programs.iter().any(|job| job.kind == "cpp") {
            text += "For C++ and C: the files of a program are in programs/NAME. Lemma adds those in lemma to each. With start.cpp a program\n\
                writes its files byte by byte, and with numbers.cpp functions such as sin and pow are right for every number. With the\n\
                compiler that record.json names, and with the options from there, this makes the same program for most purposes:\n\n\
                \x20   g++ -std=c++20 -O2 -march=x86-64-v2 -c lemma/start.cpp lemma/checks.cpp lemma/numbers.cpp\n\
                \x20   g++ OPTIONS AROUND programs/NAME/*.cpp\n\
                \x20   g++ start.o checks.o OBJECTS numbers.o LIBRARIES -fopenmp -lquadmath -Wl,--stack,268435456 \
                -Wl,--allow-multiple-definition -o program.exe\n\n\
                OBJECTS are what the second line has made. They come before numbers.o, so that a function of the program counts and not\n\
                the one in numbers.cpp that has the same name. A checked program also needs `-include lemma/checked.h` in the second\n\
                line, and for C it is gcc. `around` in record.json has what the compiler was told about libraries and public source\n\
                code, and `link` what the linker was told. In these, `gcc` is the folder of the compiler, `own` has what comes from\n\
                `lemma`, and everything else has its own name.\n";
            text += &public_sources(parcel);
            if !parcel.jobs.values().filter(|job| job.kind == "cpp").all(is_current_cpp) {
                text += "Another version of Lemma has made some of these programs, with a start.cpp that is not in here. record.json says which.\n";
            }
        }
        if programs.iter().any(|job| job.kind == SOLVER) {
            text += "For a search by CaDiCaL: `cadical OPTIONS FORMULA proof.lrat` in an empty folder, with the options of record.json. FORMULA is\n\
                the file whose SHA-256 is `parameters.formula` in record.json, Lemma's own text of what was given. A comment in another\n\
                file can change what the solver does. What a solver says counts for nothing. Only what stands below as checked does.\n";
        }
        if programs.iter().any(|job| !after(job).is_empty()) {
            text += "Some of these programs came after others in the same folder and can have used what those had left there. record.json names\n\
                them as `after`. Run them first, one after the other, in one folder.\n";
        }
        if parcel.verdicts.is_empty() {
            text += "\nNone of this was checked by a checker of Lemma. That a program has run to its end says nothing about whether it is\n\
                right.\n";
        }
        let checks: Vec<_> =
            parcel.jobs.values().filter(|job| job.kind == LEAN_CHECK && job.program.is_some()).collect();
        let accepted =
            |job: &&&Job| parcel.verdicts.values().any(|one| one.verdict == "accepted" && one.job == job.key);
        if let Some(first) = checks.iter().find(accepted).or(checks.first()) {
            text += &proof_steps(archive, first, checks.len())?;
        }
        let of = |word: &'static str| parcel.verdicts.values().filter(move |one| one.verdict == word);
        if of("accepted").next().is_some() {
            text += "\nCHECKED, and nothing more than this. It is what Lemma has on record. It has not done it again for this export, and\n\
                anybody can:\n";
        }
        for verdict in of("accepted") {
            let _ = write!(text, "\n{}  {}\n", verdict.id, screen::flat(&verdict.claim));
            for open in &verdict.assumes {
                let _ = writeln!(text, "    Not checked: {}", screen::flat(open));
            }
            for line in proof_lines(archive, verdict, usize::MAX)? {
                let _ = writeln!(text, "{line}");
            }
            let about: Value = serde_json::from_str(&verdict.about).unwrap_or_default();
            let Some(checker) = about["checker"].as_str().and_then(adapter) else { continue };
            // The same bytes can have several names, and one of them can still be there.
            let file = |role: &str| {
                let hash = about[role].as_str()?;
                let one = parcel.artifacts.values().find(|one| one.hash == hash && is_there(one))?;
                Some(format!("artifacts/{}-{}", one.id, plain(&one.name)))
            };
            let [Some(one), Some(other)] = checker.roles.map(file) else {
                text += "    Nobody can check this again from here, because one of the two files is missing.\n";
                continue;
            };
            match about["script"].as_str().and_then(|hash| hash.get(..12)) {
                Some(hash) => {
                    let name = plain(checker.name);
                    let _ = writeln!(
                        text,
                        "    Again, with any Python 3.10 or later and without Lemma:\n        \
                            python -I checkers/{name}-{hash}.py {one} {other}\n    \
                            It accepts them only if it ends with the exit code 40 and its line says \"accepted\"."
                    );
                }
                None => {
                    // The last try is the one that was enough.
                    let tries = parcel.jobs.get(&verdict.job).map(|job| &job.printed["cake_lpr"]);
                    let last = tries.and_then(Value::as_array).and_then(|tries| tries.last()).unwrap_or(&Value::Null);
                    let _ = writeln!(
                        text,
                        "    Again, with cake_lpr, which is in the folder sat of Lemma and at https://github.com/tanyongkiam/cake_lpr:\n        \
                            cake_lpr --CML_HEAP_SIZE={} --CML_STACK_SIZE={} {one} {other}\n    \
                            It accepts them only if it prints exactly \"s VERIFIED UNSAT\". Its exit code says nothing.",
                        last["heap_mb"], last["stack_mb"]
                    );
                }
            }
        }
        if of("rejected").next().is_some() {
            text += "\nREJECTED. The checker has found that this is not so:\n";
        }
        for verdict in of("rejected") {
            let why = screen::flat(verdict.why.as_deref().unwrap_or("unknown"));
            let _ = write!(text, "\n{}  {}\n    Not so: {why}.\n", verdict.id, screen::flat(&verdict.claim));
        }
        if of("inconclusive").next().is_some() {
            text += "\nWITHOUT A RESULT. Nothing follows from these, in either direction:\n";
        }
        for verdict in of("inconclusive") {
            let why = undecided(verdict.why.as_deref().unwrap_or_default());
            let _ = write!(text, "\n{}  {}\n    {}\n", verdict.id, screen::flat(&verdict.claim), screen::flat(&why));
        }
        Ok(text)
    }

    /// Copies a file and says what its hash is, or nothing if it is not there.
    fn copy(from: &Path, to: &Path, halt: &Halt) -> Result<Option<String>, Trouble> {
        struct Both<'a>(File, File, &'a Halt, Option<io::Error>);
        impl Read for Both<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.2.is_over() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let count = self.0.read(buffer)?;
                if let Err(error) = self.1.write_all(&buffer[..count]) {
                    self.3 = Some(io::Error::from(error.kind()));
                    return Err(error);
                }
                Ok(count)
            }
        }
        let Ok(source) = File::open(from) else { return Ok(None) };
        let target = File::create_new(to).map_err(|_| Trouble::new("storage"))?;
        let mut both = Both(source, target, halt, None);
        let hash = sum(&mut both);
        halt.check()?;
        match (hash, both.3) {
            (Ok(hash), _) => both.1.sync_all().map(|()| Some(hex(&hash))).map_err(|_| Trouble::new("storage")),
            (Err(_), Some(_)) => Err(Trouble::new("storage")),
            (Err(_), None) => Ok(None),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_name_in_an_export_is_harmless_everywhere() {
            for (name, plain_name) in [
                ("graph.json", "graph.json"),
                ("..\\..\\x", "_.._x.data"),
                (".hidden", "hidden"),
                ("ein Bild: ∂.png", "ein_Bild___.png"),
                ("run.bat", "run.bat.data"),
                ("look.URL", "look.URL.data"),
                ("proof.LRAT", "proof.LRAT"),
                ("x.json.", "x.json"),
                ("a.", "a"),
                ("", ""),
            ] {
                assert_eq!(plain(name), plain_name);
            }
            assert_eq!(plain(&"x".repeat(300)).len(), 80);
            assert_eq!(plain(&format!("{}.txt.lnk", "x".repeat(76))), format!("{}.txt", "x".repeat(76)));
        }
    }
}
