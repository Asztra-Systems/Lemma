//! The conversation in a terminal that can show more than lines: it grows from the top, and the place to write stays at
//! the bottom, whatever happens above.
//!
//! One thread waits for the keyboard and is the only one that writes to the terminal. Everybody else changes what there
//! is to show and wakes it, so nobody waits for a slow terminal while holding anything that somebody else needs. It has
//! no timer unless something on the screen changes by itself.

mod canvas;
mod change;
mod code;
mod edit;
mod markdown;
mod table;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::cancel::lock;
use crate::engine::Control;
use crate::files::Change;
use crate::helper::{self, Sight};
use crate::http::has_key;
use crate::os::{self, Held, Input, Key, Modes, Ready, Typed, Wake};
use crate::record::Message;
use crate::screen::{self, Ink, Look, RESET};
use canvas::{Canvas, Kind, Panel};
use edit::Editor;

/// Nobody sees more pictures than this in a second. What comes faster is shown together.
const FRAME: Duration = Duration::from_millis(16);
/// While somebody drags the edge of the window, there is a new size every few milliseconds.
const SETTLE: Duration = Duration::from_millis(40);
/// A paste arrives as one burst, and a person needs longer than this for the next key.
const BURST: Duration = Duration::from_millis(30);
/// Once there are several lines it is a paste, and a busy computer may need longer for the rest of it.
const PASTE: Duration = Duration::from_millis(200);
/// A line ending this close to the character before it was not pressed by anybody.
const PRESSED: Duration = Duration::from_millis(5);
/// How long a remark stays below the place to write.
const REMARK: Duration = Duration::from_secs(6);
/// If the terminal is this far behind, whoever adds to the conversation waits for it.
const BEHIND: usize = 256 * 1024;
/// More keys than this at once come from no person.
const FEW: usize = 64;
/// How long a key can still be meant for a message that has just left the queue.
const SLIP: Duration = Duration::from_millis(1500);
/// A key that is held down comes again within this time.
const REPEAT: Duration = Duration::from_millis(300);
/// How many messages the up arrow brings back.
const RECALLED: usize = 100;
/// A key is shorter than this. Its place never moves in memory, so there is only one copy to wipe.
const SECRET: usize = 4096;
/// A smaller window has no room for more than lines.
const SMALLEST: (usize, usize) = (20, 8);

const RETURNED: &str = "What you were writing is here again. Enter sends it.";
const MISPLACED: &str = "That looked like an API key, so it was not kept. Paste it once Lemma asks for it.";
/// What to say about a message that is no longer where somebody thinks it is.
pub const GONE: &str = "That message is not in the queue any more.";
const KEY: &str = "This looks like an API key. /login takes keys without showing them. Enter sends it all the same.";

/// What somebody has done at the keyboard.
#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Say {
        text: String,
        /// For the question that there is, and otherwise for the next one.
        now: bool,
        /// The question that there was an answer to wait for, by its number.
        during: Option<u64>,
    },
    /// About a message in the queue, by its name, and the question that there was an answer to wait for.
    Queued(String, Move, Option<u64>),
    /// In a panel.
    Answer(Typed),
    /// The same as Ctrl+C.
    Interrupt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Remove,
    /// To the question that is being answered.
    Promote,
    /// Back to where it was written.
    Edit,
}

/// A command that can be used right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: &'static str,
    pub about: &'static str,
    /// It needs some words from the person.
    pub takes_text: bool,
}

/// What is said around the place to write.
#[derive(Clone, Default)]
pub struct Scene {
    /// Who answers, and how.
    pub state: Vec<String>,
    /// This costs more than usual, so it stands out.
    pub is_strong: bool,
    /// Who pays.
    pub billing: Vec<String>,
    /// What somebody could write, as long as there is nothing.
    pub suggestion: String,
    /// What Enter does, if that is not what people expect.
    pub keys: Option<&'static str>,
    /// Nobody answers yet.
    pub is_unconnected: bool,
    pub menu: Vec<Entry>,
}

/// What a request is doing, as far as anybody can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Thinking,
    Answering,
    Checking,
    /// Its provider looks around in public.
    Searching,
    /// The packages of a program are looked for, downloaded, or unpacked. Which one, how many megabytes of it are here, and of
    /// how many.
    Choosing,
    Getting(String, u64, Option<u64>),
    Unpacking,
    /// So many files of some public source code are compiled, of so many.
    Building(String, usize, usize),
    /// A program in this language is compiled.
    Compiling(&'static str),
    /// A program in this language is running on this computer.
    Computing(&'static str),
}

/// What somebody may do in a panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Expects {
    /// Something else is going on.
    #[default]
    Nothing,
    /// One of the choices, or only Enter if there are none.
    Choice,
    /// A line of text, or one of the choices.
    Text,
    /// Something that nobody may see.
    Secret,
}

struct Run {
    control: Arc<Control>,
    begun: Instant,
    phase: Phase,
    is_persistent: bool,
    /// Somebody who helps, what they are doing, and since when.
    helper: Option<(String, Instant)>,
}

/// Something to decide before the conversation goes on.
#[derive(Default)]
struct Dialog {
    heading: String,
    body: Vec<String>,
    choices: Vec<String>,
    selected: usize,
    expects: Expects,
    line: Editor,
    secret: Zeroizing<String>,
    /// Something was typed where there is only something to choose. Nobody can mean a choice by that.
    is_astray: bool,
    /// Said since the last answer.
    notes: Vec<String>,
    /// What is going on.
    busy: String,
    keys: String,
    /// The end of the conversation belongs to this, so that moves up instead of being covered.
    is_beside: bool,
}

struct Face {
    look: Look,
    canvas: Canvas,
    scene: Scene,
    editor: Editor,
    /// What was written before, the oldest first.
    earlier: VecDeque<String>,
    /// Which of these is there now, and what was there before that. A queued message that is there again counts as the
    /// one after the last.
    recalled: Option<(usize, String)>,
    /// What has come back to the place to write last. It is there for as long as nobody has changed it.
    returned: String,
    /// What was there before somebody took a message out of the queue to change it. It comes back once that is sent.
    aside: String,
    queue: Vec<Message>,
    /// A message in the queue, by its name.
    selected: Option<String>,
    /// Something else is in the place that somebody had in mind, and this explains it. Enter or Delete means nothing there
    /// until this moment, or until there is another key.
    slipped: Option<(Instant, &'static str)>,
    /// Somebody knows that this looks like a key, and sends it anyway.
    is_meant: bool,
    run: Option<Run>,
    /// How many questions there have been.
    begun: u64,
    /// The last one is over, and no other one follows by itself.
    is_idle: bool,
    /// The line in the menu of commands, unless somebody has closed that.
    entry: Option<usize>,
    remark: Option<(String, Instant)>,
    dialog: Option<Dialog>,
    /// How much has been added since the last picture.
    unseen: usize,
    is_changed: bool,
    /// The seconds that the picture says something has taken.
    shown: u64,
    /// Somebody wants to see everything again.
    is_dirty: bool,
    is_over: bool,
    /// There will be no other picture.
    is_closed: bool,
}

pub struct Live {
    look: Look,
    face: Mutex<Face>,
    /// There has been a picture, or there will be no more.
    painted: Condvar,
    wake: Wake,
    is_woken: AtomicBool,
}

/// How a key relates to the ones around it.
#[derive(Clone, Copy, Default)]
struct Burst {
    /// It came too soon after the one before for a person.
    is_pressed: bool,
    /// Others are waiting already.
    goes_on: bool,
    /// There was a line ending in this paste before.
    is_paste: bool,
}

/// Something has gone wrong in Lemma itself while the terminal belongs to this. It is said once somebody can read it.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);
static IS_OPEN: AtomicBool = AtomicBool::new(false);

/// Takes a message that would end up in the middle of the picture. Returns false if there is no picture.
pub fn takes_problem(text: &str) -> bool {
    let is_open = IS_OPEN.load(Ordering::SeqCst);
    if is_open {
        *lock(&PROBLEM) = Some(text.to_owned());
    }
    is_open
}

/// What there was of that, once the picture is gone.
pub fn problem() -> Option<String> {
    IS_OPEN.store(false, Ordering::SeqCst);
    lock(&PROBLEM).take()
}

/// Whatever happens, nobody waits for another picture after this, and the terminal can be used again.
struct End<'a>(&'a Live);

impl Drop for End<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = os::show("\x1b[?2026l\x1b[0m\x1b[?25h\x1b[999;1H\r\n");
        }
        let mut face = lock(&self.0.face);
        (face.is_over, face.is_closed) = (true, true);
        drop(face);
        self.0.painted.notify_all();
    }
}

impl Live {
    /// Takes over the terminal if that can show more than lines and nobody has asked for less. What it shows now goes
    /// up and out of sight, where it can be scrolled to.
    pub fn start(look: Look, modes: &Modes) -> Option<&'static Self> {
        let window =
            os::window().filter(|window| (window.columns, window.rows) >= SMALLEST && window.rows >= SMALLEST.1)?;
        if !os::is_console() || !screen::is_live() {
            return None;
        }
        let wake = Wake::new().ok()?;
        modes.go_live();
        let gone = window.row + usize::from(window.column > 0);
        os::show(&format!("\x1b[{};1H{}\x1b[H\x1b[J", window.rows, "\n".repeat(gone))).ok()?;
        IS_OPEN.store(true, Ordering::SeqCst);
        // There is one conversation in a process, and it lasts as long as that.
        Some(Box::leak(Box::new(Self {
            look,
            face: Mutex::new(Face::new(look, window.columns, window.rows)),
            painted: Condvar::new(),
            wake,
            is_woken: AtomicBool::new(false),
        })))
    }

    /// Shows what there is and passes on what is entered, until the conversation is over or the terminal is gone.
    pub fn run(&self, act: &mut dyn FnMut(Act)) {
        let _end = End(self);
        let (mut half, mut painted, mut typed) = (None, None::<Instant>, None::<Instant>);
        let (mut settled, mut pasted) = (None::<Instant>, false);
        loop {
            let now = Instant::now();
            let due = {
                let face = lock(&self.face);
                let soonest = painted.map_or(now, |painted| painted + FRAME).max(settled.unwrap_or(now));
                if face.is_changed || settled.is_some() { Some(soonest) } else { face.due() }
            };
            if due.is_some_and(|due| due <= now) {
                settled = None;
                let is_over = self.paint();
                painted = Some(Instant::now());
                if is_over {
                    break;
                }
                continue;
            }
            let ready = os::wait(&self.wake, due.map(|due| due.saturating_duration_since(now)));
            self.is_woken.store(false, Ordering::SeqCst);
            match ready {
                Ready::Gone => break,
                Ready::Woken | Ready::Quiet => {}
                Ready::Input => {
                    let Some(events) = os::events(&mut half) else { break };
                    for (index, event) in events.iter().enumerate() {
                        let (key, held) = match event {
                            Input::Resized => {
                                settled = Some(Instant::now() + SETTLE);
                                continue;
                            }
                            Input::Key(key, held) => (*key, *held),
                        };
                        // An arrow that comes next is no part of a paste.
                        let others = || {
                            let next = events[index + 1..].iter().find(|event| matches!(event, Input::Key(..)));
                            matches!(next, Some(Input::Key(Key::Char(_) | Key::Enter | Key::Tab, _)))
                        };
                        if held.ctrl && key == Key::Char('c') {
                            os::interrupt();
                            continue;
                        }
                        // The end of a paste is that nothing follows for a while, or that somebody types one key after
                        // the other.
                        let since = typed.map_or(PASTE, |typed| typed.elapsed());
                        let is_text = matches!(key, Key::Char(_) | Key::Enter | Key::Tab);
                        let is_near = since < BURST || since < PASTE && (key == Key::Enter || others());
                        let is_paste = pasted && is_text && is_near;
                        // Only the meaning of this one depends on what follows.
                        let goes_on =
                            key == Key::Enter && (others() || os::more_pasted(if is_paste { PASTE } else { BURST }));
                        let is_pressed = since < PRESSED;
                        typed = Some(Instant::now());
                        let acts = lock(&self.face).key(key, held, Burst { is_pressed, goes_on, is_paste });
                        pasted = is_paste || goes_on && acts.is_empty();
                        acts.into_iter().for_each(&mut *act);
                    }
                    // Whoever types should see that at once. A long paste comes in many pieces.
                    if settled.is_none() && events.len() <= FEW {
                        painted = None;
                    }
                }
            }
        }
    }

    /// Returns whether that was the last picture.
    fn paint(&self) -> bool {
        let window = os::window();
        let mut face = lock(&self.face);
        let mut out = String::new();
        if let Some(window) = window
            && (window.columns, window.rows) != (face.canvas.columns(), face.canvas.height())
        {
            out = face.canvas.resize(window.columns, window.rows, Some(window.row));
        }
        out += &face.paint(Instant::now());
        let is_over = face.is_over;
        drop(face);
        self.painted.notify_all();
        if !out.is_empty() {
            // If the terminal is gone, waiting for the keyboard will say so too.
            let _ = os::show(&out);
        }
        is_over
    }

    /// Has the picture follow what has changed. This takes no lock that anybody could hold for long.
    pub fn poke(&self) {
        if !self.is_woken.swap(true, Ordering::SeqCst) {
            self.wake.wake();
        }
    }

    fn alter<T>(&self, change: impl FnOnce(&mut Face) -> T) -> T {
        let mut face = lock(&self.face);
        let result = change(&mut face);
        face.is_changed = true;
        drop(face);
        self.poke();
        result
    }

    /// Takes the place to write away and leaves the conversation.
    pub fn close(&self) {
        self.alter(|face| {
            face.dialog = None;
            face.is_over = true;
        });
        let face = lock(&self.face);
        // A terminal that shows nothing any more keeps nobody here.
        drop(self.painted.wait_timeout_while(face, Duration::from_secs(2), |face| !face.is_closed));
    }

    /// Has everything shown as it is now.
    pub fn refresh(&self) {
        self.alter(|_| ());
    }

    pub fn set_header(&self, lines: &str) {
        let lines: Vec<String> = lines.lines().map(str::to_owned).collect();
        self.alter(|face| face.canvas.set_header(&lines));
    }

    /// Adds what a model says. It has to be safe to print.
    pub fn answer(&self, text: &str) {
        self.add(size(text), |face| face.canvas.push(text, Kind::Answer));
    }

    /// Adds Lemma's own words. They end with a line, and they go into the panel if there is one.
    pub fn say(&self, lines: &str) {
        self.add(size(lines), |face| match &mut face.dialog {
            Some(dialog) => dialog.notes.extend(lines.lines().map(|line| line.trim_start().to_owned())),
            None => {
                face.canvas.end();
                face.canvas.push(lines, Kind::Own);
            }
        });
    }

    /// Whether a program can stand on a ground of its own now.
    pub fn has_ground(&self) -> bool {
        self.look != Look::Plain && !self.has_panel()
    }

    pub fn program(&self, text: &str, language: &str) {
        self.put(change::program(text, language, self.look));
    }

    /// Adds what is different in a file.
    pub fn change(&self, change: &Change) {
        self.put(change::change(change, self.look));
    }

    fn put(&self, rows: Vec<(Kind, String)>) {
        let size = rows.iter().map(|(_, row)| row.len() + 128).sum();
        self.add(size, |face| {
            face.canvas.end();
            rows.iter().for_each(|(kind, row)| face.canvas.push(row, *kind));
        });
    }

    /// Adds something that has to be there for as long as the conversation, panel or not.
    #[cfg(feature = "chatgpt")]
    pub fn keep(&self, lines: &str) {
        self.add(size(lines), |face| {
            face.canvas.gap();
            face.canvas.push(lines, Kind::Own);
            face.dialog.iter_mut().for_each(|dialog| dialog.is_beside = true);
        });
    }

    /// Adds Lemma's own words while an answer may be in the middle of a line.
    pub fn interject(&self, lines: &str) {
        self.alter(|face| face.canvas.insert(lines, Kind::Own));
    }

    /// Adds what a person has asked.
    pub fn asked(&self, text: &str) {
        self.alter(|face| {
            face.canvas.gap();
            face.canvas.push(&said(self.look, text), Kind::On(Ink::Said));
            face.canvas.gap();
        });
    }

    /// The same for an addition, while an answer may be in the middle of a line.
    pub fn added(&self, text: &str) {
        self.alter(|face| face.canvas.insert(&said(self.look, text), Kind::On(Ink::Said)));
    }

    /// Repeats a command quietly, so that what follows makes sense later.
    pub fn echo(&self, command: &str) {
        self.alter(|face| {
            face.canvas.gap();
            let mark = if self.look == Look::Plain { ">" } else { "›" };
            face.canvas
                .push(&format!("{}\n", self.look.dim(&format!("{mark} {}", screen::escape(command)))), Kind::Own);
        });
    }

    fn add(&self, size: usize, add: impl FnOnce(&mut Face)) {
        let is_behind = |face: &mut Face| face.unseen > BEHIND && !face.is_over;
        let wait = self.painted.wait_timeout_while(lock(&self.face), Duration::from_secs(10), is_behind);
        drop(wait.unwrap_or_else(PoisonError::into_inner));
        self.alter(|face| {
            face.unseen += size;
            add(face);
        });
    }

    pub fn gap(&self) {
        self.alter(|face| {
            if face.dialog.is_none() {
                face.canvas.gap()
            }
        });
    }

    pub fn end_line(&self) {
        self.alter(|face| face.canvas.end());
    }

    pub fn set_scene(&self, scene: Scene) {
        self.alter(|face| (face.scene, face.is_idle) = (scene, true));
    }

    pub fn set_menu(&self, menu: Vec<Entry>) {
        self.alter(|face| face.scene.menu = menu);
    }

    /// A question is being worked on from here on. Returns its number.
    pub fn begin(&self, control: Arc<Control>, is_persistent: bool) -> u64 {
        self.alter(|face| {
            (face.begun, face.is_idle) = (face.begun + 1, false);
            let (number, begun) = (face.begun, Instant::now());
            face.run = Some(Run { control, begun, phase: Phase::Thinking, is_persistent, helper: None });
            number
        })
    }

    pub fn set_phase(&self, phase: Phase) {
        self.alter(|face| face.run.iter_mut().for_each(|run| run.phase = phase.clone()));
    }

    pub fn set_helper(&self, sight: Option<&Sight>) {
        let helper = sight.map(|sight| {
            let who = format!("{} {}", helper::title(sight.role), sight.number);
            (screen::escape(&format!("{who} · {}", sight.doing)), sight.since)
        });
        self.alter(|face| face.run.iter_mut().for_each(|run| run.helper = helper.clone()));
    }

    pub fn finish(&self) {
        self.alter(|face| face.run = None);
    }

    pub fn set_queue(&self, queue: Vec<Message>) {
        self.alter(|face| {
            if face.selected.take_if(|name| !queue.iter().any(|message| message.submission == *name)).is_some() {
                // It can be the next question now, or somebody has just done something with it.
                face.slipped = Some((Instant::now() + SLIP, GONE));
            }
            face.queue = queue;
        });
    }

    /// Puts a message from the queue back where it was written. What is there now comes back after that.
    pub fn edit(&self, text: String) {
        self.alter(|face| {
            let draft = face.draft();
            (face.selected, face.is_meant) = (None, false);
            face.aside = [draft, std::mem::take(&mut face.aside)].join("\n").trim_matches('\n').to_owned();
            face.editor.set(text);
        });
    }

    /// Says something below the place to write, for a while.
    pub fn remark(&self, text: &str) {
        self.remark_for(text, REMARK);
    }

    pub fn remark_for(&self, text: &str, time: Duration) {
        self.alter(|face| face.remark = Some((text.to_owned(), Instant::now() + time)));
    }

    /// Puts a message back where it was written, before anything that is there now.
    pub fn give_back(&self, text: String) {
        self.alter(|face| face.give_back(text));
    }

    /// Empties the place to write. The up arrow brings back what was there. Returns false if there was nothing.
    pub fn clear(&self) -> bool {
        self.alter(|face| {
            face.selected = None;
            let text = face.editor.take();
            let is_text = !text.trim().is_empty();
            if let Some((_, draft)) = face.recalled.take() {
                face.remember(draft);
            }
            face.remember(text);
            face.return_draft(None);
            is_text || !face.editor.is_empty()
        })
    }

    /// From now on, there is a panel instead of the place to write.
    pub fn open(&self) {
        self.alter(|face| {
            face.canvas.is_dim = true;
            // What was said below the place to write belongs to this now.
            let notes = face.remark.take().map(|(remark, _)| remark).into_iter().collect();
            let secret = Zeroizing::new(String::with_capacity(SECRET));
            face.dialog = Some(Dialog { secret, notes, ..Dialog::default() });
        });
    }

    /// Goes back to the conversation. What was said last and nobody has answered goes there.
    pub fn close_panel(&self) {
        self.alter(|face| {
            face.canvas.is_dim = false;
            let notes = face.dialog.take().map(|dialog| dialog.notes).unwrap_or_default();
            if !notes.is_empty() {
                face.canvas.gap();
                notes.iter().for_each(|note| face.canvas.push(&format!("  {note}\n"), Kind::Own));
            }
        });
    }

    /// The panel is about what is right above it, so nothing of that may be covered.
    pub fn uncover(&self) {
        self.panel(|dialog| dialog.is_beside = true);
    }

    pub fn has_panel(&self) -> bool {
        lock(&self.face).dialog.is_some()
    }

    fn panel(&self, change: impl FnOnce(&mut Dialog)) {
        self.alter(|face| face.dialog.as_mut().map(change));
    }

    /// Begins another page of the panel. Its first line is the heading.
    pub fn present(&self, text: &str) {
        let mut lines = text.lines().map(str::to_owned);
        self.panel(|dialog| {
            dialog.heading = lines.next().unwrap_or_default();
            dialog.body = lines.collect();
            (dialog.choices, dialog.selected) = (Vec::new(), 0);
            dialog.busy.clear();
            dialog.keys.clear();
        });
    }

    pub fn offer(&self, choices: &[String], selected: usize) {
        self.panel(|dialog| (dialog.choices, dialog.selected) = (choices.to_vec(), selected));
    }

    /// What the keys do, in a few words.
    pub fn set_keys(&self, keys: &str) {
        self.panel(|dialog| dialog.keys = keys.to_owned());
    }

    /// Says what the panel is waiting for.
    pub fn set_busy(&self, text: &str) {
        self.panel(|dialog| dialog.busy = text.to_owned());
    }

    pub fn expect(&self, expects: Expects) {
        self.panel(|dialog| {
            // What was typed for an earlier page is no answer to this one.
            dialog.forget();
            dialog.busy.clear();
            dialog.expects = expects;
        });
    }
}

/// Whether somebody seems to have pasted a whole key where everybody can read it. A shorter word can be one of a question.
fn holds_key(text: &str) -> bool {
    let is_part = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
    text.split(|letter| !is_part(letter)).any(|part| part.starts_with("sk-") && part.len() >= 20)
}

/// The words of a person, as the conversation shows them.
fn said(look: Look, text: &str) -> String {
    let mark = match look {
        Look::Plain => "> ".to_owned(),
        _ => format!("{}› {RESET}{}", look.ink(Ink::Mark), look.ink(Ink::Said)),
    };
    let text = screen::escape(text);
    let lines = text.trim_end().lines().enumerate().map(|(index, line)| match (index, line) {
        (0, line) => format!("{mark}{line}\n"),
        (_, "") => "\n".into(),
        (_, line) => format!("  {line}\n"),
    });
    lines.collect()
}

/// Short lines take up more than their letters.
fn size(text: &str) -> usize {
    text.len() + 128 * text.matches('\n').count()
}

impl Face {
    fn new(look: Look, columns: usize, rows: usize) -> Self {
        Self {
            look,
            canvas: Canvas::new(columns, rows, look),
            scene: Scene::default(),
            editor: Editor::default(),
            earlier: VecDeque::new(),
            recalled: None,
            returned: String::new(),
            aside: String::new(),
            queue: Vec::new(),
            selected: None,
            slipped: None,
            is_meant: false,
            run: None,
            begun: 0,
            is_idle: true,
            entry: Some(0),
            remark: None,
            dialog: None,
            unseen: 0,
            is_changed: true,
            shown: 0,
            is_dirty: false,
            is_over: false,
            is_closed: false,
        }
    }

    /// When the picture changes by itself.
    fn due(&self) -> Option<Instant> {
        let tick = self.run.as_ref().map(|run| run.begun + Duration::from_secs(self.shown + 1));
        tick.into_iter().chain(self.remark.as_ref().map(|(_, until)| *until)).min()
    }

    fn paint(&mut self, now: Instant) -> String {
        (self.unseen, self.is_changed) = (0, false);
        self.shown = self.run.as_ref().map_or(0, |run| now.saturating_duration_since(run.begun).as_secs());
        self.remark = self.remark.take().filter(|(_, until)| *until > now);
        if self.is_over {
            return self.canvas.close();
        }
        let panel = match &self.dialog {
            Some(dialog) => self.dialog_panel(dialog),
            None => self.panel(now),
        };
        let clear = if std::mem::take(&mut self.is_dirty) { self.canvas.redraw() } else { String::new() };
        clear + &self.canvas.paint(&panel)
    }

    /// Where the selected message is in the queue.
    fn selection(&self) -> Option<usize> {
        self.queue.iter().position(|message| self.selected.as_ref() == Some(&message.submission))
    }

    /// Goes on with what somebody was writing before something else.
    fn return_draft(&mut self, draft: Option<String>) {
        let draft = draft.unwrap_or_else(|| std::mem::take(&mut self.aside));
        if self.editor.is_empty() && !draft.trim().is_empty() {
            self.editor.set(draft);
            // Whoever holds Enter down does not mean this.
            self.slipped = Some((Instant::now() + SLIP, RETURNED));
        }
    }

    /// Takes what somebody was writing, also if there is something from before in its place.
    fn draft(&mut self) -> String {
        let text = self.editor.take();
        match self.recalled.take() {
            Some((_, draft)) => draft,
            None => text,
        }
    }

    /// How wide the text beside a mark may be.
    fn room(&self) -> usize {
        self.canvas.columns().saturating_sub(3).max(2)
    }

    fn mark(&self) -> &'static str {
        if self.look == Look::Plain { ">" } else { "›" }
    }

    fn rule(&self) -> String {
        self.look.dim(&(if self.look == Look::Plain { "-" } else { "─" }).repeat(self.canvas.columns()))
    }

    /// A line that somebody can choose. The words after a point say more about it.
    fn choice(&self, text: &str, is_selected: bool, widest: usize) -> String {
        let room = self.room();
        let (name, about) = text.split_once(" · ").unwrap_or((text, ""));
        let (name, about) = (fit(&self.look.own(name), room, self.look), self.look.own(about));
        // What is said about them stands in one column, if there is enough room for that.
        let widest = if widest + 30 <= room { widest } else { columns(&name) };
        let gap = widest.saturating_sub(columns(&name)) + 2;
        let left = room.saturating_sub(columns(&name) + gap);
        let about = if left > 8 && !about.is_empty() { fit(&about, left, self.look) } else { String::new() };
        let about = if about.is_empty() { about } else { format!("{}{}", " ".repeat(gap), self.look.dim(&about)) };
        let mark = if is_selected { self.look.accent(self.mark()) } else { " ".into() };
        format!("{mark} {}{about}", if is_selected { self.look.accent(&name) } else { name })
    }

    fn panel(&self, now: Instant) -> Panel {
        let (look, room) = (self.look, self.room());
        let activity = self.activity(now);
        let mut rows = Vec::new();
        // The conversation keeps its distance from what is going on, unless every row counts.
        if !activity.is_empty() && self.canvas.height() >= 16 {
            rows.push(String::new());
        }
        rows.push(activity);
        rows.extend(self.helping(now));
        let shown = self.shown_queue();
        for message in &self.queue[shown.clone()] {
            let is_selected = self.selected.as_ref() == Some(&message.submission);
            let line = fit(&one_line(&message.text), room.saturating_sub(8), look);
            let mark = if is_selected { look.accent(self.mark()) } else { " ".into() };
            let line = if is_selected { look.accent(&line) } else { line };
            rows.push(format!("{mark} {}  {line}", look.dim("queued")));
        }
        if self.queue.len() > shown.len() {
            rows.push(format!("  {}", look.dim(&format!("{} queued in all", self.queue.len()))));
        }
        // The menu lies over the conversation, so that this comes back as it was.
        let entries = self.entries();
        let selected = self.entry.unwrap_or(0).min(entries.len().saturating_sub(1));
        let most = (self.canvas.height() / 2).clamp(1, 8);
        let first = (selected + 1).saturating_sub(most);
        let menu = entries.iter().enumerate().skip(first).take(most).map(|(index, entry)| {
            let widest = entries.iter().map(|entry| entry.name.len()).max().unwrap_or(0);
            // In a narrow window the names have to say enough.
            let is_wide = room >= widest + 20;
            let gap = " ".repeat(if is_wide { widest + 2 - entry.name.len() } else { 0 });
            let about = if is_wide { fit(entry.about, room - widest - 2, look) } else { String::new() };
            let (mark, name) = if index == selected {
                (look.accent(self.mark()), look.accent(entry.name))
            } else {
                (" ".into(), entry.name.to_owned())
            };
            format!("{mark} {name}{gap}{}", look.dim(&about))
        });
        let mut menu = menu.collect::<Vec<_>>();
        if entries.len() > most {
            menu.push(format!("  {}", look.dim(&format!("{} more", entries.len() - most))));
        }
        let over = menu.len();
        rows.extend(menu);
        rows.push(self.rule());
        let most = (self.canvas.height() / 3).clamp(1, 12);
        let (text, (row, column)) = written(&self.editor, room, most);
        let above = rows.len();
        for (index, line) in text.into_iter().enumerate() {
            let mark = if index == 0 { look.accent(self.mark()) } else { " ".into() };
            rows.push(format!("{mark} {line}"));
        }
        if self.editor.is_empty() && self.is_idle && !self.scene.suggestion.is_empty() {
            let quotes = if look == Look::Plain { ["\"", "\""] } else { ["“", "”"] };
            let line = format!("Try {}{}{}", quotes[0], self.scene.suggestion, quotes[1]);
            rows[above] += &look.dim(&fit(&line, room, look));
        }
        rows.push(self.rule());
        rows.extend(self.footer(room));
        Panel { rows, over, cursor: Some((above + row, 2 + column)) }
    }

    /// The part of the queue that has room.
    fn shown_queue(&self) -> std::ops::Range<usize> {
        let most = (self.canvas.height() / 6).clamp(1, 4).min(self.queue.len());
        let first = self.selection().map_or(0, |selected| (selected + 1).saturating_sub(most));
        first..first + most
    }

    /// What is going on, if anything is.
    fn activity(&self, now: Instant) -> String {
        let Some(run) = &self.run else { return String::new() };
        let grant = run.control.grant();
        let seconds = now.saturating_duration_since(run.begun).as_secs();
        let phase = match &run.phase {
            _ if grant.stopped => "Stopping",
            _ if grant.paused => "Pausing once this step is finished",
            Phase::Thinking => "Thinking",
            Phase::Answering => "Answering",
            Phase::Checking => "Checking",
            Phase::Searching => "Searching the web",
            Phase::Choosing => "Looking for packages",
            Phase::Getting(what, done, None) => &format!("Downloading {what}, {done} MB"),
            Phase::Getting(what, done, Some(all)) => &format!("Downloading {what}, {done} of {all} MB"),
            Phase::Unpacking => "Unpacking",
            Phase::Building(what, done, all) => &format!("Compiling {what}, {done} of {all} files"),
            Phase::Compiling(language) => &format!("Compiling {language}"),
            Phase::Computing(language) => &format!("Running {language}"),
        };
        let mut parts = vec![duration(seconds)];
        // An ordinary answer has no budget that anybody would have to watch.
        if grant.persist || run.is_persistent {
            let (attempt, spent) = run.control.progress();
            parts.push(format!("attempt {attempt}"));
            parts.extend(screen::allowance(&grant, run.control.now(), run.control.requests(), spent));
        }
        let room = self.room().saturating_sub(6 + phase.len() + 3);
        let about = screen::flow(parts.iter().map(String::as_str), " · ", room).swap_remove(0);
        let separator = if self.look == Look::Plain { " - " } else { " · " };
        let about = if columns(&about) <= room { separator.to_owned() + &self.look.own(&about) } else { String::new() };
        // Only somebody who looks for it notices this.
        let face = self.look.face(seconds % 5 == 4);
        format!("{face} {}{}", fit(phase, self.room().saturating_sub(4), self.look), self.look.dim(&about))
    }

    /// Who helps with that and what they are doing, on a line of its own.
    fn helping(&self, now: Instant) -> Option<String> {
        let (helper, since) = self.run.as_ref()?.helper.as_ref()?;
        let line = format!("{helper} · {}", duration(now.saturating_duration_since(*since).as_secs()));
        Some(format!("  {}", self.look.dim(&fit(&self.look.own(&line), self.room().saturating_sub(4), self.look))))
    }

    /// The quiet lines at the bottom.
    fn footer(&self, room: usize) -> Vec<String> {
        let (look, scene) = (self.look, &self.scene);
        let lines = |parts: &[&str], most: usize| {
            let mut lines = screen::flow(parts.iter().copied(), " · ", room);
            lines.truncate(most);
            lines.into_iter().map(|line| fit(&look.own(&line), room, look)).collect::<Vec<_>>()
        };
        let state: Vec<&str> = scene.state.iter().map(String::as_str).collect();
        let keys: Vec<&str> = if self.selected.is_some() {
            vec!["Enter edit", "Ctrl+Enter send now", "Del remove", "Esc back"]
        } else if self.run.is_some() {
            let more = if look == Look::Plain { "Up queued messages" } else { "↑ queued messages" };
            let mut keys = vec!["Enter queue", "Ctrl+Enter send now", "Ctrl+C stop"];
            keys.extend((!self.queue.is_empty()).then_some(more));
            keys
        } else {
            scene.keys.map(|keys| keys.split(" · ").collect()).unwrap_or_default()
        };
        let mut rows: Vec<String> = match &self.remark {
            Some((remark, _)) => screen::flow(remark.split(' '), " ", room).into_iter().take(2).collect(),
            None => lines(&keys, 2).iter().map(|line| look.dim(line)).collect(),
        };
        if self.run.is_none() && self.selected.is_none() && (self.remark.is_none() || scene.is_strong) {
            let mut state = state;
            if keys.is_empty() && !state.is_empty() {
                state.push("/ for commands");
            }
            let style = |line: &String| if scene.is_strong { look.accent(line) } else { look.dim(line) };
            rows.extend(lines(&state, 2).iter().map(style));
        }
        let billing: Vec<&str> = scene.billing.iter().map(String::as_str).collect();
        if !billing.is_empty() {
            rows.extend(lines(&billing, 2).iter().map(|line| look.dim(line)));
        }
        rows.into_iter().map(|row| format!("  {row}")).collect()
    }

    fn dialog_panel(&self, dialog: &Dialog) -> Panel {
        let (look, room) = (self.look, self.room());
        let words = |text: &str| screen::flow(text.split(' '), " ", room);
        let choices: Vec<_> =
            dialog.choices.iter().enumerate().map(|(index, choice)| format!("{}. {choice}", index + 1)).collect();
        let widest = choices.iter().map(|choice| columns(choice.split(" · ").next().unwrap_or(""))).max().unwrap_or(0);
        // What is below the choices.
        let (mut rows, mut cursor) = (Vec::new(), None);
        if matches!(dialog.expects, Expects::Text | Expects::Secret) {
            if !choices.is_empty() {
                rows.push(String::new());
            }
            let mark = look.accent(self.mark());
            if dialog.expects == Expects::Secret {
                // How long it is says nothing about it, and somebody has to see that something has arrived.
                let dot = if look == Look::Plain { "*" } else { "•" };
                let dots = dialog.secret.chars().count().min(24).min(room);
                cursor = Some((rows.len(), 2 + dots));
                rows.push(format!("{mark} {}", dot.repeat(dots)));
            } else {
                let (text, (row, column)) = written(&dialog.line, room, 1);
                cursor = Some((rows.len() + row, 2 + column));
                rows.push(format!("{mark} {}", text.concat()));
            }
        }
        let mut end: Vec<String> =
            dialog.notes.iter().flat_map(|note| words(note)).map(|line| format!("  {line}")).collect();
        if !dialog.busy.is_empty() {
            end.extend(words(&dialog.busy).into_iter().map(|line| format!("  {}", look.accent(&line))));
        }
        let keys = match dialog.expects {
            Expects::Nothing => "Esc cancel",
            _ if !dialog.keys.is_empty() => &dialog.keys,
            Expects::Choice if dialog.choices.is_empty() => "Enter go on · Esc back",
            Expects::Choice if look == Look::Plain => "Up and down choose · Enter select · Esc back",
            Expects::Choice => "↑↓ choose · Enter select · Esc back",
            Expects::Text | Expects::Secret => "Enter confirm · Esc back",
        };
        if !end.is_empty() {
            end.push(String::new());
        }
        end.extend(
            screen::flow(keys.split(" · "), " · ", room).iter().map(|line| format!("  {}", look.dim(&look.own(line)))),
        );
        if !choices.is_empty() || !rows.is_empty() {
            end.insert(0, String::new());
        }
        let mut above = vec![self.rule()];
        above.extend(words(&dialog.heading).iter().map(|line| format!("  {}", look.bold(line))));
        let body: Vec<String> = dialog
            .body
            .iter()
            .flat_map(|line| words(line))
            .map(|line| if line.is_empty() { line } else { format!("  {}", look.dim(&line)) })
            .collect();
        // Whoever has to choose needs the choices most.
        let left = (self.canvas.height() - 1).saturating_sub(above.len() + 1 + rows.len() + end.len());
        let place = left.saturating_sub(choices.len());
        if body.len() <= place {
            above.extend(body);
        } else if choices.is_empty() || place > 0 {
            // Nobody should agree to something without knowing that there is more to read.
            above.extend(body.into_iter().take(place.saturating_sub(1)));
            above.push(format!("  {}", look.accent(&fit("A larger window shows more.", room, look))));
        }
        above.push(String::new());
        let most = left.clamp(1, choices.len().max(1));
        let first = (dialog.selected + 1).saturating_sub(most);
        let shown = choices.iter().enumerate().skip(first).take(most);
        above.extend(shown.map(|(index, choice)| self.choice(choice, index == dialog.selected, widest)));
        let cursor = cursor.map(|(row, column)| (above.len() + row, column));
        above.extend(rows);
        above.extend(end);
        // What usually is there takes this much, and the rest comes back when the panel closes.
        let usual = self.panel(Instant::now()).rows.len();
        let over = if dialog.is_beside { 0 } else { above.len().saturating_sub(usual) };
        Panel { rows: above, over, cursor }
    }

    /// The commands that begin with what is written.
    fn entries(&self) -> Vec<Entry> {
        let text = self.editor.text();
        if self.entry.is_none() || self.selected.is_some() || !text.starts_with('/') || text.contains('\n') {
            return Vec::new();
        }
        self.scene.menu.iter().filter(|entry| entry.name.starts_with(text)).copied().collect()
    }

    fn give_back(&mut self, text: String) {
        let there = self.draft();
        (self.selected, self.is_meant) = (None, false);
        // Several can come back one after the other. They are older than what is being written, and stay in their order. A
        // command would only be a part of a message then, so it is left out.
        let earlier = std::mem::take(&mut self.returned);
        let is_command = crate::chat::words(&earlier).is_empty();
        let rest = there.strip_prefix(&*earlier);
        let rest = rest.filter(|rest| rest.is_empty() || !is_command && rest.starts_with('\n'));
        // A command would only be a part of a message there.
        let (returned, all) = match (crate::chat::words(&text), rest) {
            _ if there.trim().is_empty() => (text.clone(), text),
            ("", _) => (earlier, there),
            (words, Some(_)) if is_command => (words.to_owned(), words.to_owned()),
            (words, Some(rest)) => (format!("{earlier}\n{words}"), format!("{earlier}\n{words}{rest}")),
            (words, None) => (words.to_owned(), format!("{words}\n{there}")),
        };
        self.returned = returned;
        self.editor.set(all);
    }

    fn remember(&mut self, text: String) {
        // Somebody can have pasted a key into the wrong place. Then nothing here keeps it.
        if text.trim().is_empty() || has_key(&text) || self.earlier.back() == Some(&text) {
            return;
        }
        if self.earlier.len() == RECALLED {
            self.earlier.pop_front();
        }
        self.earlier.push_back(text);
    }

    fn recall(&mut self, back: bool) {
        let next = match &self.recalled {
            None if back => self.earlier.len().checked_sub(1),
            None => None,
            Some((0, _)) if back => None,
            Some((index, _)) => Some(if back { index - 1 } else { index + 1 }),
        };
        let Some(next) = next else { return };
        let draft = match self.recalled.take() {
            Some((_, draft)) => draft,
            None => self.editor.take(),
        };
        match self.earlier.get(next) {
            Some(text) => {
                self.editor.set(text.clone());
                self.recalled = Some((next, draft));
            }
            None => self.editor.set(draft),
        }
    }

    fn key(&mut self, key: Key, held: Held, burst: Burst) -> Vec<Act> {
        self.is_changed = true;
        if self.is_over {
            return Vec::new();
        }
        if let Some(dialog) = &mut self.dialog {
            return dialog.key(key, held, burst).into_iter().collect();
        }
        if let Some((until, why)) = self.slipped.take()
            && Instant::now() < until
            && (key == Key::Enter || why == GONE && matches!(key, Key::Delete | Key::Backspace))
        {
            // Holding a key down is one key for as long as it lasts.
            self.slipped = Some((Instant::now() + REPEAT, why));
            self.remark = Some((why.to_owned(), Instant::now() + REMARK));
            return Vec::new();
        }
        if let Some(selected) = self.selection()
            && let Some(acts) = self.queue_key(key, held, selected)
        {
            return acts;
        }
        if key != Key::Enter {
            self.remark = None;
        }
        let entries = self.entries();
        let entry = self.entry.unwrap_or(0).min(entries.len().saturating_sub(1));
        let columns = self.room();
        let is_word = held.ctrl || held.alt;
        let before = self.editor.changes();
        let shown = self.recalled.as_ref().map(|(index, _)| *index);
        match key {
            Key::Enter => return self.enter(held, burst, entries.get(entry).copied()).into_iter().collect(),
            Key::Up if entries.len() > 1 => self.entry = Some(entry.checked_sub(1).unwrap_or(entries.len() - 1)),
            Key::Down if entries.len() > 1 => self.entry = Some((entry + 1) % entries.len()),
            Key::Up => {
                if !self.editor.vertically(false, columns) {
                    if self.recalled.is_none()
                        && let Some(last) = self.queue.last()
                    {
                        self.selected = Some(last.submission.clone());
                    } else {
                        self.recall(true);
                    }
                }
            }
            Key::Down => {
                if !self.editor.vertically(true, columns) {
                    self.recall(false);
                }
            }
            Key::Tab => match entries.get(entry) {
                Some(entry) => self.editor.set(entry.name.to_owned() + if entry.takes_text { " " } else { "" }),
                // In a table or in code it matters, and it is text like any other.
                None => {
                    let text = self.editor.text();
                    let is_command = text.strip_prefix('/').is_some_and(|name| !name.contains(['/', ' ', '\t', '\n']));
                    if !is_command {
                        self.editor.insert("\t");
                    }
                }
            },
            Key::Escape => self.entry = None,
            Key::Backspace if is_word => self.editor.delete_word(),
            Key::Backspace => self.editor.backspace(),
            Key::Delete => self.editor.delete(),
            Key::Left if is_word => self.editor.word_left(),
            Key::Left => self.editor.left(),
            Key::Right if is_word => self.editor.word_right(),
            Key::Right => self.editor.right(),
            Key::Home => self.editor.home(),
            Key::End => self.editor.end(),
            Key::Char(letter) if held.ctrl => match letter {
                'a' => self.editor.home(),
                'e' => self.editor.end(),
                'b' => self.editor.left(),
                'f' => self.editor.right(),
                'u' => self.editor.delete_to_start(),
                'k' => self.editor.delete_to_end(),
                'w' => self.editor.delete_word(),
                'j' => self.editor.insert("\n"),
                'l' => self.is_dirty = true,
                // The traditional ends of input.
                'd' | 'z' if self.editor.is_empty() => {
                    return vec![Act::Say { text: "/quit".into(), now: false, during: None }];
                }
                _ => {}
            },
            Key::Char(_) if held.alt => {}
            Key::Char(character) => self.editor.insert(character.encode_utf8(&mut [0; 4])),
        }
        if self.editor.changes() != before {
            (self.entry, self.is_meant) = (Some(0), false);
            if shown.is_some() && shown == self.recalled.as_ref().map(|(index, _)| *index) {
                // Something new comes out of what was there before. The up arrow still finds what it has replaced.
                let draft = self.recalled.take().map(|(_, draft)| draft);
                self.remember(draft.unwrap_or_default());
            }
        }
        Vec::new()
    }

    fn enter(&mut self, held: Held, burst: Burst, entry: Option<Entry>) -> Option<Act> {
        // A single line that comes with its end is what somebody wants to say. Several of them are a paste, and nobody
        // has read that yet. A line ending inside of a paste can look like Ctrl and Enter.
        let text = self.editor.text();
        let is_command = self.scene.menu.iter().any(|entry| text.split(' ').next() == Some(entry.name));
        let is_paste = burst.is_paste || text.contains('\n') && burst.is_pressed;
        let is_pasted = is_paste || burst.goes_on && !is_command || held.ctrl && burst.is_pressed;
        if held.shift || held.alt || is_pasted {
            if burst.goes_on || !burst.is_paste {
                self.editor.insert("\n");
            }
            return None;
        }
        // A whole command means itself, even if there is a longer one, unless somebody has gone to that.
        let is_chosen = |entry: &Entry| self.entry != Some(0) || entry.name == text || !crate::chat::is_command(text);
        if let Some(entry) = entry.filter(is_chosen) {
            if entry.takes_text {
                self.editor.set(format!("{} ", entry.name));
                return None;
            }
            self.editor.set(entry.name.to_owned());
        }
        if self.editor.text().trim().is_empty() {
            // Whoever has emptied a message to get rid of it goes on with what was there before.
            self.return_draft(None);
            return None;
        }
        let during = self.during();
        if holds_key(self.editor.text()) && !self.is_meant {
            let text = self.editor.text().trim();
            let after = ["/login", "/account"].iter().find_map(|name| text.strip_prefix(name));
            let is_only_a_key = after.unwrap_or(text).trim().chars().all(|character| character.is_ascii_graphic());
            if is_only_a_key && (after.is_some() || self.scene.is_unconnected) {
                // The panel takes it without showing it, and here it must not stay.
                drop(Zeroizing::new(self.editor.take()));
                self.remark = Some((MISPLACED.to_owned(), Instant::now() + REMARK));
                return Some(Act::Say { text: "/login".into(), now: false, during });
            }
            self.is_meant = true;
            self.remark = Some((KEY.to_owned(), Instant::now() + REMARK));
            return None;
        }
        let text = self.editor.take().trim_end_matches('\n').to_owned();
        (self.entry, self.remark, self.is_meant) = (Some(0), None, false);
        let draft = self.recalled.take().map(|(_, draft)| draft).filter(|draft| !draft.trim().is_empty());
        self.return_draft(draft);
        self.remember(text.clone());
        // Nobody who has asked something needs an example. What comes next says whether that is so.
        self.scene.suggestion.clear();
        Some(Act::Say { text, now: held.ctrl, during })
    }

    /// The question that somebody has in front of them. It can have ended a moment ago, and the next one begins.
    fn during(&self) -> Option<u64> {
        (!self.is_idle).then_some(self.begun)
    }

    /// What a key means while a queued message is selected. Any other one goes on writing.
    fn queue_key(&mut self, key: Key, held: Held, selected: usize) -> Option<Vec<Act>> {
        let during = self.during();
        let about = |how| vec![Act::Queued(self.queue[selected].submission.clone(), how, during)];
        let acts = match key {
            Key::Enter if held.ctrl => about(Move::Promote),
            Key::Enter => about(Move::Edit),
            Key::Delete | Key::Backspace => about(Move::Remove),
            Key::Up => {
                self.selected = Some(self.queue[selected.saturating_sub(1)].submission.clone());
                return Some(Vec::new());
            }
            Key::Down if selected + 1 < self.queue.len() => {
                self.selected = Some(self.queue[selected + 1].submission.clone());
                return Some(Vec::new());
            }
            Key::Down | Key::Escape => Vec::new(),
            _ => {
                self.selected = None;
                return None;
            }
        };
        // Whoever removes one may want to remove the next one, too.
        let next = self.queue.get(selected + 1).or_else(|| self.queue.get(selected.checked_sub(1)?));
        self.selected =
            next.filter(|_| matches!(key, Key::Delete | Key::Backspace)).map(|next| next.submission.clone());
        Some(acts)
    }
}

impl Dialog {
    fn key(&mut self, key: Key, held: Held, burst: Burst) -> Option<Act> {
        if self.expects == Expects::Nothing {
            // Whatever is going on can be cancelled, and nobody can mean anything else yet.
            return (key == Key::Escape).then_some(Act::Interrupt);
        }
        let last = self.choices.len().saturating_sub(1);
        let is_secret = self.expects == Expects::Secret;
        let is_text = self.expects == Expects::Text;
        let answer = match key {
            Key::Escape => Typed::Back,
            Key::Enter if burst.goes_on || burst.is_paste => {
                // Several lines are not one answer. Whoever asked says so.
                if burst.goes_on {
                    self.insert('\n');
                }
                return None;
            }
            Key::Enter if self.is_astray => {
                self.is_astray = false;
                let what =
                    if self.choices.is_empty() { "Enter goes on" } else { "The arrow keys choose, and Enter selects" };
                self.notes = vec![format!("Nothing can be typed here. {what}.")];
                return None;
            }
            Key::Enter if is_secret => Typed::Line(std::mem::take(&mut self.secret)),
            Key::Enter if is_text && !self.line.is_empty() => Typed::Line(self.line.take().into()),
            Key::Enter if self.choices.is_empty() => Typed::Line(Zeroizing::default()),
            Key::Enter => Typed::Line((self.selected + 1).to_string().into()),
            Key::Up | Key::Down if !self.choices.is_empty() => {
                let next =
                    if key == Key::Up { self.selected.checked_sub(1).unwrap_or(last) } else { self.selected + 1 };
                self.selected = if next > last { 0 } else { next };
                return None;
            }
            Key::Tab if !self.choices.is_empty() => {
                self.selected = if self.selected == last { 0 } else { self.selected + 1 };
                return None;
            }
            Key::Char(digit @ '1'..='9')
                if !is_secret
                    && !burst.is_pressed
                    && self.line.is_empty()
                    && (digit as usize - '1' as usize) < self.choices.len() =>
            {
                self.selected = digit as usize - '1' as usize;
                return None;
            }
            Key::Char(character) if !held.ctrl && !held.alt => {
                self.insert(character);
                return None;
            }
            Key::Char('u') if held.ctrl => {
                self.forget();
                return None;
            }
            Key::Backspace if is_secret => {
                self.secret.pop();
                return None;
            }
            _ if is_text => {
                match key {
                    Key::Backspace if held.ctrl => self.line.delete_word(),
                    Key::Backspace => self.line.backspace(),
                    Key::Delete => self.line.delete(),
                    Key::Left => self.line.left(),
                    Key::Right => self.line.right(),
                    Key::Home => self.line.home(),
                    Key::End => self.line.end(),
                    _ => {}
                }
                return None;
            }
            _ => return None,
        };
        self.forget();
        self.notes.clear();
        self.expects = Expects::Nothing;
        Some(Act::Answer(answer))
    }

    fn insert(&mut self, character: char) {
        match self.expects {
            // More than this is no key, and it would have to move to another place.
            Expects::Secret if self.secret.len() + character.len_utf8() <= self.secret.capacity() => {
                self.secret.push(character);
            }
            Expects::Text => self.line.insert(character.encode_utf8(&mut [0; 4])),
            Expects::Choice => self.is_astray = true,
            _ => {}
        }
    }

    fn forget(&mut self) {
        self.is_astray = false;
        drop(Zeroizing::new(self.line.take()));
        self.secret = Zeroizing::new(String::with_capacity(SECRET));
    }
}

/// The rows of a text around the cursor, and where that is in them.
fn written(editor: &Editor, room: usize, most: usize) -> (Vec<String>, (usize, usize)) {
    let layout = editor.layout(room);
    let first = (layout.cursor.0 + 1).saturating_sub(most);
    let rows = layout.rows.iter().skip(first).take(most).map(|row| {
        let mut out = String::new();
        for character in editor.text()[row.clone()].chars() {
            match character {
                '\t' => out.push_str("    "),
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
                character if character.is_control() => out.push('?'),
                character => out.push(character),
            }
        }
        out
    });
    (rows.collect(), (layout.cursor.0 - first, layout.cursor.1))
}

fn one_line(text: &str) -> String {
    screen::escape(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn columns(text: &str) -> usize {
    edit::clusters(text).map(|(_, cluster)| edit::width(cluster)).sum()
}

/// As much of the beginning as there is room for.
fn fit(text: &str, room: usize, look: Look) -> String {
    if columns(text) <= room {
        return text.to_owned();
    }
    let end = if look == Look::Plain { "..." } else { "…" };
    let mut left = room.saturating_sub(end.chars().count());
    let kept = edit::clusters(text).take_while(|(_, cluster)| {
        let fits = edit::width(cluster) <= left;
        left = left.saturating_sub(edit::width(cluster));
        fits
    });
    kept.map(|(_, cluster)| cluster).collect::<String>() + end
}

fn duration(seconds: u64) -> String {
    if seconds < 60 { format!("{seconds} s") } else { format!("{} min {} s", seconds / 60, seconds % 60) }
}
