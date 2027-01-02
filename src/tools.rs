//! `lemma tools`: what is too large to come with Lemma, such as the C++ compiler or Lean, and the public libraries and source code
//! that programs have used, for whoever wants to see, prepare or remove any of it.

#[cfg(windows)]
use std::{path::Path, sync::Arc};

#[cfg(windows)]
use serde_json::{Value, json};

#[cfg(windows)]
use crate::compute::{
    Depot, Halt, Install, KeptTool, LARGEST_SOURCE, Leave, Libraries, Origin, Part, Requirement, Sources, State, Step,
    TOOLS, Trouble, day, lean_library as lean, size, unavailable,
};
use crate::connect::Services;
use crate::once::note;
#[cfg(windows)]
use crate::os;
#[cfg(windows)]
use crate::screen::escape;

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Show,
    /// So that it is here when somebody needs it, with or without a network.
    Add(Vec<String>),
    /// Everything if there is no name.
    Remove(Option<String>),
}

fn nothing() -> i32 {
    note("This Lemma came without the parts that run programs, so it has no tools for them.");
    2
}

#[cfg(not(windows))]
pub fn run(_: &Services, _: &Act) -> i32 {
    nothing()
}

#[cfg(windows)]
pub fn run(services: &Services, act: &Act) -> i32 {
    let Some(install) = &services.compute else { return nothing() };
    let all = All::at(install, &services.home);
    match act {
        Act::Show => all.show(install),
        Act::Add(names) => all.add(install, names),
        Act::Remove(name) => all.remove(install, name.as_deref()),
    }
}

/// Everything that can be here, whoever has chosen it.
#[cfg(windows)]
struct All {
    depot: Depot,
    libraries: Libraries,
    sources: Sources,
}

/// How something is to be got.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Care {
    /// Not more bytes than this.
    pub most: Option<u64>,
    /// Every file of what is there is read before, and what is damaged comes again.
    pub repair: bool,
}

/// What a thing is called on a page for people who do not care which version they have.
#[cfg(windows)]
fn plain(name: &str, title: &str) -> String {
    let title = if title.starts_with(name) { name } else { title };
    title.split([',', '(']).next().unwrap_or_default().trim_end().to_owned()
}

/// Everything that is here or could be, for a program that shows it in its own words. `is_plain` is for one that has no words of
/// its own.
#[cfg(windows)]
pub fn list(install: &Arc<Install>, home: &Path, is_plain: bool) -> Value {
    let all = All::at(install, home);
    let kept = all.kept().into_iter().map(|one| {
        let state = match one.state {
            State::Current => "ready",
            State::Old => "old",
            State::Damaged => "damaged",
            State::Unfinished => "unfinished",
        };
        let mut told = json!({"name": one.name, "title": one.title, "state": state, "bytes": one.bytes});
        if is_plain {
            (told["installed"], told["in_use"]) = ((one.state == State::Current).into(), one.is_used.into());
            if !one.version.is_empty() {
                told["version"] = one.version.into();
            }
        }
        told
    });
    let parts = TOOLS.iter().filter(|part| !all.depot.has(part)).map(|part| {
        let mut told = json!({"name": part.name, "title": part.title, "state": "absent", "downloads": part.download(),
            "from": part.from, "terms": part.terms, "comes_when_needed": true});
        if is_plain {
            (told["version"], told["unpacked"]) = (part.version.into(), part.unpacked.into());
        }
        told
    });
    let lean = lean::absent(&all.depot, install).into_iter().map(|one| {
        let mut told = json!({"name": one.name, "title": one.title, "state": "absent", "about": one.way,
            "comes_when_needed": false});
        if is_plain {
            (told["downloads"], told["from"], told["unpacked"]) =
                (one.download.into(), one.from.into(), one.unpacked.into());
        }
        told
    });
    let mut list: Vec<_> = kept.chain(parts).chain(lean).collect();
    for one in list.iter_mut().filter(|_| is_plain) {
        let words = |at: &str| one[at].as_str().unwrap_or_default();
        one["title"] = plain(words("name"), words("title")).into();
        if one["installed"].is_null() {
            (one["installed"], one["in_use"]) = (false.into(), false.into());
        }
    }
    list.into()
}

/// Gets these, with all that they need. Returns what there is to say about each, such as its terms.
#[cfg(windows)]
pub fn add(
    install: &Arc<Install>,
    home: &Path,
    names: &[String],
    care: Care,
    halt: &Halt,
    tell: &dyn Fn(Step),
) -> Result<Vec<String>, Trouble> {
    let wanted = Wanted::read(names).ok_or_else(|| Trouble::new("tool_unknown"))?;
    install.missing().map_or(Ok(()), |why| Err(Trouble::new(why)))?;
    let mut said = Vec::new();
    All::at(install, home)
        .get(install, &wanted, care, halt, tell, &mut |text| said.push(text.trim_end().to_owned()))?;
    Ok(said)
}

/// Returns whether it was there.
#[cfg(windows)]
pub fn remove(install: &Arc<Install>, home: &Path, name: &str) -> Result<bool, &'static str> {
    All::at(install, home).forget(Some(name))
}

#[cfg(windows)]
impl All {
    fn at(install: &Arc<Install>, home: &Path) -> Self {
        Self {
            depot: Depot::new(Arc::clone(install), home),
            libraries: Libraries::new(Arc::clone(install), home),
            sources: Sources::new(Arc::clone(install), home),
        }
    }

    fn show(&self, install: &Install) -> i32 {
        let (depot, kept) = (&self.depot, self.kept());
        let mut text = String::new();
        for one in &kept {
            let state = match one.state {
                State::Current => "",
                State::Old => ", of an earlier Lemma",
                State::Damaged => ", changed or damaged, so nothing uses it",
                State::Unfinished => " before. The next try uses or removes this",
            };
            // The name of a library is in its title already, and so is that of a repository.
            let has_name = one.title.starts_with(&one.name) || one.title.contains('/');
            let name = if has_name { String::new() } else { format!("{:<8} ", one.name) };
            text += &format!("{:>8}  {name}{}{state}\n", size(one.bytes), one.title);
        }
        if !kept.is_empty() {
            let all = kept.iter().map(|one| one.bytes).sum();
            text += &format!("{:>8}  in {}\n", size(all), depot.folder().display());
        }
        for part in TOOLS.iter().filter(|part| !depot.has(part)) {
            let (name, title, bytes) = (part.name, part.title, size(part.download()));
            text += &format!("Not here  {name:<8} {title}\n");
            text += &format!("          {:<8} Downloads {bytes} from {} when a program needs it\n", "", part.from);
        }
        let absent = lean::absent(depot, install);
        for one in &absent {
            text += &format!("Not here  {:<8} {}\n          {:<8} {}\n", one.name, one.title, "", one.way);
        }
        if !absent.is_empty() {
            text += "\nLean and Mathlib never come by themselves. A model can use them once they are here and `/lean on` says so.\n";
        }
        crate::cli::print(&text)
    }

    fn kept(&self) -> Vec<KeptTool> {
        [self.depot.kept(), self.libraries.kept(), self.sources.kept()].into_iter().flatten().collect()
    }

    fn add(&self, install: &Install, names: &[String]) -> i32 {
        let Some(wanted) = Wanted::read(names) else {
            let names = TOOLS.iter().map(|part| part.name).chain([lean::LEAN.name, lean::MATHLIB]);
            note(&format!(
                "This is no name of a tool or a library. Tools are {}. Libraries are gmp, eigen3>=3.4 and so on, source code at GitHub \
                is OWNER/NAME@TAG, and modules of Mathlib come after `{}`.",
                names.collect::<Vec<_>>().join(", "),
                lean::MATHLIB
            ));
            return 2;
        };
        if let Some(why) = install.missing() {
            note(unavailable(why).trim_start_matches("Not run. "));
            return 1;
        }
        let halt = Halt::default();
        let cancel = halt.cancel.clone();
        os::on_interrupt(Some(Box::new(move || cancel.trip())));
        let tell = |step: Step| match step {
            Step::Unpacking => note("Unpacking. This can take a minute, or a few of them for all of Mathlib."),
            Step::Checking => {
                note("Comparing what is here with what it was. For all of Mathlib this can take a minute.");
            }
            step => step.words().iter().for_each(|words| note(words)),
        };
        let mut code = 0;
        let care = Care::default();
        let done =
            self.get(install, &wanted, care, &halt, &tell, &mut |text| code = code.max(crate::cli::print(&text)));
        os::on_interrupt(None);
        match done {
            Ok(()) => code,
            Err(trouble) if trouble.code == "stopped" => {
                note(match self.kept().iter().any(|one| one.state == State::Unfinished) {
                    true => "Stopped. What has come by now stays for the next time. `lemma tools` shows it.",
                    false => "Stopped. Nothing of it stays here.",
                });
                130
            }
            Err(trouble) => {
                note(
                    format!("{} {}", unavailable(trouble.code).trim_start_matches("Not run. "), trouble.more)
                        .trim_end(),
                );
                1
            }
        }
    }

    /// One after the other. Whatever has come stays, also if the next one does not.
    fn get(
        &self,
        install: &Install,
        wanted: &Wanted,
        care: Care,
        halt: &Halt,
        tell: &dyn Fn(Step),
        say: &mut dyn FnMut(String),
    ) -> Result<(), Trouble> {
        let mut left = care.most;
        // What is not here may come as long as there is something left for it.
        let mut spend = |bytes: u64| match left.as_mut() {
            Some(left) if bytes > *left => {
                Err(Trouble::new("too_large").with(format!("It takes up to {bytes} bytes, and {left} are left.")))
            }
            Some(left) => {
                *left -= bytes;
                Ok(Leave::Most(*left))
            }
            None => Ok(Leave::Any),
        };
        let is_here = wanted.parts.iter().any(|part| self.depot.has(part)) || wanted.modules.is_some();
        if is_here {
            tell(Step::Checking);
        }
        for part in &wanted.parts {
            if care.repair {
                self.depot.sort_out(part.name, halt)?;
            }
            spend(if self.depot.has(part) { 0 } else { part.download() })?;
            match part.name == lean::LEAN.name {
                true => lean::add_lean(&self.depot, halt, tell)?,
                false => drop(self.depot.prepare(part, halt, tell)?),
            }
            say(format!("{} is ready.\n{}\n", part.title, part.terms));
        }
        if let Some(modules) = &wanted.modules {
            if care.repair {
                self.depot.sort_out(lean::MATHLIB, halt)?;
            }
            // Without an answer, whoever gets them says what is wrong.
            spend(lean::missing(&self.depot, install, modules).map_or(0, |size| size.download))?;
            say(lean::add(&self.depot, install, modules, halt, tell)? + "\n");
        }
        if !wanted.libraries.is_empty() {
            if care.repair {
                self.libraries.sort_out(halt)?;
            }
            let leave = spend(0)?;
            let ready = self.libraries.prepare(&wanted.libraries, &leave, halt, tell)?;
            spend(ready.got.1)?;
            let terms = ready
                .libraries
                .iter()
                .map(|one| format!("{} {}: {}\n", one.package.name, one.package.version, escape(&one.package.terms)));
            say(format!(
                "{} is ready, with all that it needs, as MSYS2 had it on {}. These come under these terms:\n{}",
                ready.names,
                day(ready.signed),
                terms.collect::<String>()
            ));
        }
        for origin in &wanted.origins {
            if care.repair {
                self.sources.sort_out(origin, halt)?;
            }
            // Nobody knows before how large it is.
            spend(if self.sources.has(origin) { 0 } else { LARGEST_SOURCE })?;
            let one = self.sources.get(origin, true, halt, tell)?;
            say(format!(
                "The source code of {} is ready. A program can compile it now.\n{}\n",
                one.title(),
                escape(&one.terms())
            ));
        }
        Ok(())
    }

    /// Returns whether any of it was there.
    fn forget(&self, name: Option<&str>) -> Result<bool, &'static str> {
        let mut was_there = false;
        for done in [self.depot.remove(name), self.sources.remove(name), self.libraries.remove(name)] {
            was_there |= done.map_err(|_| "tools_locked")?.ok_or("tools_busy")?;
        }
        Ok(was_there)
    }

    fn remove(&self, install: &Install, name: Option<&str>) -> i32 {
        let was_there = match self.forget(name) {
            Ok(was_there) => was_there,
            Err(code) => {
                note(match code {
                    "tools_busy" => "Another Lemma is using it or getting it, so it was not removed. Try again later.",
                    _ => "It could not be removed. Try again once no other program uses its files.",
                });
                return 1;
            }
        };
        if !was_there && name.is_some() {
            note("There is no such tool, library or source code here.");
            return 1;
        }
        self.show(install)
    }
}

/// What somebody has asked for, by where it comes from.
#[cfg(windows)]
#[derive(Default)]
struct Wanted {
    parts: Vec<&'static Part<'static>>,
    /// All of Mathlib if there are no names.
    modules: Option<Vec<String>>,
    libraries: Vec<Requirement>,
    origins: Vec<Origin>,
}

#[cfg(windows)]
impl Wanted {
    fn read(names: &[String]) -> Option<Self> {
        let mut wanted = Self::default();
        let mut libraries = Vec::new();
        for (at, name) in names.iter().enumerate() {
            let name = if name.eq_ignore_ascii_case("c++") { "cpp" } else { name };
            if name == lean::MATHLIB {
                wanted.modules = Some(names[at + 1..].to_vec());
                break;
            }
            if let Some(part) = TOOLS.iter().copied().chain([&lean::LEAN]).find(|part| part.name == name) {
                wanted.parts.push(part);
            } else if let Some(origin) = Origin::read(name) {
                wanted.origins.push(origin);
            } else if name.starts_with("Mathlib") {
                return None;
            } else {
                libraries.push(name.to_owned());
            }
        }
        if !libraries.is_empty() {
            wanted.libraries = Requirement::read_libraries(&libraries)?;
        }
        Some(wanted)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn every_name_goes_to_where_it_comes_from() {
        let read = |names: &[&str]| {
            let wanted = Wanted::read(&names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>())?;
            let parts: Vec<_> = wanted.parts.iter().map(|part| part.name).collect();
            let origins: Vec<_> = wanted.origins.iter().map(ToString::to_string).collect();
            Some((parts, wanted.modules, wanted.libraries.len(), origins))
        };
        let modules = |names: &[&str]| Some(names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>());
        assert_eq!(read(&["C++"]), Some((vec!["cpp"], None, 0, vec![])));
        assert_eq!(
            read(&["gmp", "lean", "eigen3>=3.4", "some/thing@v1", "mathlib", "Mathlib.Tactic.Ring", "gmp"]),
            Some((vec!["lean"], modules(&["Mathlib.Tactic.Ring", "gmp"]), 2, vec!["some/thing v1".into()]))
        );
        assert_eq!(read(&["mathlib"]), Some((vec![], modules(&[]), 0, vec![])));
        for names in [&["gmp", "../x"][..], &["Mathlib.Tactic.Ring"], &["some/thing"], &["some/thing@"]] {
            assert_eq!(read(names), None, "{names:?}");
        }
    }
}
