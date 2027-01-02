//! Work that a model asks for on this computer: whether that may happen, and who knows how.
//!
//! Each kind of work reads what the model has said into its own form (a [`Wish`]) and carries it out in its own file. Whether it
//! may happen is decided here and nowhere else, once when somebody asks and once more right before it begins.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use super::cpp;
use super::depot::Depot;
use super::ended::{End, LOST, Printed};
use super::evidence::{Archive, FLOOR, Verdict, Whence, Which};
use super::lab::{Adapter, Kept, Lab, adapter};
use super::lean;
use super::libraries::Libraries;
use super::packages::Shelf;
use super::plan::{Acquire, Kind, Leave, Missing, Plan, Size};
use super::project;
use super::python;
pub use super::sandbox::Install;
use super::sandbox::{self, Place};
use super::solver;
use super::sources::Sources;
use super::wanted::is_id;
use super::{
    About, Accepted, Allowed, CHECK_LEAN, CPP, Ceiling, Getting, Halt, KeptFile, Output, PYTHON, RUN_FILE, SOLVE,
    Shown, Step, Trouble, UNASKED, VERIFY, Waiting, is_own, size, unavailable, undecided,
};
use crate::cancel::lock;
use crate::engine::{Ask, Call, Checked, Control, Done, Item, Permit, Reply, Tool, Tools};
use crate::files::Desk;
use crate::plot;
use crate::turn::cites;
use crate::workspace::Permission;

/// What one program may use besides its time and its memory. Windows keeps the first one, the others are watched, see
/// `lemma_exec::Limits`.
pub const PROCESSES: u32 = 4;
pub const PRINTED: u64 = 4 << 20;
pub const DISK: u64 = 256 << 20;
pub const FILES: u64 = 2_000;

const READ_ONLY: &str = "Not run. The user does not allow computation here. Go on without it, and say what you could not \
    check.";
const UNFAMILIAR: &str = "Not run. One of these packages is none of the widely used ones, and looking for it would tell pypi.org \
    this name. Only the user can allow that, and nobody can be asked here. Use other packages, or say in your answer that \
    `lemma packages add NAME` gets it.";
const FOREIGN: &str = "Not run. Public source code that is not here yet is only downloaded and compiled if the user agrees, and nobody \
    can be asked here. Use `libraries` instead, or say in your answer that `lemma tools add OWNER/NAME@TAG` gets it.";
const MUCH: &str = "Not run. With this, programs could leave more than 1,024 MB for good, and only the user can allow that. \
    Nobody can be asked here. Keep less, or say in your answer what is missing.";
/// For those whose user allows less than that on the command line.
const NOT_KEPT: &str = "Not run. The user does not allow that anything is kept here. Leave `outputs` empty and print what matters, or \
    say in your answer what is missing.";
const TOO_MUCH: &str = "Not run. With this, programs could leave more than 1,024 MB for good, and the user does not allow that here. \
    Keep less, or say in your answer what is missing.";
const REJECTED: &str = "Not run. The user has seen this and has said no.";
const NOT_WANTED: &str = "Not run. It needs something that is not on this computer, and the user has said no to getting it. Use \
    what is here, or say in your answer what is missing. Nobody is asked for the same again.";
const NOBODY_TO_ASK: &str = "Not run. It needs something that is not on this computer. Only the user can allow that, and nobody can be \
    asked here. Use what is here, or say in your answer what is missing.";
pub(super) const WITHDRAWN: &str = "The user has taken back the permission.";
const NO_CHECK: &str = "Not run. This takes a `checker` and the IDs of two kept files, `problem` and `witness`.";
const NO_SOLVER: &str = "Not run. This Lemma has no solver for formulas.";
const NOT_GIVEN: &str = "Not run. One of these files is none of yours, and nobody has given it to you. Use what your own programs \
    have kept, or say in your answer what is missing.";

const NO_FOLDER: &str = "Not run. There is no folder here whose files could run.";
const NO_COPY: &str = "Lemma cannot keep files right now.";

/// What a model asks for, once it is read.
enum Wish {
    Python(python::Wanted),
    Cpp(cpp::Wanted),
    /// Lemma's own solver, and what it gets.
    Solve(solver::Wanted),
    Lean(lean::Wanted),
    /// One of Lemma's own checkers, and the IDs of the two files.
    Check(&'static Adapter, [String; 2]),
}

impl Wish {
    /// The same if the program can be a file of somebody's folder. Otherwise it says more about what is wrong.
    fn read_in(call: &Call, ceiling: Ceiling, desk: Option<&Desk>) -> Result<Self, Cow<'static, str>> {
        if call.name != RUN_FILE.name {
            return Self::read(call, ceiling).map_err(Cow::Borrowed);
        }
        match project::read(call, ceiling, desk.ok_or(NO_FOLDER)?)? {
            project::Wanted::Python(wanted) => Ok(Self::Python(wanted)),
            project::Wanted::Cpp(wanted) => Ok(Self::Cpp(wanted)),
        }
    }

    fn project(&self) -> Option<&project::Project> {
        match self {
            Self::Python(wanted) => wanted.project.as_ref(),
            Self::Cpp(wanted) => wanted.project.as_ref(),
            _ => None,
        }
    }

    /// Otherwise it says what is wrong with it. A program gets no more than the ceiling.
    fn read(call: &Call, ceiling: Ceiling) -> Result<Self, &'static str> {
        match &*call.name {
            name if name == PYTHON.name => python::Wanted::read(&call.arguments, ceiling).map(Self::Python),
            name if name == CPP.name => cpp::Wanted::read(&call.arguments, ceiling).map(Self::Cpp),
            name if name == SOLVE.name => solver::Wanted::read(&call.arguments).map(Self::Solve),
            name if name == CHECK_LEAN.name => lean::Wanted::read(&call.arguments).map(Self::Lean),
            _ => {
                let Check { checker, problem, witness } =
                    serde_json::from_str(&call.arguments).map_err(|_| NO_CHECK)?;
                Ok(Self::Check(adapter(&checker).ok_or(NO_CHECK)?, [problem, witness]))
            }
        }
    }

    /// Something that a model has written runs. Everything else is Lemma's own, and nobody has to look at it first.
    fn is_program(&self) -> bool {
        matches!(self, Self::Python(_) | Self::Cpp(_) | Self::Lean(_))
    }

    /// It only says something about what is there. Nothing depends on when that happens.
    fn is_check(&self) -> bool {
        matches!(self, Self::Check(..))
    }

    /// How much it may leave for good.
    fn leaves(&self) -> u64 {
        let outputs = match self {
            Self::Python(wanted) => &wanted.outputs,
            Self::Cpp(wanted) => &wanted.outputs,
            Self::Solve(wanted) => return wanted.leaves(),
            Self::Lean(_) | Self::Check(..) => return 0,
        };
        outputs.iter().map(Output::bytes).fold(0, u64::saturating_add)
    }

    /// The kept files that it reads.
    fn files(&self) -> Vec<&str> {
        let ids = match self {
            Self::Python(wanted) => &wanted.inputs,
            Self::Cpp(wanted) => &wanted.inputs,
            Self::Solve(wanted) => return wanted.file().into_iter().collect(),
            Self::Lean(_) => return Vec::new(),
            Self::Check(_, ids) => return ids.iter().map(String::as_str).collect(),
        };
        ids.iter().map(String::as_str).collect()
    }

    /// Nothing has to come from somewhere else or be compiled before it begins.
    fn is_ready(&self) -> bool {
        match self {
            Self::Python(wanted) => wanted.packages.is_empty(),
            Self::Cpp(_) | Self::Lean(_) => false,
            Self::Solve(_) | Self::Check(..) => true,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Check {
    checker: String,
    problem: String,
    witness: String,
}

impl About {
    fn of(ask: &Ask<'_>, wish: &Wish) -> Self {
        let run = ask.origin.as_ref().map(|origin| origin.run.clone()).unwrap_or_default();
        let files = wish.project().map(project::Project::key).unwrap_or_default();
        Self { run, call: ask.call.clone(), question: ask.question, revision: ask.revision, files }
    }
}

type Begins = Arc<dyn Fn(Step) + Send + Sync>;

/// What is being carried out.
#[derive(Clone)]
struct Running {
    halt: Halt,
    /// Everything that it needs is here, and it goes on to its end.
    has_begun: bool,
    /// A model has written it.
    is_program: bool,
    /// See [`Work::is_agreed`].
    is_agreed: bool,
}

/// What counts for everybody who works in this window.
pub(super) struct Common {
    permission: Permission,
    allowed: Allowed,
    ceiling: Ceiling,
    /// Somebody wants the model to have Lean.
    pub(super) lean: bool,
    /// Why nothing can run here. Nobody tries that again before Lemma starts anew.
    trouble: Option<&'static str>,
    /// How much programs have left for good since somebody was last asked about that, in bytes.
    unasked: u64,
    pub(super) last: Option<Shown>,
    /// What somebody has to decide about, at most one thing for each run.
    waiting: Vec<Waiting>,
    /// Each counts once, for exactly this.
    decisions: Vec<(About, bool)>,
    /// What somebody has agreed to get for a program, and that counts once as well.
    agreed: Vec<(About, Plan)>,
    /// What a program would really get, if that is more than somebody has agreed to, and what that was.
    beyond: Option<(About, Plan, Vec<String>)>,
    /// What somebody does not want to get for this question, whoever asks for it. See [`Plan::names`].
    unwanted: Vec<Vec<String>>,
    /// The question that somebody leads here.
    question: String,
    /// Everybody else who has a [`Compute`] of their own here.
    desks: Vec<Weak<Mutex<State>>>,
}

/// One thing runs at a time, whoever wants it.
#[derive(Default)]
struct Turn {
    is_taken: Mutex<bool>,
    is_free: Condvar,
    /// Where several processes of hosts take turns. Whoever dies leaves it free.
    shared: Option<PathBuf>,
}

pub struct Taken<'a>(&'a Turn, Option<File>);

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        drop(self.1.take());
        *lock(&self.0.is_taken) = false;
        self.0.is_free.notify_all();
    }
}

impl Turn {
    /// Waits for as long as somebody still wants this. `tell` hears if another process is what it waits for.
    fn take(&self, is_wanted: impl Fn() -> bool, tell: impl Fn()) -> Option<Taken<'_>> {
        const LOOK: Duration = Duration::from_millis(20);
        let mut is_taken = lock(&self.is_taken);
        while *is_taken {
            if !is_wanted() {
                return None;
            }
            is_taken = self.is_free.wait_timeout(is_taken, LOOK).unwrap_or_else(PoisonError::into_inner).0;
        }
        *is_taken = true;
        drop(is_taken);
        let mut taken = Taken(self, None);
        if let Some(path) = &self.shared {
            let _ = path.parent().map(std::fs::create_dir_all);
            // Without this file nobody takes turns, and everything else is as it should be.
            let Ok(file) = File::options().create(true).truncate(false).write(true).open(path) else {
                return Some(taken);
            };
            let mut is_told = false;
            while let Err(std::fs::TryLockError::WouldBlock) = file.try_lock() {
                if !is_wanted() {
                    return None;
                }
                if !std::mem::replace(&mut is_told, true) {
                    tell();
                }
                std::thread::sleep(LOOK);
            }
            taken.1 = Some(file);
        }
        Some(taken)
    }
}

/// What is so for one run and for nobody else.
#[derive(Default)]
pub(super) struct State {
    running: Option<Running>,
    /// Somebody has taken the permission back while a program was running.
    is_withdrawn: bool,
    /// What a question is called that is saved nowhere, for the records of what it has done.
    once: Option<String>,
    /// The question whose first program this Lemma has seen, and whether one of them has begun.
    pub(super) seen: Option<(String, bool)>,
    begins: Option<Begins>,
    /// What the last program that has not completed came to: how it ended, the error and what it printed.
    pub(super) last_end: Option<String>,
}

pub struct Compute {
    pub(super) install: Arc<Install>,
    pub(super) shelf: Arc<Shelf>,
    pub(super) depot: Arc<Depot>,
    pub(super) libraries: Arc<Libraries>,
    pub(super) sources: Arc<Sources>,
    pub(super) lab: Arc<Lab>,
    /// Everything that programs work with is below this.
    root: PathBuf,
    /// Somebody is there who can decide.
    is_attended: bool,
    pub(super) common: Arc<Mutex<Common>>,
    turn: Arc<Turn>,
    pub(super) state: Arc<Mutex<State>>,
    /// Where the programs of the current question work.
    place: Mutex<Option<Place>>,
    /// The kept files that somebody who helps may use besides those of its own runs. Missing for whoever leads.
    granted: Option<Vec<String>>,
    /// What people call somebody who helps.
    who: Option<&'static str>,
    /// The host draws figures from what programs leave for that, see [`plot`].
    draws: bool,
}

/// One call that is being carried out.
pub(super) struct Work<'a> {
    pub ask: &'a Ask<'a>,
    pub control: &'a Control,
    pub halt: Halt,
    /// One of Lemma's own checkers looks at something. What is so does not depend on what somebody adds to the question.
    pub is_check: bool,
    /// Somebody has seen exactly this and has said yes to it.
    pub is_agreed: bool,
    /// What may be got for it.
    pub leave: Leave,
    /// The folder whose files this is about.
    pub desk: Option<&'a Desk>,
}

impl Work<'_> {
    /// Whether nobody has paused, stopped or changed the question since the model was allowed to do this.
    pub fn is_wanted(&self) -> bool {
        let grant = self.control.grant();
        let is_outdated = grant.amended && !self.is_check;
        !self.control.cancel().tripped() && !is_outdated && grant.still_admits(self.control.now())
    }

    /// Somebody has paused or changed the question. What has not begun by then gets another look later.
    pub fn is_put_off(&self) -> bool {
        let grant = self.control.grant();
        !self.control.cancel().tripped() && (grant.paused || grant.amended && !self.is_check)
    }

    /// What is left of the time for the question. Nothing if there is no limit.
    pub fn left(&self) -> Option<Duration> {
        self.control.grant().deadline.map(|deadline| deadline.saturating_duration_since(self.control.now()))
    }

    /// How long something may take that could have so many seconds. Nobody gets more time than the question has.
    pub fn wall_ms(&self, seconds: u64) -> u64 {
        self.left().map_or(seconds * 1_000, |left| (seconds * 1_000).min(left.as_millis() as u64)).max(1)
    }

    /// The question that this belongs to.
    pub fn run(&self) -> String {
        self.ask.origin.as_ref().map_or_else(|| "once".into(), |origin| origin.run.clone())
    }
}

impl Compute {
    /// Starts and reads nothing yet.
    pub fn new(install: Arc<Install>, home: &Path, permission: Permission) -> Self {
        let common = Common {
            permission,
            allowed: Allowed::default(),
            ceiling: Ceiling::default(),
            lean: false,
            trouble: None,
            unasked: 0,
            last: None,
            waiting: Vec::new(),
            decisions: Vec::new(),
            agreed: Vec::new(),
            beyond: None,
            unwanted: Vec::new(),
            question: String::new(),
            desks: Vec::new(),
        };
        Self {
            shelf: Arc::new(Shelf::new(install.clone(), home)),
            depot: Arc::new(Depot::new(install.clone(), home)),
            libraries: Arc::new(Libraries::new(install.clone(), home)),
            sources: Arc::new(Sources::new(install.clone(), home)),
            lab: Arc::new(Lab::new(install.clone(), home)),
            install,
            root: home.join("compute"),
            is_attended: true,
            common: Arc::new(Mutex::new(common)),
            turn: Arc::default(),
            state: Arc::default(),
            place: Mutex::default(),
            granted: None,
            who: None,
            draws: false,
        }
    }

    /// For one host. It shares the tools with everybody here, and what its programs read, write and leave is in a place of its own.
    /// Nothing is allowed before somebody says so, see [`Compute::bind`].
    pub fn hosted(install: Arc<Install>, home: &Path, scope: &str) -> Self {
        let own = home.join(scope);
        let lab = Arc::new(Lab::at(install.clone(), home, &own, scope));
        let turn = Arc::new(Turn { shared: Some(home.join("compute").join("turn")), ..Turn::default() });
        Self { lab, turn, root: own.join("compute"), ..Self::new(install, home, Permission::ReadOnly) }
    }

    /// What counts for the question that begins or goes on now. Nothing that somebody has decided before does.
    pub fn bind(&self, permission: Permission, ceiling: Ceiling, lean: bool, allowed: Allowed) {
        let mut common = lock(&self.common);
        if common.allowed.acquire != allowed.acquire {
            // Somebody has thought about this again.
            common.unwanted.clear();
        }
        (common.permission, common.ceiling, common.lean, common.allowed) = (permission, ceiling, lean, allowed);
        common.forget();
    }

    /// The same while the question is being worked on. If that allows less in any way, what is running ends.
    pub fn rebind(&self, permission: Permission, ceiling: Ceiling, lean: bool, allowed: Allowed) {
        let is_less = {
            let common = lock(&self.common);
            let memory = |ceiling: &Ceiling| (ceiling.python_gb(), ceiling.cpp_gb());
            let is_lower = ceiling.seconds < common.ceiling.seconds
                || memory(&ceiling).0 < memory(&common.ceiling).0
                || memory(&ceiling).1 < memory(&common.ceiling).1;
            common.allowed.exceeds(&allowed) || common.lean && !lean || is_lower
        };
        let before = self.permission();
        self.bind(permission, ceiling, lean, allowed);
        if is_less {
            self.withdraw(|_| true);
        } else if permission > before {
            self.allow(permission);
        }
    }

    pub fn allowed(&self) -> Allowed {
        lock(&self.common).allowed.clone()
    }

    /// For somebody who helps whoever has this one. What is allowed here is allowed there at any moment and nothing more, and one
    /// thing runs at a time for both. It works in a folder of its own, and of what was kept it finds only these files.
    pub fn beside(&self, who: &'static str, granted: Vec<String>) -> Arc<Self> {
        let state = Arc::<Mutex<State>>::default();
        let desks = &mut lock(&self.common).desks;
        desks.retain(|desk| desk.strong_count() > 0);
        desks.push(Arc::downgrade(&state));
        Arc::new(Self {
            install: self.install.clone(),
            shelf: self.shelf.clone(),
            depot: self.depot.clone(),
            libraries: self.libraries.clone(),
            sources: self.sources.clone(),
            lab: self.lab.clone(),
            root: self.root.clone(),
            is_attended: self.is_attended,
            common: self.common.clone(),
            turn: self.turn.clone(),
            state,
            place: Mutex::default(),
            granted: Some(granted),
            who: Some(who),
            // Whoever helps shows nobody anything.
            draws: false,
        })
    }

    /// The state of everybody here, with this one first.
    fn desks(&self) -> Vec<Arc<Mutex<State>>> {
        let others = lock(&self.common).desks.iter().filter_map(Weak::upgrade).collect::<Vec<_>>();
        let others = others.into_iter().filter(|other| !Arc::ptr_eq(other, &self.state));
        [self.state.clone()].into_iter().chain(others).collect()
    }

    /// For a Lemma that cannot ask anybody.
    /// Whether it can solve formulas, and whether it has Lean.
    pub fn solves(&self) -> bool {
        self.has_solver()
    }

    pub fn proves(&self) -> bool {
        self.has_lean()
    }

    pub fn unattended(self) -> Self {
        Self { is_attended: false, ..self }
    }

    /// For a host that draws figures itself. Nobody else hears of them.
    pub fn drawing(self) -> Self {
        Self { draws: true, ..self }
    }

    /// Which of these files a host can draw, and what is wrong with the others.
    pub(super) fn plots(&self, kept: &[Kept]) -> Vec<serde_json::Value> {
        let names: Vec<&str> = kept.iter().map(|one| &*one.name).collect();
        let all = kept.iter().filter(|one| self.draws && one.name.ends_with(plot::ENDING));
        let look = |one: &Kept| {
            let (file, _) = self.lab.open(&one.id, &Halt::default()).map_err(|_| "It cannot be read.".to_owned())?;
            plot::check(std::io::BufReader::new(file), one.bytes, &names)
        };
        all.map(|one| match look(one) {
            Ok(()) => json!({"name": one.name, "id": one.id, "can_be_shown": true}),
            Err(why) => json!({"name": one.name, "can_be_shown": false, "why": why,
                "about": "The picture can be shown nevertheless."}),
        })
        .collect()
    }

    pub fn permission(&self) -> Permission {
        lock(&self.common).permission
    }

    /// From here on this is allowed. Whatever somebody has decided before does not count any more. This also ends what is running,
    /// unless it could begin just like that now or somebody has agreed to it.
    pub fn allow(&self, permission: Permission) {
        // Whoever begins something looks at this with their own state locked. So they see this, or are seen below.
        {
            let mut common = lock(&self.common);
            common.permission = permission;
            common.forget();
        }
        self.withdraw(|running| match permission {
            Permission::Auto => false,
            Permission::Ask => running.is_program && !running.is_agreed,
            Permission::ReadOnly => true,
        });
    }

    /// Ends what is running here if it may not any more. Only after what is allowed has changed: whoever begins looks at that with
    /// their own state locked.
    fn withdraw(&self, is_over: impl Fn(&Running) -> bool) {
        for desk in self.desks() {
            let mut state = lock(&desk);
            if let Some(running) = state.running.as_ref().filter(|running| is_over(running)) {
                running.halt.cancel.trip();
                state.is_withdrawn = true;
            }
        }
    }

    /// The most that one program can have.
    pub fn ceiling(&self) -> Ceiling {
        lock(&self.common).ceiling
    }

    /// Counts for every program that begins from here on. One that is running keeps what it has. Somebody who has agreed to a
    /// program has seen what it could have then, so they are asked again.
    pub fn set_ceiling(&self, ceiling: Ceiling) {
        let mut common = lock(&self.common);
        if common.ceiling != ceiling {
            common.ceiling = ceiling;
            common.forget();
        }
    }

    /// Whether this computer has more memory than that, in GiB. Nobody has to promise a program what is not there.
    pub fn has_memory(&self, gb: u64) -> bool {
        lemma_exec::memory().is_none_or(|all| all > gb << 30)
    }

    /// Whatever somebody has decided or was asked before does not count any more.
    pub fn forget(&self) {
        lock(&self.common).forget();
    }

    /// What is running may go on until then at most.
    pub fn shorten(&self, deadline: Option<Instant>) {
        let Some(deadline) = deadline else { return };
        for desk in self.desks() {
            lock(&desk).running.iter().for_each(|running| running.halt.stop_at(deadline));
        }
    }

    /// Why nothing can run here, whatever is allowed.
    pub fn trouble(&self) -> Option<&'static str> {
        let trouble = lock(&self.common).trouble;
        trouble.or_else(|| self.install.missing())
    }

    /// Whether this Lemma came with a solver for formulas.
    fn has_solver(&self) -> bool {
        self.install.sat.as_ref().is_some_and(|sat| sat.are_there())
    }

    /// Somebody else can have something running here. Only one thing runs at a time, whoever wants it.
    pub fn after_others(&self, halt: &Halt) -> Option<Taken<'_>> {
        self.turn.take(|| !halt.is_over(), || {})
    }

    /// Lets whoever changes what is allowed end this as well. Returns whether it may begin.
    pub(super) fn begins_alone(&self, halt: &Halt, is_program: bool) -> bool {
        let mut state = lock(&self.state);
        // Whoever changes this looks at what is running after that, so one of the two sees the other.
        let may = match self.permission() {
            Permission::Auto => true,
            Permission::Ask => !is_program,
            Permission::ReadOnly => false,
        };
        if may {
            state.running = Some(Running { halt: halt.clone(), has_begun: true, is_program, is_agreed: false });
            state.is_withdrawn = false;
        }
        may
    }

    pub(super) fn ends_alone(&self) {
        lock(&self.state).running = None;
    }

    /// Nothing else runs if this is a reason for that.
    pub(super) fn heed(&self, code: &'static str) {
        if lasts(code) {
            lock(&self.common).trouble = Some(code);
        }
    }

    /// The same if one of Lemma's own checkers could not be ended for certain.
    pub(super) fn heed_checker(&self, why: &str) {
        if why == "cleanup" {
            self.heed("cleanup");
        }
    }

    /// A program that somebody has to decide about. It is handed out once.
    pub fn take_waiting(&self) -> Option<Waiting> {
        let waiting = &mut lock(&self.common).waiting;
        (!waiting.is_empty()).then(|| waiting.remove(0))
    }

    /// Lets this very program run once, or not at all. The same for what it needs, if that is what somebody was asked about.
    pub fn decide(&self, waiting: Waiting, yes: bool) {
        let common = &mut *lock(&self.common);
        common.decisions.retain(|(about, _)| about.run != waiting.about.run);
        common.agreed.retain(|(about, _)| about.run != waiting.about.run);
        match waiting.getting {
            Getting::Asks(plan) if yes => common.agreed.push((waiting.about, plan)),
            Getting::Asks(plan) => {
                // Whoever does not want all of it is not asked for the beginning again.
                let before = common.beyond.take().filter(|(about, ..)| *about == waiting.about);
                common.unwanted.extend(before.map(|(.., names)| names).into_iter().chain([plan.names()]));
            }
            Getting::Agreed(plan) => {
                common.agreed.push((waiting.about.clone(), plan));
                common.decisions.push((waiting.about, yes));
            }
            Getting::Nothing => common.decisions.push((waiting.about, yes)),
        }
    }

    /// What a program needs and what is not here. Nothing if that is nobody's business.
    fn lacks(&self, about: &About, wish: &Wish) -> Option<Plan> {
        if !self.allowed().acquire.is_planned() {
            return None;
        }
        let beyond = lock(&self.common).beyond.clone().filter(|(one, ..)| one == about);
        beyond.map(|(_, plan, _)| plan).or_else(|| self.plan(wish, false))
    }

    /// The same, as far as that is known without asking anybody. `is_all` is for somebody who cannot use what is here.
    fn plan(&self, wish: &Wish, is_all: bool) -> Option<Plan> {
        let wanted = match wish {
            Wish::Python(wanted) => return self.shelf.plan(&wanted.packages, is_all),
            Wish::Cpp(wanted) => wanted,
            Wish::Solve(_) | Wish::Lean(_) | Wish::Check(..) => return None,
        };
        let mut all = match &*wanted.libraries() {
            [] if !is_all && self.depot.has(&cpp::COMPILER) => Vec::new(),
            [] => vec![Missing {
                kind: Kind::Compiler,
                name: "GCC".into(),
                version: Some(cpp::GCC.into()),
                from: cpp::COMPILER.from,
                is_familiar: true,
                download: Size::Exactly(cpp::COMPILER.download()),
                disk: Size::Exactly(cpp::COMPILER.unpacked),
            }],
            libraries => self.libraries.plan(libraries, is_all).map(|plan| plan.components).unwrap_or_default(),
        };
        let missing = wanted.sources.iter().filter(|one| is_all || !self.sources.has(one));
        all.extend(missing.map(|one| one.component()));
        (!all.is_empty()).then(|| Plan::new(all))
    }

    /// Whether somebody has to be asked about more than they have agreed to, or about something that was here and is not any more.
    /// Then nothing has been downloaded, and the program is as good as new.
    pub(super) fn asks_again(&self, work: &Work<'_>, trouble: &Trouble) -> bool {
        if !self.allowed().acquire.is_planned() {
            return false;
        }
        let Ok(wish) = self.read(work.ask, work.desk) else { return false };
        let plan = match trouble.code {
            "acquire_more" => trouble.plan.as_deref().cloned(),
            "acquire_denied" | "source_changed" => self.plan(&wish, true),
            _ => None,
        };
        let Some(plan) = plan else { return false };
        let before = match &work.leave {
            Leave::Plan(agreed) => agreed.names(),
            _ => plan.names(),
        };
        lock(&self.common).beyond = Some((About::of(work.ask, &wish), plan, before));
        true
    }

    /// Whoever helps works for the question of whoever leads. What somebody does not want counts for all of it and for no other one.
    pub fn follow(&self, run: &str) {
        let common = &mut *lock(&self.common);
        if common.question != run {
            (common.question, common.beyond) = (run.to_owned(), None);
            common.unwanted.clear();
        }
    }

    /// What may be got for this. Nobody gets anything that has nothing to do with it, and nobody is asked here.
    fn leave(&self, about: &About, lacks: Option<&Plan>) -> Option<Leave> {
        let (acquire, agreed, question) = {
            let common = lock(&self.common);
            let agreed = common.agreed.iter().find(|(one, _)| one == about).map(|(_, plan)| plan.clone());
            (common.allowed.acquire, agreed, common.question.clone())
        };
        match acquire {
            Acquire::No | Acquire::Yes => Some(Leave::Any),
            _ if agreed.is_some() => agreed.map(Leave::Plan),
            Acquire::Common if lacks.is_none_or(|plan| self.shelf.is_common(&question, plan)) => {
                Some(Leave::Common(question))
            }
            _ => None,
        }
    }

    /// Somebody pauses or changes the question. A program goes on to its end, but nobody has to wait for what one would only
    /// need. Returns whether one has begun, or nothing if there is none.
    pub fn make_way(&self) -> Option<bool> {
        let one = |desk: Arc<Mutex<State>>| {
            let state = lock(&desk);
            let running = state.running.as_ref()?;
            if !running.has_begun {
                running.halt.cancel.trip();
            }
            Some(running.has_begun)
        };
        self.desks().into_iter().filter_map(one).reduce(|has_begun, other| has_begun || other)
    }

    /// From here on it goes on to its end, whoever pauses the question.
    pub(super) fn begun(&self) {
        lock(&self.state).running.iter_mut().for_each(|running| running.has_begun = true);
    }

    pub(super) fn is_withdrawn(&self) -> bool {
        lock(&self.state).is_withdrawn
    }

    /// Says when something begins that takes time, and how far a download has come.
    pub fn on_begin(&self, begins: Option<Begins>) {
        lock(&self.state).begins = begins;
    }

    pub(super) fn tell(&self, step: Step) {
        let begins = lock(&self.state).begins.clone();
        if let Some(begins) = begins {
            begins(step);
        }
    }

    pub fn last(&self) -> Option<Shown> {
        lock(&self.common).last.clone()
    }

    /// Where in the saved conversations this belongs. A question that is saved nowhere still gets a name, so that somebody can
    /// see later which of its programs belong together.
    pub(super) fn whence(&self, work: &Work<'_>) -> Whence {
        let ask = work.ask;
        let (conversation, run) = match &ask.origin {
            Some(origin) => (Some(origin.conversation.clone()), Some(origin.run.clone())),
            None => {
                let once = &mut lock(&self.state).once;
                *once = once.take().or_else(|| crate::vault::opaque().ok());
                (None, once.clone())
            }
        };
        Whence { conversation, run, question: ask.question, revision: ask.revision, operation: ask.operation }
    }

    /// This much more is there for good now, unless somebody has agreed to exactly that.
    pub(super) fn count(&self, work: &Work<'_>, kept: &[Kept]) {
        if work.is_agreed {
            return;
        }
        let bytes: u64 = kept.iter().map(|one| one.bytes).sum();
        let unasked = &mut lock(&self.common).unasked;
        *unasked = unasked.saturating_add(bytes);
    }

    /// What a program reads of the kept files, and what it will add to them.
    pub(super) fn files(&self, inputs: &[String], outputs: &[Output]) -> Vec<String> {
        let mut notes = Vec::new();
        if !inputs.is_empty() {
            let inputs = self.lab.describe(inputs).join(", ");
            notes.push(format!("It reads what Lemma has kept: {inputs}. What it prints of that goes to the model."));
        }
        if !outputs.is_empty() {
            let names = outputs.iter().map(|one| format!("{} of up to {} MB", one.name, one.megabytes));
            let names = names.collect::<Vec<_>>().join(", ");
            notes.push(format!("Lemma keeps what it leaves for good, until you remove it: {names}."));
            notes.extend(self.unasked().filter(|_| self.permission() == Permission::Auto));
        }
        notes
    }

    /// What was left for good that nobody was asked about.
    pub(super) fn unasked(&self) -> Option<String> {
        let unasked = lock(&self.common).unasked;
        (unasked > 0).then(|| {
            format!(
                "Programs have left {} without a question before this. Lemma asks before that can become more than {} MB.",
                size(unasked),
                UNASKED >> 20
            )
        })
    }

    /// Removes the files of the question that is over, and what a Lemma has left that could not do this any more.
    pub fn clear(&self) {
        *lock(&self.place) = None;
        lock(&self.state).once = None;
        if self.granted.is_some() {
            // Nobody has to decide about something that is not wanted any more.
            lock(&self.common).waiting.retain(|one| one.who != self.who);
            return;
        }
        sandbox::sweep_all(&self.root);
        self.lab.sweep();
    }

    /// Lets this work in the folder of its question. Returns nothing if there is no place for that.
    pub(super) fn at_place<T>(&self, run: &str, work: impl FnOnce(&mut Place) -> T) -> Option<T> {
        let mut held = lock(&self.place);
        if held.as_ref().is_none_or(|place| !place.is_for(run)) {
            // What belongs to an earlier question goes first.
            *held = None;
            lock(&self.state).last_end = None;
            *held = Place::new(&self.root, run).ok();
        }
        held.as_mut().map(work)
    }

    pub fn kept_file(&self, id: &str) -> Option<KeptFile> {
        let found = is_id(id).then(|| self.lab.with(|archive| archive.find(id)).ok())???;
        // Nobody gives somebody else what they could not use themselves.
        let conversation = self.allowed().inputs.map(|(conversation, _)| conversation);
        let is_there = found.gone.is_none() && self.may_read(conversation.as_deref(), &[id]);
        is_there.then(|| KeptFile {
            name: found.name,
            hash: found.hash,
            bytes: found.bytes,
            is_brought: found.job.is_none(),
        })
    }

    /// The accepted checks of a conversation that somebody cites.
    pub fn checks_cited(&self, conversation: &str, text: &str) -> Vec<Accepted> {
        self.accepted(conversation, |one| cites(text, &one.id))
    }

    /// What programs have kept in a conversation, by ID and name, and what Lemma's own checkers have accepted there.
    pub fn made_in(&self, conversation: &str) -> (Vec<(String, String)>, Vec<Accepted>) {
        let kept = self.lab.with(|archive| archive.artifacts(Which::Conversation(conversation))).unwrap_or_default();
        let kept = kept.into_iter().filter(|one| one.gone.is_none()).map(|one| (one.id, one.name)).collect();
        (kept, self.accepted(conversation, |_| true))
    }

    fn accepted(&self, conversation: &str, is_wanted: impl Fn(&Verdict) -> bool) -> Vec<Accepted> {
        let all = self.lab.with(|archive| {
            let all = archive.verdicts(Which::Conversation(conversation))?;
            let one = |one: Verdict| {
                let files = archive.uses(one.job)?.into_iter().map(|(file, _)| file.id).collect();
                Ok(Accepted { id: one.id, claim: one.claim, assumes: one.assumes.join(" "), files })
            };
            all.into_iter().filter(|one| one.verdict == "accepted" && is_wanted(one)).map(one).collect()
        });
        all.unwrap_or_default()
    }

    /// The names that nobody but the user may say to somebody else.
    fn unfamiliar(&self, wish: &Wish) -> Vec<String> {
        match wish {
            Wish::Python(wanted) => self.shelf.unfamiliar(&wanted.packages),
            Wish::Cpp(wanted) => {
                wanted.sources.iter().filter(|one| !self.sources.has(one)).map(ToString::to_string).collect()
            }
            Wish::Solve(_) | Wish::Lean(_) | Wish::Check(..) => Vec::new(),
        }
    }

    /// Whether nothing may come from anywhere for this. What is missing was looked at before, and what was changed here shows later.
    fn is_kept_here(&self, wish: &Wish, leave: Option<&Leave>) -> bool {
        match self.allowed().acquire {
            Acquire::No => true,
            Acquire::Yes => false,
            // No library and no compiler comes by itself.
            _ => !matches!((leave, wish), (Some(Leave::Plan(_)), _) | (Some(Leave::Common(_)), Wish::Python(_))),
        }
    }

    /// Whether it needs something that is certainly not here.
    fn misses(&self, wish: &Wish) -> bool {
        match wish {
            Wish::Python(wanted) => !wanted.packages.is_empty() && !self.shelf.has(&wanted.packages),
            Wish::Cpp(wanted) => {
                let has_compiler = !wanted.libraries().is_empty() || self.depot.has(&cpp::COMPILER);
                !has_compiler || wanted.sources.iter().any(|one| !self.sources.has(one))
            }
            Wish::Solve(_) | Wish::Lean(_) | Wish::Check(..) => false,
        }
    }

    /// Whether these are its own files, or files that it was given. Whoever leads can use all that is kept.
    fn may_use(&self, ask: &Ask<'_>, files: &[&str]) -> bool {
        self.may_read(ask.origin.as_ref().map(|origin| &*origin.conversation), files)
    }

    fn may_read(&self, conversation: Option<&str>, files: &[&str]) -> bool {
        let lead = lock(&self.common).allowed.inputs.clone();
        let inputs = || lead.clone().map(|(_, inputs)| inputs);
        let Some(granted) = self.granted.clone().or_else(inputs) else { return true };
        let is_of = |id: &str, conversation: Option<&str>| {
            let maker = |archive: &mut Archive| match archive.find(id)?.and_then(|one| one.job) {
                Some(job) => archive.job(job).map(|job| job.conversation),
                None => Ok(None),
            };
            conversation.is_some() && self.lab.with(maker).is_ok_and(|maker| maker.as_deref() == conversation)
        };
        // Whoever leads can have been told since that they may not use something. Then nobody uses it for them.
        let is_left = |id: &str| match &lead {
            Some((lead, inputs)) => inputs.iter().any(|one| one == id) || is_of(id, Some(lead)),
            None => true,
        };
        files.iter().all(|id| is_of(id, conversation) || granted.iter().any(|one| one == id) && is_left(id))
    }

    /// What a host allows at most holds for Lemma's own programs as well.
    fn read(&self, ask: &Ask<'_>, desk: Option<&Desk>) -> Result<Wish, Cow<'static, str>> {
        let (ceiling, is_hosted) = (self.ceiling(), self.allowed().inputs.is_some());
        Wish::read_in(ask.call, ceiling, desk).map(|wish| match wish {
            Wish::Solve(wanted) if is_hosted => Wish::Solve(wanted.within(ceiling)),
            Wish::Lean(wanted) if is_hosted => Wish::Lean(wanted.within(ceiling)),
            wish => wish,
        })
    }

    fn permits(&self, ask: &Ask<'_>, desk: Option<&Desk>) -> Permit {
        // Whoever helps has a run of its own. Whoever has it begin says which question that is for.
        if self.granted.is_none() {
            self.follow(ask.origin.as_ref().map(|origin| &*origin.run).unwrap_or_default());
        }
        let (permission, lean, trouble, unasked, allowed) = {
            let common = lock(&self.common);
            (common.permission, common.lean, common.trouble, common.unasked, common.allowed.clone())
        };
        if permission == Permission::ReadOnly {
            return Permit::Refuse(READ_ONLY);
        }
        if let Some(code) = trouble.or_else(|| self.install.missing()) {
            return Permit::Refuse(unavailable(code));
        }
        let wish = match self.read(ask, desk) {
            Ok(wish) => wish,
            Err(Cow::Borrowed(why)) => return Permit::Refuse(why),
            // Nothing will run, and only whoever carries it out can say all of this.
            Err(Cow::Owned(_)) => return Permit::Allow,
        };
        if !self.may_use(ask, &wish.files()) {
            return Permit::Refuse(NOT_GIVEN);
        }
        if matches!(wish, Wish::Solve(_)) && !self.has_solver() {
            return Permit::Refuse(NO_SOLVER);
        }
        if matches!(wish, Wish::Lean(_)) && !(lean && self.has_lean()) {
            return Permit::Refuse(lean::OFF);
        }
        let is_much = wish.leaves() > 0 && unasked.saturating_add(wish.leaves()) > UNASKED;
        match &wish {
            // The statement and the proof stay as well.
            _ if !allowed.keep && (wish.leaves() > 0 || matches!(wish, Wish::Lean(_))) => {
                return Permit::Refuse(NOT_KEPT);
            }
            _ if !allowed.keep_large && is_much => return Permit::Refuse(TOO_MUCH),
            // Nobody has to decide about what could not begin. Whatever else is missing shows once it is looked for.
            _ if allowed.acquire == Acquire::No && self.misses(&wish) => {
                return Permit::Refuse(unavailable("acquire_denied"));
            }
            _ => {}
        }
        let about = About::of(ask, &wish);
        if let Some(plan) = self.lacks(&about, &wish)
            && self.leave(&about, Some(&plan)).is_none()
        {
            return match () {
                () if lock(&self.common).unwanted.contains(&plan.names()) => Permit::Refuse(NOT_WANTED),
                () if !self.is_attended => Permit::Refuse(NOBODY_TO_ASK),
                () => Permit::Wait,
            };
        }
        let is_free = permission == Permission::Auto || !wish.is_program();
        // Somebody has seen all names before by now if they decide about each.
        if is_free && !is_much && (allowed.acquire != Acquire::Yes || self.unfamiliar(&wish).is_empty()) {
            return Permit::Allow;
        }
        let decision = lock(&self.common).decisions.iter().find(|(one, _)| *one == about).map(|(_, yes)| *yes);
        match decision {
            Some(true) => Permit::Allow,
            Some(false) => Permit::Refuse(REJECTED),
            _ if !self.is_attended && is_much => Permit::Refuse(MUCH),
            _ if !self.is_attended => Permit::Refuse(if matches!(wish, Wish::Cpp(_)) { FOREIGN } else { UNFAMILIAR }),
            _ => Permit::Wait,
        }
    }

    /// Lets one of Lemma's own checkers look at kept files. Returns nothing if somebody has put that off.
    fn verify(&self, work: &Work<'_>, adapter: &Adapter, ids: &[String; 2]) -> Option<Done> {
        self.tell(Step::Checking);
        let nothing = |outcome: &str, code: &str, about: String| {
            let event = json!({"event": "tool", "tool": VERIFY.name, "outcome": outcome, "why": code}).to_string();
            let output = json!({"status": outcome, "why": code, "about": about}).to_string();
            Done::Served(Reply { event, output, failed: true, is_work: false, is_known: false, picture: None })
        };
        match self.lab.check(adapter, ids, &self.whence(work), false, &work.halt) {
            Err(trouble) if trouble.code == "stopped" && work.is_put_off() => None,
            Ok((verdict, _)) if verdict.why.as_deref() == Some("cancelled") && self.is_withdrawn() => {
                Some(nothing("inconclusive", "permission_withdrawn", format!("{WITHDRAWN} Nothing follows from this.")))
            }
            Err(trouble) => {
                self.heed(trouble.code);
                let about = format!("{} {}", unavailable(trouble.code), trouble.more).trim_end().to_owned();
                Some(nothing("unavailable", trouble.code, about))
            }
            Ok((verdict, _)) if verdict.verdict == "inconclusive" => {
                let why = verdict.why.unwrap_or_default();
                self.heed_checker(&why);
                Some(nothing(
                    "inconclusive",
                    &why,
                    format!("{} Nothing follows from this, in either direction.", undecided(&why)),
                ))
            }
            Ok((verdict, is_new)) => {
                let accepted = verdict.verdict == "accepted";
                let why = verdict.why.unwrap_or_default();
                let output = match accepted {
                    true => json!({"status": "accepted", "evidence": verdict.id, "claim": verdict.claim,
                        "not_checked": verdict.assumes, "about": "Cite this evidence only for this claim."}),
                    false => json!({"status": "rejected", "claim": verdict.claim, "why": why}),
                };
                let summary = if accepted { verdict.claim } else { format!("{} Not so: {why}.", verdict.claim) };
                let (evidence, output) = (accepted.then_some(verdict.id), output.to_string());
                let (failed, is_known) = (false, !is_new);
                Some(Done::Checked(None, Checked { accepted, evidence, summary, output, failed, is_known }))
            }
        }
    }

    pub(super) fn carry(&self, ask: &Ask<'_>, control: &Control, desk: Option<&Desk>) -> Done {
        let mut wish = match self.read(ask, desk) {
            Ok(wish) => wish,
            Err(Cow::Owned(about)) => {
                let event =
                    json!({"event": "tool", "tool": RUN_FILE.name, "outcome": "unavailable", "why": "file_unfit"})
                        .to_string();
                let output = json!({"status": "unavailable", "about": about}).to_string();
                return Done::Served(Reply {
                    event,
                    output,
                    failed: true,
                    is_work: false,
                    is_known: false,
                    picture: None,
                });
            }
            Err(Cow::Borrowed(_)) => return Done::Never,
        };
        let (halt, leave) = (Halt::default().kept_here(true), Leave::Any);
        let mut work = Work { ask, control, halt, is_check: wish.is_check(), is_agreed: false, leave, desk };
        let Some(_turn) = self.turn.take(|| work.is_wanted(), || self.tell(Step::Waiting)) else {
            return Done::Never;
        };
        {
            // Whoever changes what is allowed comes before this, or finds something to stop.
            let mut state = lock(&self.state);
            // That can have taken long. If somebody changes the ceiling after this, whatever they have agreed to is gone.
            match self.read(ask, desk) {
                Ok(now) => wish = now,
                Err(_) => return Done::Never,
            }
            // The same for whoever has changed something about the question.
            if !work.is_wanted() || self.permits(ask, desk) != Permit::Allow {
                return Done::Never;
            }
            let about = About::of(ask, &wish);
            // And for whoever does not want anything to be downloaded any more.
            let leave = self.leave(&about, self.lacks(&about, &wish).as_ref());
            work.halt = work.halt.clone().kept_here(self.is_kept_here(&wish, leave.as_ref()));
            work.leave = leave.unwrap_or(Leave::Any);
            if !wish.is_check() {
                let mut common = lock(&self.common);
                common.agreed.retain(|(one, _)| one.run != about.run);
                common.beyond = None;
                let decision = common.decisions.iter().position(|(one, _)| one.run == about.run);
                work.is_agreed = decision.map(|at| common.decisions.remove(at)) == Some((about, true));
                if work.is_agreed {
                    // Somebody has just seen how much there will be.
                    common.unasked = 0;
                }
                if ask.operation == 1 {
                    // Whatever comes next about this question, there was nothing before it.
                    state.seen = Some((work.run(), false));
                }
            }
            let (halt, has_begun, is_program) = (work.halt.clone(), wish.is_ready(), wish.is_program());
            state.running = Some(Running { halt, has_begun, is_program, is_agreed: work.is_agreed });
            state.is_withdrawn = false;
        }
        if let Some(end) = work.left().and_then(|left| Instant::now().checked_add(left)) {
            work.halt.stop_at(end);
        }
        let halt = work.halt.clone();
        let _wake = control.cancel().on_trip(move || halt.cancel.trip());
        // Nothing comes back if it has not begun and somebody has to look at it again.
        let done = match &wish {
            Wish::Python(wanted) => self.python(&work, wanted).map(Done::Served),
            Wish::Cpp(wanted) => self.cpp(&work, wanted).map(Done::Served),
            Wish::Solve(wanted) => self.solve(&work, wanted),
            Wish::Lean(wanted) => self.lean(&work, wanted),
            Wish::Check(adapter, ids) => self.verify(&work, adapter, ids),
        };
        lock(&self.state).running = None;
        done.unwrap_or(Done::Never)
    }

    /// Whether anything can run here right now.
    pub fn runs(&self) -> bool {
        self.permission() != Permission::ReadOnly && self.trouble().is_none()
    }

    /// Keeps a copy of a file of the user. Returns its ID, its hash and its size.
    pub fn keep_file(&self, path: &Path, name: &str, control: &Control) -> Result<(String, String, u64), String> {
        let halt = Halt::with(control.cancel());
        let kept = self.lab.with(|archive| archive.add(path, name, FLOOR, &halt));
        kept.map(|one| (one.id, one.hash, one.bytes)).map_err(|code| match code {
            "file_unfit" => "It is no ordinary file, or too large.".into(),
            "file_changed" | "file_unreadable" => "The file could not be read, or somebody is writing to it.".into(),
            "stopped" => "It was stopped.".into(),
            _ => NO_COPY.into(),
        })
    }

    pub fn open_kept(&self, id: &str, control: &Control) -> Result<File, String> {
        if !is_id(id) {
            return Err("`artifact` is the ID of a kept file, such as art-0123456789ab.".into());
        }
        let halt = Halt::with(control.cancel());
        self.lab.open(id, &halt).map(|(file, _)| file).map_err(|trouble| match trouble.more.is_empty() {
            true => NO_COPY.into(),
            false => trouble.more,
        })
    }

    pub fn permit_file(&self, ask: &Ask<'_>, desk: &Desk) -> Permit {
        self.permits(ask, Some(desk))
    }

    pub fn carry_file(&self, ask: &Ask<'_>, control: &Control, desk: &Desk) -> Done {
        self.carry(ask, control, Some(desk))
    }

    pub fn settle_file(&self, ask: &Ask<'_>, _: &Control, _: &Desk) -> Done {
        let kept = ask.origin.as_ref().map(|origin| self.lab.lose(&origin.run, ask.operation)).unwrap_or_default();
        let about = match kept.is_empty() {
            true => LOST.to_owned(),
            false => {
                format!("{LOST} What is in `kept` is there. find_files shows whether it has come into the folder.")
            }
        };
        let path = serde_json::from_str::<serde_json::Value>(&ask.call.arguments).ok();
        let path = path.and_then(|all| Some(all["path"].as_str()?.to_owned())).unwrap_or_default();
        let tool = if path.ends_with(".py") { PYTHON.name } else { CPP.name };
        let printed = Printed { kept, file: Some(path), ..Printed::default() };
        Done::Served(self.served(tool, "", End::new("lost", about, Duration::ZERO), printed))
    }

    pub fn ask_file(&self, ask: &Ask<'_>, desk: &Desk) -> Option<String> {
        self.ask_about(ask, Some(desk))
    }

    /// Lets what a program has left come into the folder, as it was kept.
    pub(super) fn bring_home(
        &self,
        work: &Work<'_>,
        project: Option<&project::Project>,
        printed: &mut Printed,
        ran: &sandbox::Ran,
    ) {
        let (Some(project), Some(desk)) = (project, work.desk) else { return };
        if ran.status != sandbox::Status::Refused {
            desk.shown(&project.sources);
        }
        for one in std::mem::take(&mut printed.kept) {
            let file = self.lab.open(&one.id, &work.halt).map(|(file, _)| file);
            let file = file.map_err(|_| std::io::ErrorKind::Other.into());
            printed.placed.push(desk.place(
                work.ask,
                project.path_of(&one.name),
                (&one.id, &one.hash, one.bytes),
                file,
                &|hash| self.lab.has_made(hash),
            ));
        }
        for (name, _) in &mut printed.missing {
            project.path_of(name).clone_into(name);
        }
    }

    fn ask_about(&self, ask: &Ask<'_>, desk: Option<&Desk>) -> Option<String> {
        let wish = self.read(ask, desk).ok()?;
        let about = About::of(ask, &wish);
        let lacks = self.lacks(&about, &wish);
        let getting = match (self.leave(&about, lacks.as_ref()), lacks) {
            (None, Some(plan)) => Getting::Asks(plan),
            (Some(Leave::Plan(plan)), _) => Getting::Agreed(plan),
            _ => Getting::Nothing,
        };
        let waiting = match wish {
            Wish::Python(wanted) => self.show_python(about, wanted),
            Wish::Cpp(wanted) => self.show_cpp(about, &wanted),
            Wish::Solve(wanted) => self.show_solver(about, &wanted),
            Wish::Lean(wanted) => self.show_lean(about, &wanted),
            Wish::Check(..) => return None,
        };
        let all = &mut lock(&self.common).waiting;
        all.retain(|one| one.about.run != waiting.about.run);
        all.push(Waiting { who: self.who, getting, ..waiting });
        None
    }
}

impl Common {
    /// Whatever somebody has decided or was asked before does not count any more.
    fn forget(&mut self) {
        (self.waiting, self.decisions, self.agreed) = (Vec::new(), Vec::new(), Vec::new());
    }
}

/// Whether nothing else can run either, for this reason.
pub fn lasts(why: &str) -> bool {
    matches!(
        why,
        "elevated"
            | "helper_missing"
            | "helper_modified"
            | "helper_incompatible"
            | "runtime_missing"
            | "runtime_modified"
            | "sandbox_unavailable"
            | "isolation_unavailable"
            | "policy_unsupported"
            | "cleanup"
    )
}

impl Tools for Compute {
    fn tools(&self) -> Vec<Tool> {
        let is_offered = self.permission() != Permission::ReadOnly && self.trouble().is_none();
        let solver = Some(SOLVE).filter(|_| self.has_solver());
        let lean = Some(CHECK_LEAN).filter(|_| self.wants_lean() && self.has_lean());
        let all = [Some(PYTHON), Some(CPP), Some(VERIFY), solver, lean];
        if is_offered { all.into_iter().flatten().collect() } else { Vec::new() }
    }

    fn permit(&self, ask: &Ask<'_>) -> Permit {
        self.permits(ask, None)
    }

    fn ceiling(&self) -> Option<Ceiling> {
        Some(self.ceiling())
    }

    fn standing(&self, items: &[Item]) -> Option<String> {
        let is_known = || items.iter().any(|item| matches!(item, Item::Guidance(said) if said == plot::NOTE));
        let can_keep = self.permission() != Permission::ReadOnly && self.trouble().is_none() && self.allowed().keep;
        (self.draws && can_keep && !is_known()).then(|| plot::NOTE.to_owned())
    }

    fn knows(&self, name: &str) -> bool {
        is_own(name)
    }

    /// A program or a solver takes the user's time and leaves files behind, and nobody knows whether it does the same twice. A
    /// checker does, and what it has said is there if it is asked again.
    fn has_effects(&self, name: &str) -> bool {
        name != VERIFY.name
    }

    fn carry_out(&self, ask: &Ask<'_>, control: &Control) -> Done {
        self.carry(ask, control, None)
    }

    /// Whatever was running then has ended with Lemma. Whoever looks for its result finds none, and nothing runs again.
    fn settle(&self, ask: &Ask<'_>, _: &Control) -> Done {
        let kept = ask.origin.as_ref().map(|origin| self.lab.lose(&origin.run, ask.operation)).unwrap_or_default();
        let (tool, code) = match Wish::read(ask.call, self.ceiling()) {
            Ok(Wish::Python(wanted)) => (PYTHON.name, wanted.code),
            Ok(Wish::Cpp(wanted)) => (CPP.name, wanted.code()),
            _ if ask.call.name == SOLVE.name => return Self::lost_solver(kept),
            Ok(Wish::Lean(wanted)) => (CHECK_LEAN.name, wanted.code()),
            _ => (PYTHON.name, String::new()),
        };
        let about = if kept.is_empty() { LOST.to_owned() } else { format!("{LOST} What is in `kept` is there.") };
        Done::Served(self.served(
            tool,
            &code,
            End::new("lost", about, Duration::ZERO),
            Printed { kept, ..Printed::default() },
        ))
    }

    fn ask(&self, ask: &Ask<'_>, _: &VecDeque<Call>) -> Option<String> {
        self.ask_about(ask, None)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use lemma_exec::supervise::Helper;

    use super::*;
    use crate::engine::{Limits, Origin};
    use crate::turn::Grant;

    /// Between the moment in which the model is allowed to do something and the one in which it begins, somebody can still
    /// change their mind.
    #[test]
    fn nothing_begins_once_somebody_has_paused_stopped_or_changed_the_question() {
        let home = std::env::temp_dir().join(format!("lemma-compute-{}", std::process::id()));
        let (helper, runtime) = (home.join("helper.exe"), home.join("python"));
        fs::create_dir_all(&runtime).unwrap();
        fs::write(&helper, "").unwrap();
        fs::write(runtime.join("runtime.txt"), "").unwrap();
        let install = Install::new(Helper { path: helper, hash: [0; 32] }, runtime, [0; 32]);
        let compute = Compute::new(Arc::new(install), &home, Permission::Auto);
        let arguments = json!({"code": "print(1)", "seconds": 60}).to_string();
        let call = Call { id: "c1".into(), name: PYTHON.name.into(), arguments };
        let grant = Grant::new(false, 5, None);
        let ask = Ask { call: &call, operation: 1, request: 1, origin: None, question: 0, revision: 0, grant };
        let changes: [fn(&Control); 4] = [
            |_| {},
            Control::pause,
            |control| control.cancel().trip(),
            |control| assert!(control.amend("Only for even n.")),
        ];
        let left = changes.map(|change| {
            let control = Control::new(false, Limits { requests: Some(5), time: None, cost: None });
            change(&control);
            matches!(compute.carry_out(&ask, &control), Done::Never)
        });
        drop(compute);
        fs::remove_dir_all(&home).unwrap();
        // The first one gets as far as the look at the parts, which are not the right ones.
        assert_eq!(left, [false, true, true, true]);
    }

    /// Somebody who helped wanted to run something, and is gone before anybody has decided about it. Then nobody is asked.
    #[test]
    fn nobody_decides_about_what_somebody_wanted_who_is_gone() {
        let home = std::env::temp_dir().join(format!("lemma-asks-{}", crate::vault::opaque().unwrap()));
        let install =
            Install::new(Helper { path: home.join("helper.exe"), hash: [0; 32] }, home.join("python"), [0; 32]);
        let compute = Compute::new(Arc::new(install), &home, Permission::Ask);
        let helper = compute.beside("Explorer", Vec::new());
        let call = Call {
            id: "c1".into(),
            name: PYTHON.name.into(),
            arguments: json!({"code": "print(1)", "seconds": 60}).to_string(),
        };
        let asks = |compute: &Compute, run: &str| {
            let origin = Origin { conversation: "c".into(), run: run.into(), payer: "p".into() };
            let (origin, grant) = (Some(origin), Grant::new(false, 5, None));
            let ask = Ask { call: &call, operation: 1, request: 1, origin, question: 0, revision: 0, grant };
            assert!(compute.ask(&ask, &VecDeque::new()).is_none());
        };
        asks(&helper, "helps");
        asks(&compute, "leads");
        helper.clear();
        assert_eq!(compute.take_waiting().map(|waiting| waiting.who), Some(None));
        assert!(compute.take_waiting().is_none());
        drop((helper, compute));
        let _ = fs::remove_dir_all(&home);
    }
}
