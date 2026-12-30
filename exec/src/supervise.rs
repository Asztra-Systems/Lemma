//! The side that decides. It holds the job, so an end is an end whatever the helper does.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::job::{Child, Job, Process, is_elevated, line, system};
use crate::place::{Checked, free, measure};
use crate::wire::{self, Said};
use crate::{Event, Outcome, Plan, Status};

/// How long the end of everything may take before nobody believes in it any more.
const CLEANUP: Duration = Duration::from_secs(5);
/// How long the SDK may take to clean up after a program that has ended by itself, before the job does it.
const GRACE: Duration = Duration::from_millis(500);
/// How long a helper may take to say who it is. On a busy machine that took more than ten seconds.
const HELLO: Duration = Duration::from_secs(20);
/// How long it may take until the program runs.
const START: Duration = Duration::from_secs(40);
/// What the helper needs of the memory.
const HELPER: u64 = 4 << 20;
/// So much of the disk stays free for everybody else.
pub const FREE: u64 = 1 << 30;

/// The helper that belongs to this Lemma: where it is, and what is in it.
#[derive(Clone, Debug)]
pub struct Helper {
    pub path: PathBuf,
    /// SHA-256 of the whole file.
    pub hash: [u8; 32],
}

enum Message {
    Said(Said),
    Helper,
    /// The program that the helper has named, seen with our own eyes.
    Root(Process),
    /// The other side has nothing more to say, in order or not.
    Gone {
        is_confused: bool,
    },
    Stranger,
    /// It has not said anything at all, which says nothing about what it is.
    Silent,
    Wake,
}

/// Ends the execution from anywhere, also before it has begun.
#[derive(Clone, Debug)]
pub struct Stop {
    is_wanted: Arc<AtomicBool>,
    /// The latest end that somebody has asked for since.
    at: Arc<Mutex<Option<Instant>>>,
    wake: SyncSender<Message>,
}

impl Stop {
    pub fn stop(&self) {
        self.is_wanted.store(true, Ordering::SeqCst);
        let _ = self.wake.try_send(Message::Wake);
    }

    /// Lets it go on until then at most, like the wall of its plan.
    pub fn stop_at(&self, at: Instant) {
        let mut earliest = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        *earliest = Some(earliest.map_or(at, |earlier| earlier.min(at)));
    }

    fn is_late(&self, now: Instant) -> bool {
        self.at.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|at| now >= at)
    }
}

/// Where one execution is watched from.
#[derive(Debug)]
pub struct Desk {
    stop: Stop,
    inbox: Receiver<Message>,
}

impl Desk {
    pub fn new() -> Self {
        // Few places: a program that writes faster than we read has to wait.
        let (wake, inbox) = sync_channel(8);
        Self { stop: Stop { is_wanted: Arc::default(), at: Arc::default(), wake }, inbox }
    }

    pub fn stop(&self) -> Stop {
        self.stop.clone()
    }
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

fn refused(why: &'static str, begun: Instant) -> Outcome {
    Outcome {
        status: Status::Refused,
        code: None,
        why: Some(why),
        is_clean: true,
        stdout: Vec::new(),
        stderr: Vec::new(),
        processes: 0,
        peak_memory: 0,
        cpu_ms: 0,
        disk: 0,
        time: begun.elapsed(),
    }
}

/// What may come next. Anything else is not believed.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Stage {
    Begun,
    Probed,
    Started,
    Exited,
    Closed,
}

struct Seen {
    stage: Stage,
    root: Option<Process>,
    code: Option<i32>,
    why: Option<&'static str>,
    texts: [Vec<u8>; 2],
    is_cut: bool,
    disk: u64,
}

/// Runs the plan in a sandbox, or does not run it at all.
pub fn run(plan: &Plan, helper: &Helper, desk: Desk) -> Outcome {
    let begun = Instant::now();
    if !plan.is_valid() {
        return refused("request_malformed", begun);
    }
    // Nobody has shown yet that the sandbox keeps to its promises with these rights, for raw disks for example.
    if is_elevated() {
        return refused("elevated", begun);
    }
    let limits = &plan.limits;
    let Desk { stop, inbox } = desk;
    let has_room = || plan.writable.iter().all(|place| free(Path::new(place)).is_some_and(|free| free >= FREE));
    if !has_room() {
        return refused("disk_low", begun);
    }
    // Nobody can write to it or put another one in its place between this and the start.
    let checked = match Checked::open(&helper.path, &helper.hash) {
        Ok(checked) => checked,
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return refused("helper_modified", begun),
        Err(_) => return refused("helper_missing", begun),
    };
    let Ok(job) = Job::new(limits, 1, HELPER).map(Arc::new) else { return refused("limits_unavailable", begun) };
    let begin = || -> io::Result<()> {
        let words = [checked.path().to_string_lossy().into_owned(), "--for-lemma".to_owned()];
        // Nothing of the user's gets there, not even what a program in the sandbox could never see.
        let variables = [("LOCALAPPDATA", plan.directory.clone()), ("SYSTEMROOT", system())];
        let child = job.start(checked.path(), &line(&words), &variables)?;
        let (plan, job, post) = (plan.clone(), job.clone(), stop.wake.clone());
        thread::Builder::new().spawn(move || listen(&plan, &job, child, &post)).map(drop)
    };
    if begin().is_err() {
        let _ = job.end();
        let is_clean = job.is_empty_within(CLEANUP);
        return Outcome { is_clean, ..refused("helper_failed", begun) };
    }
    drop(checked);

    let mut seen = Seen {
        stage: Stage::Begun,
        root: None,
        code: None,
        why: None,
        texts: Default::default(),
        is_cut: false,
        disk: 0,
    };
    // How it ended and since when. Only the end of the program by itself can still turn into something else.
    let mut ending: Option<(Status, Instant)> = None;
    let (mut is_over, mut is_greeted) = (false, false);
    let mut next_look = Instant::now();
    let wall = begun + Duration::from_millis(limits.wall_ms);
    // What has gone through pipes: from the program, and once more from the helper.
    let mut passed = 0_u64;
    let is_full = |disk: u64, files: u64, passed: u64| {
        // What has no name any more is not in a directory. It has been written all the same, unless through memory.
        let written = job.written().unwrap_or(0).saturating_sub(passed);
        disk > limits.disk || files > limits.files || written > limits.disk.saturating_mul(8) || !has_room()
    };
    let mut is_empty_since: Option<Instant> = None;
    let look = || measure(plan.writable.iter().map(Path::new), limits.disk, limits.files);
    while !is_over {
        let pause = if ending.is_some() { 1 } else { 20 };
        let message = inbox.recv_timeout(Duration::from_millis(pause));
        let is_quiet = matches!(message, Err(RecvTimeoutError::Timeout));
        let mut wish = None;
        // Nobody gets more belief than what this side can see.
        let mut doubt = None;
        let is_open = matches!(ending, None | Some((Status::Exited, _)));
        match message {
            Ok(Message::Helper) => is_greeted = true,
            Ok(Message::Root(root)) => seen.root = Some(root),
            Ok(Message::Stranger) if is_open => doubt = Some("helper_incompatible"),
            Ok(Message::Silent) if is_open => doubt = Some("helper_silent"),
            // Ended before it could greet. It will say nothing more.
            Ok(Message::Stranger | Message::Silent) => is_over = true,
            Ok(Message::Gone { is_confused }) => {
                if is_open && seen.why.is_none() {
                    doubt = Some(if is_confused { "helper_confused" } else { "helper_ended" });
                }
                is_over = true;
            }
            Ok(Message::Said(Said::Text(stream, bytes))) if is_open => {
                passed += bytes.len() as u64 * 2;
                if seen.stage < Stage::Started {
                    doubt = Some("helper_confused");
                } else {
                    let room = (limits.output as usize).saturating_sub(seen.texts[0].len() + seen.texts[1].len());
                    let fits = bytes.len().min(room);
                    seen.texts[stream as usize].extend(&bytes[..fits]);
                    if fits < bytes.len() {
                        seen.is_cut = true;
                        wish = Some(Status::OutputLimit);
                    }
                }
            }
            Ok(Message::Said(Said::Event(event))) if is_open => match event {
                Event::Probed if seen.stage == Stage::Begun => seen.stage = Stage::Probed,
                Event::Started { .. } if seen.stage == Stage::Probed => {
                    seen.stage = Stage::Started;
                    if seen.root.is_none() {
                        doubt = Some("program_unconfirmed");
                    }
                }
                Event::Exited { code } if seen.stage == Stage::Started => {
                    let is_so = |root: &Process| {
                        root.has_ended_within(Duration::from_secs(1)) && root.code().is_ok_and(|own| own == code)
                    };
                    if seen.root.as_ref().is_some_and(is_so) {
                        seen.stage = Stage::Exited;
                        seen.code = Some(code);
                        ending = Some((Status::Exited, Instant::now()));
                    } else {
                        doubt = Some("helper_confused");
                    }
                }
                Event::Closed if seen.stage == Stage::Exited => {
                    seen.stage = Stage::Closed;
                    is_over = true;
                }
                Event::Refused { why } if seen.stage < Stage::Started => {
                    seen.why = Some(why.word());
                    ending = Some((Status::Refused, Instant::now()));
                    is_over = true;
                }
                _ => doubt = Some("helper_confused"),
            },
            // Late words after somebody has decided.
            Ok(Message::Said(Said::Event(Event::Closed))) => is_over = true,
            Ok(Message::Said(_) | Message::Wake) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => is_over = true,
        }
        if let Some(why) = doubt {
            seen.why = Some(why);
            ending = Some((Status::Lost, Instant::now()));
            is_over = true;
        }
        if stop.is_wanted.load(Ordering::SeqCst) {
            wish = Some(Status::Cancelled);
        }
        let at = Instant::now();
        if at >= wall || stop.is_late(at) {
            wish = wish.or(Some(Status::WallLimit));
        }
        // Windows looks at this only now and then: one second became three and a half. It also counts only half of it.
        if job.account().is_ok_and(|account| account.cpu_ms >= limits.cpu_ms) {
            wish = wish.or(Some(Status::CpuLimit));
        }
        if at >= next_look && ending.is_none() {
            let (disk, files) = look();
            seen.disk = seen.disk.max(disk);
            if is_full(disk, files, passed) {
                wish = wish.or(Some(Status::DiskLimit));
            }
            next_look = Instant::now() + Duration::from_millis(20).max(at.elapsed() * 5);
        }
        match (ending, wish) {
            (None, Some(status)) => {
                ending = Some((status, at));
                let _ = job.end();
            }
            // It has ended by itself, and what it has left behind does not go. Its last words may be lost with the helper.
            (Some((Status::Exited, since)), wish) if !is_over && seen.why.is_none() => {
                let is_urgent = matches!(wish, Some(Status::Cancelled | Status::WallLimit));
                if is_urgent || since.elapsed() >= GRACE {
                    seen.why = Some("cleanup_forced");
                    let _ = job.end();
                    is_over = true;
                }
            }
            (Some((_, since)), _) if since.elapsed() >= CLEANUP => is_over = true,
            _ => {}
        }
        if ending.is_none() && seen.stage < Stage::Started && begun.elapsed() >= START {
            seen.why = Some("start_timeout");
            ending = Some((Status::Lost, at));
            let _ = job.end();
        }
        // Somebody else can hold the helper's stream open after its end.
        if is_greeted && job.is_empty() {
            if is_empty_since.get_or_insert_with(Instant::now).elapsed() >= GRACE && is_quiet && !is_over {
                if ending.is_none() {
                    seen.why = Some("helper_ended");
                    ending = Some((Status::Lost, Instant::now()));
                }
                is_over = true;
            }
        } else {
            is_empty_since = None;
        }
    }
    // The helper ends by itself. If it does not, or if anything else is left, the job ends it.
    if seen.stage == Stage::Closed {
        job.remember();
        let _ = job.is_empty_within(GRACE);
    }
    let _ = job.end();
    drop(inbox);
    let is_clean = job.is_empty_within(CLEANUP);
    let account = job.account().unwrap_or_default();
    // Nothing runs any more, so this is the last word about what there is.
    let (disk, files) = look();
    seen.disk = seen.disk.max(disk);
    // Only the helper was ever in the job, so nothing else has run.
    let has_run = seen.stage >= Stage::Started || account.ever > 1;
    let status = match ending.map(|(status, _)| status) {
        Some(Status::Exited) if seen.is_cut => Status::OutputLimit,
        Some(Status::Exited) if is_full(disk, files, passed) => Status::DiskLimit,
        Some(Status::Exited | Status::Lost) | None if account.cpu_ms >= limits.cpu_ms => Status::CpuLimit,
        Some(Status::Lost) | None if !has_run => Status::Refused,
        // Whoever says that nothing has run invites another try. That has to be true.
        Some(Status::Refused) if has_run => Status::Lost,
        Some(status) => status,
        None => Status::Lost,
    };
    let [stdout, stderr] = seen.texts;
    let why = match status {
        Status::WallLimit if !has_run => Some("not_started"),
        Status::DiskLimit if !has_room() => Some("disk_low"),
        _ => seen.why,
    };
    Outcome {
        status,
        code: seen.code,
        why,
        is_clean,
        stdout,
        stderr,
        processes: account.ever.saturating_sub(1),
        peak_memory: account.peak_memory,
        cpu_ms: account.cpu_ms,
        disk: seen.disk,
        time: begun.elapsed(),
    }
}

/// Talks with the helper and passes on what it says.
fn listen(plan: &Plan, job: &Job, child: Child, post: &SyncSender<Message>) {
    let Child { mut input, mut output, .. } = child;
    // If it says nothing at all, the wall of the plan ends it. That can be long, so there is a shorter one here.
    let (heard, silence) = sync_channel::<()>(1);
    let quiet = post.clone();
    let _ = thread::Builder::new().spawn(move || {
        if silence.recv_timeout(HELLO) == Err(RecvTimeoutError::Timeout) {
            let _ = quiet.send(Message::Silent);
        }
    });
    if !matches!(wire::is_greeted(&mut output), Ok(true)) {
        let _ = post.send(Message::Stranger);
        return;
    }
    let _ = heard.send(());
    let _ = post.send(Message::Helper);
    let mut is_confused = wire::ask(&mut input, plan).is_err();
    while !is_confused {
        match wire::told(&mut output) {
            Ok(Some(said)) => {
                match &said {
                    Said::Event(Event::Started { pid }) => {
                        if let Ok(root) = job.confirm(*pid, &plan.program) {
                            // The helper holds on to the program until then, or a short one would be gone before anybody
                            // looks.
                            if wire::seen(&mut input).is_ok() && post.send(Message::Root(root)).is_err() {
                                return;
                            }
                        }
                    }
                    Said::Event(Event::Exited { .. }) => {
                        // Only then does the helper let the SDK end what is left. After that our job does not know them any
                        // more.
                        job.remember();
                        let _ = wire::seen(&mut input);
                    }
                    _ => {}
                }
                if post.send(Message::Said(said)).is_err() {
                    return;
                }
            }
            Ok(None) => break,
            Err(_) => is_confused = true,
        }
    }
    // Until here its input was open. The end of it tells the helper that this side is gone.
    drop::<File>(input);
    let _ = post.send(Message::Gone { is_confused });
}
