//! Programs in Python.

use lemma_exec::place::remove;
use serde::Deserialize;
use serde_json::json;

use super::depot::storage;
use super::ended::{Bounds, End, Printed, clip};
use super::lab::{Bench, Record};
use super::local::{Compute, DISK, FILES, PRINTED, PROCESSES, Work};
use super::packages::{DOWNLOAD, Ready};
use super::project::Project;
use super::sandbox::{self, Limits, Raised, Ran, Task};
use super::{About, CODE_BYTES, Ceiling, Output, PYTHON, Requirement, Step, Trouble, Waiting, is_sound};
use crate::cancel::lock;
use crate::engine::Reply;

const UNREADABLE: &str = "Not run. This takes a program in `code`, not longer than 256 KiB, a number of `seconds` \
    and a list of `packages`.";
const NO_PACKAGES: &str = "Not run. `packages` takes at most 16 names of packages on PyPI, with versions if they matter: numpy, \
    scipy==1.18.1, sympy>=1.13,<2. Addresses, paths, extras in brackets and options are not possible.";
pub const NO_FILES: &str = "Not run. `outputs` takes at most 16 files with different names of letters, digits, dots, hyphens and \
    underscores, and from 1 to 8192 megabytes in all. `inputs` takes at most 16 IDs of kept files, such as \
    art-0123456789ab.";

/// A program as a model has asked for it.
pub struct Wanted {
    pub code: String,
    pub seconds: u64,
    /// So much may all of its processes have together, in bytes.
    memory: u64,
    pub packages: Vec<Requirement>,
    /// The same in the words of the model. Nothing if it cannot name any.
    named: Option<Vec<String>>,
    pub inputs: Vec<String>,
    pub outputs: Vec<Output>,
    /// It is a file of somebody's folder.
    pub project: Option<Project>,
}

impl Wanted {
    /// It never gets more than the ceiling, whatever the model has asked for.
    pub fn read(arguments: &str, ceiling: Ceiling) -> Result<Self, &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Said {
            code: String,
            seconds: u64,
            /// Older conversations have calls without it, and without the next two.
            packages: Option<Vec<String>>,
            #[serde(default)]
            inputs: Vec<String>,
            #[serde(default)]
            outputs: Vec<Output>,
        }
        let Said { code, seconds, packages: named, inputs, outputs } =
            serde_json::from_str(arguments).map_err(|_| UNREADABLE)?;
        if code.trim().is_empty() || code.len() > CODE_BYTES || seconds == 0 {
            return Err(UNREADABLE);
        }
        let packages = Requirement::read_all(named.as_deref().unwrap_or_default()).ok_or(NO_PACKAGES)?;
        if !is_sound(&inputs, &outputs) {
            return Err(NO_FILES);
        }
        let (seconds, memory) = (seconds.min(ceiling.seconds), ceiling.python_gb() << 30);
        Ok(Self { code, seconds, memory, packages, named, inputs, outputs, project: None })
    }

    pub fn of_file(
        code: String,
        seconds: u64,
        named: Vec<String>,
        outputs: Vec<Output>,
        ceiling: Ceiling,
        project: Project,
    ) -> Result<Self, String> {
        let packages = Requirement::read_all(&named).ok_or(NO_PACKAGES)?;
        let (seconds, memory) = (seconds.min(ceiling.seconds), ceiling.python_gb() << 30);
        let (named, project) = (Some(named), Some(project));
        Ok(Self { code, seconds, memory, packages, named, inputs: Vec::new(), outputs, project })
    }

    fn bounds(&self) -> Bounds {
        Bounds { seconds: self.seconds, memory: self.memory, leaves: !self.outputs.is_empty(), flushes: true }
    }

    fn limits(&self) -> Limits {
        let limits = Limits {
            wall_ms: self.seconds * 1_000,
            // A program with several threads can use more than one processor.
            cpu_ms: self.seconds * 2_000,
            memory: self.memory,
            processes: PROCESSES,
            output: PRINTED,
            disk: DISK,
            files: FILES,
        };
        self.project.as_ref().map_or(limits, |project| project.widened(limits))
    }

    /// What a model can do about an exception.
    fn hint(&self, raised: &Raised, stderr: &[u8]) -> &'static str {
        match &*raised.name {
            "ModuleNotFoundError" if raised.is_own => " This part of Python is not here, and PyPI has none of it.",
            // An older conversation can still have the tool as it was before there were any.
            "ModuleNotFoundError" if self.named.is_some() => " What comes from PyPI has to be named in `packages`.",
            // Their libraries come with them, so this is what is missing.
            "ImportError" if String::from_utf8_lossy(stderr).contains("DLL load failed") => {
                " A library that this needs cannot be loaded here, most likely because it wants the part of Windows that \
                    shows windows, and no program gets that. Go on without it."
            }
            _ => "",
        }
    }

    fn end(&self, ran: &Ran, is_withdrawn: impl FnOnce() -> bool) -> End {
        let mut end = End::of(ran, &self.bounds(), |raised| self.hint(raised, &ran.stderr), is_withdrawn);
        end.memory = (ran.peak_memory > 0).then_some(ran.peak_memory.min(self.memory));
        end
    }
}

/// The versions of what a program has asked for, and how many others came with that.
fn named(wanted: &[Requirement], ready: &Ready) -> String {
    let is_asked = |name: &str| wanted.iter().any(|one| one.name == name);
    let (asked, others): (Vec<_>, Vec<_>) = ready.wheels.iter().partition(|wheel| is_asked(&wheel.name));
    let asked = asked.iter().map(|wheel| format!("{} {}", wheel.name, wheel.version)).collect::<Vec<_>>().join(", ");
    match others.len() {
        0 => asked,
        count => format!("{asked} and {count} more"),
    }
}

impl Compute {
    /// Returns nothing if the program has not begun and somebody has to look at it again.
    pub(super) fn python(&self, work: &Work<'_>, wanted: &Wanted) -> Option<Reply> {
        let (run, halt, operation) = (work.run(), &work.halt, work.ask.operation);
        let served = |end, printed| Some(self.served(PYTHON.name, &wanted.code, end, printed));
        let before = |trouble: &Trouble| End::before(trouble, self.is_withdrawn(), work.control.cancel().tripped());
        let mut printed = Printed { file: wanted.project.as_ref().map(|one| one.main.clone()), ..Printed::default() };
        let ready = match wanted.packages.is_empty() {
            true => None,
            false => {
                let ready = match self.shelf.prepare(&wanted.packages, &work.leave, halt, &|step| self.tell(step)) {
                    Ok(ready) => ready,
                    Err(trouble) if trouble.code == "stopped" && work.is_put_off() => return None,
                    Err(trouble) if self.asks_again(work, &trouble) => return None,
                    Err(trouble) => {
                        self.heed(trouble.code);
                        return served(before(&trouble), printed);
                    }
                };
                // That can have taken minutes, and nothing of the program has run.
                self.begun();
                if self.is_withdrawn() {
                    return served(End::before(&Trouble::new("stopped"), true, false), printed);
                }
                if !work.is_wanted() {
                    return None;
                }
                printed.packages = Some((named(&wanted.packages, &ready), ready.got));
                Some(ready)
            }
        };
        let mut bench = Bench::default();
        if !wanted.inputs.is_empty() || !wanted.outputs.is_empty() {
            match self.lab.prepare(&wanted.inputs, &wanted.outputs, halt) {
                Ok(found) => bench = found,
                Err(trouble) if trouble.code == "stopped" && work.is_put_off() => return None,
                Err(trouble) => return served(before(&trouble), printed),
            }
        }
        self.tell(Step::Running("Python"));
        let done = self.at_place(&run, |place| {
            let limits = Limits { wall_ms: work.wall_ms(wanted.seconds), ..wanted.limits() };
            // If this Lemma knows that none has begun by now, there was nothing to lose.
            let seen = lock(&self.state).seen.replace((run.clone(), true));
            let was_idle = seen.is_some_and(|seen| seen == (run.clone(), false));
            printed.has_lost_files = place.is_new() && operation > 1 && !was_idle;
            let whence = self.whence(work);
            // It can read and import whatever these have left in this folder.
            let past = place.past(|| self.lab.earlier(whence.run.as_deref().unwrap_or_default(), "python"));
            let mut parameters = json!({"packages": wanted.named.as_deref().unwrap_or_default(), "after": past});
            if let Some(project) = &wanted.project {
                // It works in a folder of its own, and nothing from before is in there.
                (parameters["project"], parameters["after"]) = (project.told(), json!([]));
            }
            let record = Record {
                kind: "python",
                program: Some(&wanted.code),
                parameters,
                environment: json!({"packages": ready.as_ref().map(Ready::list).unwrap_or_default()}),
            };
            self.lab.begin(&mut bench, &whence, record, &limits)?;
            bench.record().into_iter().for_each(|id| place.remember(id));
            let mut room = None;
            if let Some(project) = &wanted.project {
                let folder = place.fresh(&format!("room{operation}")).map_err(storage)?;
                project.lay(&folder)?;
                room = Some((folder, project));
            }
            let task = Task {
                operation,
                code: &wanted.code,
                packages: ready.as_ref().map(|ready| &*ready.folders).unwrap_or_default(),
                inputs: bench.inputs(),
                exit: bench.exit(),
                outputs: bench.names().collect(),
                room: room.as_ref().map(|(folder, project)| (&**folder, &*project.main, &*project.arguments)),
                limits,
            };
            let ran = sandbox::run(&self.install, place, task, halt).map_err(storage);
            if let Some((folder, project)) = &room {
                project.collect(folder, bench.exit().map(|(exit, _)| exit));
                printed.others = project.others(folder);
                remove(folder);
            }
            ran
        });
        let ran = match done.unwrap_or_else(|| Err(Trouble::new("storage"))) {
            Ok(ran) => ran,
            Err(trouble) => return served(End::before(&trouble, false, false), printed),
        };
        let end = wanted.end(&ran, || self.is_withdrawn());
        ran.trouble().into_iter().for_each(|code| self.heed(code));
        printed.unrecorded = bench.unrecorded;
        let code = end.exception.clone().or_else(|| end.code.as_ref().map(ToString::to_string));
        let said = json!({"stdout": clip(&ran.stdout).0, "stderr": clip(&ran.stderr).0});
        (printed.kept, printed.missing) = self.lab.end(bench, &ran, end.outcome, code, said);
        printed.plots = self.plots(&printed.kept);
        self.count(work, &printed.kept);
        self.bring_home(work, wanted.project.as_ref(), &mut printed, &ran);
        served(end, Printed { is_short: ran.is_short(), stdout: ran.stdout, stderr: ran.stderr, ..printed })
    }

    /// What somebody has to know who decides about this program.
    pub(super) fn show_python(&self, about: About, wanted: Wanted) -> Waiting {
        let mut notes = Vec::new();
        if !wanted.packages.is_empty() {
            let names = wanted.packages.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            notes.push(match self.shelf.has(&wanted.packages) {
                true => format!(
                    "It uses {names} from PyPI, which is on this computer already. Lemma only downloads it again if somebody \
                        has changed it here."
                ),
                false => format!(
                    "It uses {names} from PyPI, and not all of that is on this computer. If you say yes, Lemma downloads what is \
                        missing from pypi.org first, at most {} MB. Packages run in the same isolation.",
                    DOWNLOAD >> 20
                ),
            });
        }
        let unfamiliar = self.shelf.unfamiliar(&wanted.packages);
        if !unfamiliar.is_empty() {
            notes.push(format!(
                "Few people use {}. Looking for that tells pypi.org the name, and the model has chosen it. Say yes only if the \
                    name gives away nothing private.",
                unfamiliar.join(", ")
            ));
        }
        notes.extend(match &wanted.project {
            Some(project) => project.notes(&wanted.outputs),
            None => self.files(&wanted.inputs, &wanted.outputs),
        });
        let has_inputs = !wanted.inputs.is_empty() || wanted.project.is_some();
        let Wanted { code, seconds, memory, .. } = wanted;
        Waiting {
            who: None,
            about,
            language: "Python",
            code,
            seconds,
            memory,
            has_inputs,
            is_own: false,
            notes,
            getting: super::Getting::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compute::ended::tests::ran;
    use crate::compute::sandbox::Status;

    /// Whoever has the tool as it was before there were any cannot name packages.
    #[test]
    fn a_model_only_hears_of_packages_if_it_can_name_some() {
        let wanted = |packages: Option<&str>| {
            let packages = packages.map(|packages| format!(r#","packages":{packages}"#)).unwrap_or_default();
            Wanted::read(&format!(r#"{{"code":"1","seconds":60{packages}}}"#), Ceiling::default()).unwrap()
        };
        let raised = Raised { name: "ModuleNotFoundError".into(), is_memory: false, is_own: false };
        let ran = Ran { exception: Some(raised), ..ran(Status::Exited, Some(1), None) };
        for (packages, is_told) in [(None, false), (Some("[]"), true)] {
            assert_eq!(wanted(packages).end(&ran, || false).about.contains("`packages`"), is_told);
        }
    }
}
