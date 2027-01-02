//! Text for people: safe to print, and free of decoration unless a terminal asked for it.

use std::fmt::Write;
use std::path::Path;
use std::time::Instant;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::engine::{Draft, Limits, Outcome};
use crate::os::{self, Cursor};
use crate::price::dollars;
use crate::provider::Vendor;
use crate::store::Spent;
use crate::turn::{Bound, Grant, Reason};

/// How a terminal is decorated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// No styling, and no decoration beyond ASCII. Some terminals would draw that wider than it is.
    Plain,
    Dark,
    Light,
}

/// Ends all styling.
pub const RESET: &str = "\x1b[0m";

/// What a part of the conversation is, for whoever gives it a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// The words of a person and the ground below them.
    Said,
    /// A program and the ground below it, and what it is written in.
    Code,
    Label,
    /// Lines that are new, that are gone, and what stands before them.
    New,
    Gone,
    NewMark,
    GoneMark,
    Same,
    Title,
    Section,
    Bold,
    Italic,
    Underline,
    /// Code within a line.
    Inline,
    Quote,
    /// What stands in front of every row of that, as it is.
    Edge,
    /// What a point in a list begins with.
    Mark,
    Quiet,
    /// Something has not come to what it was for.
    Trouble,
    Keyword,
    Text,
    Number,
    Remark,
}

impl Ink {
    /// The heading at this depth, if it is not the title.
    pub fn heading(depth: usize) -> Self {
        if depth == 2 { Self::Section } else { Self::Bold }
    }
}

/// Whether a terminal that could show more than lines is asked to. Some screen readers follow lines better.
pub fn is_live() -> bool {
    let set = |name| std::env::var(name).unwrap_or_default();
    let theme = set("LEMMA_THEME");
    let is_quiet = theme.split(' ').any(|word| matches!(word, "plain" | "lines"));
    !is_quiet && set("TERM") != "dumb" && os::styles() && !os::wide_blocks()
}

impl Look {
    pub fn detect() -> Self {
        Self::choose(|name| std::env::var(name).ok(), os::styles(), os::wide_blocks())
    }

    fn choose(variable: impl Fn(&str) -> Option<String>, styles: bool, wide_blocks: bool) -> Self {
        let set = |name| variable(name).filter(|value| !value.is_empty());
        let theme = set("LEMMA_THEME");
        let plain = theme.as_deref() == Some("plain") || set("TERM").as_deref() == Some("dumb");
        if plain || !styles || wide_blocks || set("NO_COLOR").is_some() {
            return Self::Plain;
        }
        match theme.as_deref().map(|theme| theme.trim_start_matches("lines").trim()) {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            // Several terminals describe themselves as "foreground;background".
            _ => match set("COLORFGBG").as_deref().and_then(|colors| colors.rsplit(';').next()) {
                Some("7" | "15") => Self::Light,
                _ => Self::Dark,
            },
        }
    }

    pub fn dim(self, text: &str) -> String {
        self.styled(self.quiet(), text)
    }

    /// The styling of what somebody only sometimes looks for. Some terminals make faint text darker whatever is behind
    /// it, and on a light background that would stand out.
    pub fn quiet(self) -> &'static str {
        if self == Self::Light { "38;2;110;110;118" } else { "2" }
    }

    pub fn bold(self, text: &str) -> String {
        self.styled("1", text)
    }

    /// What somebody should see first.
    pub fn accent(self, text: &str) -> String {
        match self.lavender() {
            Some(lavender) => self.styled(&format!("38;2;{lavender}"), text),
            None => text.to_owned(),
        }
    }

    /// The face of the mark in a single row. It is five columns wide.
    pub fn face(self, is_blinking: bool) -> String {
        let eyes = if is_blinking { "- -" } else { "^ ^" };
        match self.lavender() {
            Some(lavender) => self.styled(&format!("38;2;12;12;13;48;2;{lavender}"), &format!(" {eyes} ")),
            None => format!("[{eyes}]"),
        }
    }

    /// What the terminal has to be told for this. A ground always comes with the color of its letters, because nobody knows for
    /// sure what the terminal would take. New and gone are lavender and amber, which everybody can tell apart.
    pub fn ink(self, ink: Ink) -> &'static str {
        let (dark, light) = match ink {
            Ink::Said => ("\x1b[38;2;232;229;242;48;2;49;46;62m", "\x1b[38;2;40;36;56;48;2;236;232;249m"),
            Ink::Code => ("\x1b[38;2;222;220;230;48;2;30;29;37m", "\x1b[38;2;44;42;54;48;2;245;244;249m"),
            Ink::Label => ("\x1b[38;2;140;135;160;48;2;30;29;37m", "\x1b[38;2;120;114;140;48;2;245;244;249m"),
            Ink::New => ("\x1b[38;2;228;222;252;48;2;44;38;70m", "\x1b[38;2;46;34;92;48;2;229;222;253m"),
            Ink::Gone => ("\x1b[38;2;250;224;190;48;2;62;42;20m", "\x1b[38;2;92;50;4;48;2;253;233;205m"),
            Ink::NewMark => ("\x1b[38;2;199;184;247;48;2;44;38;70m", "\x1b[38;2;112;84;208;48;2;229;222;253m"),
            Ink::GoneMark => ("\x1b[38;2;240;176;96;48;2;62;42;20m", "\x1b[38;2;176;96;8;48;2;253;233;205m"),
            Ink::Same => ("\x1b[38;2;170;167;182m", "\x1b[38;2;96;92;110m"),
            Ink::Title => ("\x1b[1;4;38;2;199;184;247m", "\x1b[1;4;38;2;139;116;224m"),
            Ink::Section => ("\x1b[1;38;2;199;184;247m", "\x1b[1;38;2;139;116;224m"),
            // Many terminals make these letters brighter and not thicker, and on a light ground that would be less than the others.
            Ink::Bold => ("\x1b[1m", "\x1b[1;38;2;18;14;34m"),
            Ink::Italic => ("\x1b[3m", "\x1b[3m"),
            Ink::Underline => ("\x1b[4m", "\x1b[4m"),
            Ink::Inline => ("\x1b[38;2;222;213;250;48;2;44;42;56m", "\x1b[38;2;78;58;160;48;2;240;237;250m"),
            Ink::Quote => ("\x1b[3m", "\x1b[3m"),
            Ink::Edge => ("\x1b[38;2;199;184;247m│ \x1b[0m", "\x1b[38;2;139;116;224m│ \x1b[0m"),
            Ink::Mark => ("\x1b[38;2;199;184;247m", "\x1b[38;2;139;116;224m"),
            Ink::Quiet => ("\x1b[2m", "\x1b[38;2;110;110;118m"),
            Ink::Trouble => ("\x1b[38;2;224;168;100m", "\x1b[38;2;168;92;8m"),
            Ink::Keyword => ("\x1b[38;2;190;172;250m", "\x1b[38;2;108;80;204m"),
            Ink::Text => ("\x1b[38;2;226;196;150m", "\x1b[38;2;150;88;16m"),
            Ink::Number => ("\x1b[38;2;150;194;232m", "\x1b[38;2;24;100;160m"),
            Ink::Remark => ("\x1b[38;2;134;130;150m", "\x1b[38;2;124;120;138m"),
        };
        match self {
            Self::Plain => "",
            Self::Dark => dark,
            Self::Light => light,
        }
    }

    fn lavender(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Dark => Some("199;184;247"),
            // The same hue, dark enough for a light background.
            Self::Light => Some("139;116;224"),
        }
    }

    /// Lemma's own words, with separators that this look allows.
    pub fn own(self, text: &str) -> String {
        if self == Self::Plain { text.replace(" · ", " - ") } else { text.to_owned() }
    }

    /// What somebody has done, in one line: first who that was, then quietly what, unless it has come to nothing.
    pub fn activity(self, line: &str, is_fine: bool) -> String {
        if self == Self::Plain {
            return line.to_owned();
        }
        let who = ["Files", "Python", "C++", "CaDiCaL", "Lean"].into_iter().find(|who| line.starts_with(who));
        let (who, rest) = line.split_at(who.map_or(0, str::len));
        let rest = if is_fine { self.dim(rest) } else { format!("{}{rest}{RESET}", self.ink(Ink::Trouble)) };
        if who.is_empty() { rest } else { format!("{}{who}{RESET}{rest}", self.ink(Ink::Mark)) }
    }

    fn styled(self, code: &str, text: &str) -> String {
        if self == Self::Plain { text.to_owned() } else { format!("\x1b[{code}m{text}\x1b[0m") }
    }

    /// The three rows of the mark, each nine columns wide.
    pub fn mark(self) -> [String; 3] {
        let Some(lavender) = self.lavender() else {
            return ["=========", " [ ^ ^ ] ", "========="].map(str::to_owned);
        };
        let bar = |block: &str| self.styled(&format!("38;2;{lavender}"), &block.repeat(9));
        let face = self.styled(&format!("38;2;12;12;13;48;2;{lavender}"), "  ^ ^  ");
        [bar("▀"), format!(" {face} "), bar("▄")]
    }

    /// The opening of a conversation. The mark gives way before any text has to wrap, and what follows a point in the
    /// state before that.
    pub fn header(self, state: &str, directory: &str, columns: usize) -> String {
        const MARK: usize = 11;
        let version = env!("CARGO_PKG_VERSION");
        let directory = escape(directory);
        // The last column stays free, because some terminals wrap as soon as it is filled.
        let columns = columns.saturating_sub(1).max(1);
        let title = format!("Lemma CLI {version}").width();
        let answers = escape(state.split(" · ").next().unwrap_or_default()).width();
        let with_mark = columns >= MARK + title.max(answers).max(24);
        let room = if with_mark { columns - MARK } else { columns };
        let state = self.own(&flow(state.split(" · "), " · ", room).swap_remove(0));
        let ellipsis = if self == Self::Plain { "..." } else { "…" };
        let lines = [
            if title <= room {
                format!("{} {}", self.bold("Lemma CLI"), self.dim(version))
            } else {
                self.bold(&start_of("Lemma CLI", room))
            },
            start_of(&state, room),
            self.dim(&end_of(&directory, room, ellipsis)),
        ];
        let rows = lines.iter().zip(self.mark());
        rows.map(|(line, row)| if with_mark { format!("{row}  {line}\n") } else { format!("{line}\n") }).collect()
    }
}

/// As much of the start as fits.
fn start_of(text: &str, columns: usize) -> String {
    let mut width = 0;
    text.chars()
        .take_while(|character| {
            width += character.width().unwrap_or(0);
            width <= columns
        })
        .collect()
}

/// The end of a path says most about where you are, so the beginning is what goes.
fn end_of(path: &str, columns: usize, ellipsis: &str) -> String {
    if path.width() <= columns {
        return path.to_owned();
    }
    let mut width = ellipsis.width();
    let kept: Vec<char> = path
        .chars()
        .rev()
        .take_while(|character| {
            width += character.width().unwrap_or(0);
            width <= columns
        })
        .collect();
    let kept = kept.iter().rev().skip_while(|character| character.width() == Some(0));
    start_of(ellipsis, columns).chars().chain(kept.copied()).collect()
}

/// Makes control characters visible, so that no text can steer the terminal. Holds state because a stream may
/// split a line ending.
#[derive(Default)]
pub struct Escaper {
    carriage_return: bool,
}

impl Escaper {
    pub fn push(&mut self, text: &str, out: &mut String) {
        for character in text.chars() {
            if std::mem::take(&mut self.carriage_return) && character != '\n' {
                out.push_str("\\r");
            }
            match character {
                '\n' | '\t' => out.push(character),
                '\r' => self.carriage_return = true,
                // These can make text read differently from what it is.
                '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
                    let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
                }
                _ if character.is_control() => {
                    let _ = write!(out, "\\x{:02x}", u32::from(character));
                }
                _ => out.push(character),
            }
        }
    }
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    Escaper::default().push(text, &mut out);
    out
}

/// Writes out what a terminal shows as nothing at all, so that a program is what it looks like.
pub fn visible(text: &str) -> String {
    let is_unseen = |character: char| {
        matches!(character, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{2028}' | '\u{2029}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    };
    let mut shown = String::new();
    for character in text.chars() {
        match is_unseen(character) {
            true => shown.extend(character.escape_unicode()),
            false => shown.push(character),
        }
    }
    shown
}

/// All of it in one line, for what others have written and Lemma says in a line of its own. With line breaks of theirs it could look
/// like several.
pub fn flat(text: &str) -> String {
    visible(&escape(&text.split_whitespace().collect::<Vec<_>>().join(" ")))
}

/// What an accepted check says about an answer that cites it. An answer can say much more than that.
pub fn nothing_else(claims: &str) -> String {
    format!("Only this was checked, and not whether the answer follows from it: {}", flat(claims))
}

/// Whether this can stand in a line with others exactly as it is.
pub fn is_label(text: &str) -> bool {
    (1..=40).contains(&text.trim().width()) && !text.contains(['\n', '\t']) && escape(text) == text
}

/// What to tell a person about how a run ended. A plain answer needs no comment.
pub fn ending(outcome: &Outcome, vendor: Option<Vendor>, place: Place) -> Option<String> {
    let mut ended = ended(outcome.reason, outcome.code.as_deref(), outcome.detail.as_deref(), vendor, place);
    if let (Some(ended), Some(claims)) = (&mut ended, &outcome.claims) {
        *ended += &format!(" {}", nothing_else(claims));
    }
    if let Some(overrun) = overrun(outcome) {
        // The limit itself does not have to be reached then.
        let earlier = ended.filter(|_| outcome.reason != Reason::Limit(Bound::Cost)).map(|ended| ended + " ");
        ended = Some(earlier.unwrap_or_default() + &overrun);
    }
    if outcome.is_open { ended } else { with_open(ended, outcome.unaddressed) }
}

/// Says that a request was dearer than anybody could have expected, if it was.
pub fn overrun(outcome: &Outcome) -> Option<String> {
    let why = "the last request has cost more than Lemma had reserved for it.";
    let text = match outcome.reason {
        Reason::Limit(Bound::Cost) => format!("Nothing more was sent, because {why}"),
        _ => why.replacen('t', "T", 1),
    };
    let all = outcome.cost.map(|cost| format!(" This question has cost {} so far.", dollars(cost, true)));
    outcome.is_overrun.then(|| text + &all.unwrap_or_default())
}

/// Also says that something which the user has added is still open.
pub fn with_open(ended: Option<String>, unaddressed: u32) -> Option<String> {
    if unaddressed == 0 {
        return ended;
    }
    let left = format!("The model has not said how it deals with {}.", count(unaddressed.into(), "addition"));
    Some(ended.map_or(left.clone(), |ended| format!("{ended} {left}")))
}

/// What to say when a new window begins.
pub const ROLLED: &str = "From here on the model works with a record of this conversation. Nothing was deleted.";

/// What to say when a model gets no tools for one reply.
pub const WITHHELD: &str = "The last replies brought nothing new, so the next one has to do without tools.";

pub fn ended(
    reason: Reason,
    code: Option<&str>,
    detail: Option<&str>,
    vendor: Option<Vendor>,
    place: Place,
) -> Option<String> {
    let code = || code.unwrap_or("unknown");
    Some(match reason {
        Reason::Answered => return None,
        Reason::Supported => "The answer cites an accepted check.".into(),
        Reason::Unverified if code() == "candidate" => "Not verified: the model itself calls this a candidate.".into(),
        Reason::Unverified => "Not verified: the check rejected this attempt.".into(),
        Reason::Partial => "Partly settled: the model says that the rest is still open.".into(),
        Reason::Blocked if code() == "reported" => {
            "Blocked: the model says that something stands in the way that it cannot remove.".into()
        }
        Reason::Blocked if code() == "no_progress" => {
            "Ended: the model kept notes or called tools again and again without getting any further.".into()
        }
        Reason::Blocked => "Ended: another attempt would not have added anything new.".into(),
        Reason::Stopped => "Stopped.".into(),
        Reason::Limit(Bound::Time) => "Time limit reached.".into(),
        Reason::Limit(Bound::Requests) => "Request limit reached.".into(),
        Reason::Limit(Bound::Cost) => "Cost limit reached: another request could have gone beyond it.".into(),
        Reason::Refused => "The model declined to answer.".into(),
        Reason::Incomplete if code() == "empty_response" => "The model sent no text. Ask again.".into(),
        Reason::Incomplete if code() == "max_output_tokens" => {
            "The reply was cut short because it reached the most that this model may write at once.".into()
        }
        Reason::Incomplete if code() == "context_length_exceeded" => {
            "The reply was cut short because this conversation is as long as the model can read.".into()
        }
        Reason::Incomplete if code() == "reasoning_deadline_exceeded" => {
            let name = vendor.map_or("the provider", |vendor| vendor.facts().name);
            format!("{name}'s time for this question is over, and there is no answer yet.")
        }
        Reason::Incomplete => {
            let more = detail.filter(|_| code() == "unknown").map(|detail| format!(", {detail}")).unwrap_or_default();
            format!("The reply was cut short ({}{more}).", code())
        }
        Reason::Interrupted | Reason::Paused | Reason::Failed => failure(code(), detail, vendor, place),
    })
}

/// For example `4 requests, 2 checks, 2 attempts, $0.0312`.
pub fn work(outcome: &Outcome) -> String {
    let work = [(outcome.requests, "request"), (outcome.checks, "check"), (outcome.attempts, "attempt")];
    let mut parts = work.map(|(number, what)| count(number.into(), what)).to_vec();
    if outcome.helped > 0 {
        parts[0] += &format!(" ({} by helpers)", outcome.helped);
    }
    parts.extend(outcome.cost.filter(|cost| *cost > 0).map(|cost| dollars(cost, true)));
    parts.join(", ")
}

/// What to say about work that is there although there is no answer.
pub fn drafted(draft: Draft) -> String {
    let Draft { attempt, is_whole, .. } = draft;
    if is_whole {
        format!("Attempt {attempt} was finished before that, but it is not an answer yet.")
    } else {
        format!("Attempt {attempt} was not finished, but some of its work is there.")
    }
}

/// Why there is no limit in dollars although somebody could expect one.
pub fn no_dollars(code: &str) -> &'static str {
    match code {
        "cost_of_plan" => "A plan has no price for each request, so there is no limit in dollars.",
        "prices_outdated" => "The prices that Lemma knows are too old for a limit in dollars.",
        _ => "Lemma does not know what this model costs, so there is no limit in dollars.",
    }
}

/// What to say once saved conversations have been brought up to date.
pub fn kept(copy: &Path) -> String {
    format!(
        "Your saved conversations now have the form that this version of Lemma needs, and earlier versions cannot read \
            them any more. How they were before is kept in {}.",
        escape(&copy.display().to_string())
    )
}

/// Why nothing is searched for in a conversation although somebody could expect it.
pub fn no_web(code: &str) -> &'static str {
    match code {
        "web_sealed" => {
            "What was said here before was not meant for a search. /web live asks you whether it can be used, and \
                /research asks something without it."
        }
        "web_native" => "OpenAI's own persistent reasoning does not search the web here.",
        "web_uncapped" => {
            "Nobody can say what a search costs at most, so there is none for a question with a limit in dollars. \
                /limits $off drops that limit."
        }
        "web_not_cached" => "There is only live search here, and you have asked for less. /web live allows it.",
        _ => "This model or account has no web search that Lemma can use.",
    }
}

/// What to say if nobody knows how a request has ended and the provider can go on with it for a day.
pub const NOT_CONFIRMED: &str = "The connection is closed, but OpenAI does not confirm that it has stopped, so the last \
    request can still cost something.";

/// For example `15 minutes`, `24 requests` and `$2.00`.
pub fn limits(limits: &Limits) -> Vec<String> {
    let mut parts: Vec<String> = limits.time.map(|time| time_of(time.as_secs())).into_iter().collect();
    parts.extend(limits.requests.map(|requests| count(requests.into(), "request")));
    parts.extend(limits.cost.map(|cost| dollars(cost, false)));
    parts
}

/// Whichever of these comes first.
pub fn either(parts: &[String]) -> String {
    match parts {
        [parts @ .., last] if !parts.is_empty() => format!("{} or {last}", parts.join(", ")),
        parts => parts.concat(),
    }
}

/// What a run has used of what it may use, as far as there are limits.
pub fn allowance(grant: &Grant, now: Instant, requests: u32, spent: i64) -> Vec<String> {
    let mut parts = match grant.requests {
        Some(most) => vec![format!("request {requests} of {most}")],
        None => vec![format!("request {requests}")],
    };
    parts.extend(grant.deadline.map(|deadline| {
        let left = deadline.saturating_duration_since(now).as_secs();
        // Nobody needs the seconds before there are only few of them.
        format!("{} left", time_of(if left >= 120 { left / 60 * 60 } else { left }))
    }));
    parts.extend(grant.cost.map(|cost| format!("{} of {}", dollars(spent, true), dollars(cost, false))));
    parts
}

pub fn time_of(seconds: u64) -> String {
    let (number, unit) = match seconds {
        seconds if seconds > 0 && seconds.is_multiple_of(3_600) => (seconds / 3_600, "hour"),
        seconds if seconds > 0 && seconds.is_multiple_of(60) => (seconds / 60, "minute"),
        seconds => (seconds, "second"),
    };
    count(number as i64, unit)
}

/// The beginning of a longer text, on one line.
pub fn start(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = start_of(&line, 60);
    if start.len() < line.len() { start + "..." } else { start }
}

/// What was used, as far as anybody knows. What nobody knows is said as well, because it is not nothing.
pub fn spent(spent: &Spent) -> String {
    let work = [(spent.requests, "request"), (spent.checks, "check"), (spent.attempts, "attempt")];
    let mut text = work.map(|(number, what)| count(number, what)).join(", ");
    let _ = write!(text, ", {} s.", (spent.active + 999) / 1000);
    let part = |known: i64, unknown: i64, what: &str| match (known, unknown) {
        (0, 0) => String::new(),
        (known, 0) => format!(" ({} {what})", grouped(known)),
        (known, _) => format!(" (at least {} {what})", grouped(known)),
    };
    let (cached, reasoning) = (
        part(spent.cached, spent.unknown_cached, "from the cache"),
        part(spent.reasoning, spent.unknown_reasoning, "for reasoning"),
    );
    // Not every provider counts this, and then there is nothing to say about it.
    let written = part(spent.written, if spent.written > 0 { spent.unknown_written } else { 0 }, "into the cache");
    let (input, output) = (grouped(spent.input), grouped(spent.output));
    if spent.unknown < spent.requests {
        let _ = write!(text, " Tokens: {input} in{cached}{written}, {output} out{reasoning}.");
    }
    if spent.unknown > 0 {
        let _ = write!(text, " Not included, because nobody knows: the tokens of {}.", count(spent.unknown, "request"));
    }
    if spent.cost > 0 {
        let _ = write!(text, " At list prices that is {}.", dollars(spent.cost, true));
    }
    if spent.overrun > 0 {
        let _ = write!(text, " That is {} more than its limit.", dollars(spent.overrun, true));
    }
    if spent.reserved > 0 {
        let _ = write!(text, " For what nobody knows, Lemma has set {} aside.", dollars(spent.reserved, true));
    }
    if let Some(looked) = spent.looked.words() {
        let _ = write!(text, " On the web: {looked}.");
    }
    if spent.unknown_looks > 0 {
        let requests = count(spent.unknown_looks, "request");
        let _ = write!(text, " Not included, because nobody knows: what else {requests} looked up.");
    }
    // Where nothing has a price, nobody expects one.
    if spent.unpriced > 0 && spent.is_priced {
        let _ = write!(text, " Not included, because nobody knows: the cost of {}.", count(spent.unpriced, "request"));
    }
    text
}

/// Says that a text cites more than anybody can be sent to, if it does.
pub fn unlisted(number: usize) -> Option<String> {
    let has = if number == 1 { "has" } else { "have" };
    (number > 0).then(|| format!("{} {has} no address that can be shown.", count(number as i64, "citation")))
}

pub fn count(number: i64, what: &str) -> String {
    format!("{} {what}{}", grouped(number), if number == 1 { "" } else { "s" })
}

/// Puts a comma between thousands.
pub fn grouped(number: i64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Where a person reads something. Only a conversation has commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Conversation,
    /// The next step is on the screen already.
    Menu,
    Shell,
}

/// What a failure means, what to do about it and how to trace it.
pub fn failure(code: &str, detail: Option<&str>, vendor: Option<Vendor>, place: Place) -> String {
    // A provider can name something that says little by itself, and then its status still says what it is about.
    let status = || {
        let status = detail?.strip_prefix("HTTP ")?.get(..3)?;
        Some((meaning(&format!("http_{status}"))?, true))
    };
    let known = meaning(code).map(|meaning| (meaning, false)).or_else(status);
    let Some(((meaning, help), is_from_status)) = known else {
        // The status already says what such a code would.
        let known = [Some(code).filter(|code| !code.starts_with("http_") || detail.is_none()), detail];
        return format!("The request failed ({}).", known.into_iter().flatten().collect::<Vec<_>>().join(", "));
    };
    let mut text = match vendor {
        Some(vendor) => meaning.replace(PROVIDER, vendor.facts().name),
        // This is only for the improbable case that nobody can tell.
        None if meaning.starts_with(PROVIDER) => meaning.replace(PROVIDER, "The provider"),
        None => meaning.replace(PROVIDER, "the provider"),
    };
    match (help, place) {
        (Some((command, purpose)), Place::Conversation) => text += &format!(" Type {command} {purpose}."),
        (Some((_, purpose)), Place::Shell) => text += &format!(" Start `lemma` in a terminal {purpose}."),
        _ => {}
    }
    match detail {
        Some(detail) if is_from_status && !code.starts_with("http_") => format!("{text} ({code}, {detail})"),
        Some(detail) => format!("{text} ({detail})"),
        None => text,
    }
}

/// Puts the parts next to each other as long as they fit. A part never breaks before the line does.
pub fn flow<'a>(parts: impl IntoIterator<Item = &'a str>, separator: &str, columns: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in parts.into_iter().map(escape) {
        match lines.last_mut() {
            Some(line) if line.width() + separator.width() + part.width() <= columns => line.extend([separator, &part]),
            // The space between two words ends with the line.
            Some(_) if part.is_empty() => {}
            _ => lines.push(part),
        }
    }
    lines
}

/// Keeps the words of a stream whole. A word that begins a line is shown as it comes. Any other waits until it is
/// complete or has to begin a line as well. Nothing is ever taken back, because terminals do not agree on how wide some
/// characters are.
#[derive(Default)]
pub struct Wrap {
    line: Line,
    /// The blanks before the last word. They are shown together with it.
    space: String,
    word: String,
    width: usize,
    is_shown: bool,
    /// Nothing has come since somebody looked.
    is_quiet: bool,
}

/// What there is on the last line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    Nothing,
    Text,
    /// Text that something else has followed, on a line of its own.
    Ended,
}

impl Wrap {
    /// Adds to `out` what can be shown of `text` at `cursor`, and moves that along.
    pub fn push(&mut self, text: &str, cursor: &mut Cursor, out: &mut String) {
        // Some scripts have no spaces, and their lines may end anywhere.
        let is_wide = |character: char| character.width() == Some(2);
        self.is_quiet = false;
        for character in text.chars() {
            if character == '\n' {
                if self.finish(cursor, out) != Line::Ended {
                    out.push('\n');
                }
                cursor.column = 0;
                continue;
            }
            let (width, is_blank) = (character.width().unwrap_or(0), matches!(character, ' ' | '\t'));
            if is_blank || is_wide(character) || width > 0 && self.word.starts_with(is_wide) {
                self.end_word(cursor, out);
            }
            if is_blank {
                self.space.push(character);
                continue;
            }
            self.word.push(character);
            // Some consoles give an accent a column of its own. A line that ends early does less harm than a torn word.
            let width = width.max(1);
            self.width += width;
            let is_open = self.line == Line::Text;
            if self.is_shown && is_open {
                out.push(character);
                cursor.advance(width);
            } else if self.is_shown || !is_open || is_wide(character) || !self.fits(cursor) {
                // Half a word is hard to read. If something else came in between, its beginning comes again.
                self.show(cursor, out);
            }
        }
    }

    /// Shows a word whose end is long in coming. That is the case if nothing has come since the last look.
    pub fn look(&mut self, cursor: &mut Cursor, out: &mut String) {
        if std::mem::replace(&mut self.is_quiet, true) {
            self.rest(cursor, out);
        }
    }

    /// Shows everything that is left, and returns what there is on the last line then.
    pub fn finish(&mut self, cursor: &mut Cursor, out: &mut String) -> Line {
        self.end_word(cursor, out);
        if self.line != Line::Ended && !self.space.is_empty() && self.start(cursor) < cursor.columns {
            out.push_str(&self.space);
            self.line = Line::Text;
        }
        std::mem::take(self).line
    }

    /// Makes room for something else. Returns whether the last line has to be ended for that.
    pub fn interrupt(&mut self) -> bool {
        let is_open = self.line == Line::Text;
        if is_open {
            self.line = Line::Ended;
        }
        is_open
    }

    fn rest(&mut self, cursor: &mut Cursor, out: &mut String) {
        if !self.is_shown && !self.word.is_empty() {
            self.show(cursor, out);
        }
    }

    fn end_word(&mut self, cursor: &mut Cursor, out: &mut String) {
        self.rest(cursor, out);
        self.word.clear();
        (self.width, self.is_shown) = (0, false);
    }

    /// Shows the last word from its beginning, on a new line if this one has no room for it.
    fn show(&mut self, cursor: &mut Cursor, out: &mut String) {
        if self.line == Line::Text && !self.fits(cursor) {
            out.push('\n');
            cursor.column = 0;
        } else if self.line != Line::Ended {
            out.push_str(&self.space);
            cursor.column = self.start(cursor);
        }
        self.space.clear();
        out.push_str(&self.word);
        cursor.advance(self.width);
        (self.line, self.is_shown) = (Line::Text, true);
    }

    /// The last column stays free, because some terminals wrap once it is filled.
    fn fits(&self, cursor: &Cursor) -> bool {
        self.start(cursor) + self.width < cursor.columns
    }

    /// Where the last word begins if it stays on this line.
    fn start(&self, cursor: &Cursor) -> usize {
        let after = |column: usize, space| if space == '\t' { column / 8 * 8 + 8 } else { column + 1 };
        self.space.chars().fold(cursor.column, after)
    }
}

/// Stands for the name of whoever answers.
const PROVIDER: &str = "{provider}";

/// What happened, and which command helps with what.
type Meaning = (&'static str, Option<(&'static str, &'static str)>);

const OTHER_MODEL: Option<(&str, &str)> = Some(("/model", "to choose another model"));

fn meaning(code: &str) -> Option<Meaning> {
    #[cfg(feature = "chatgpt")]
    if let Some(meaning) = meaning_for_a_plan(code) {
        return Some(meaning);
    }
    let account = |purpose| Some(("/account", purpose));
    Some(match code {
        "not_connected" => ("No model is connected for this yet, so nothing was sent.", account("to set one up")),
        "api_keys_only" => ("This build uses API keys only.", account("to enter one")),
        "storage_unavailable" => (
            "The protected storage of this computer is not available. Lemma keeps accounts and keys nowhere else.",
            None,
        ),
        "connection_changed" => (
            "The saved account or key has changed in the meantime, so nothing was sent.",
            account("to begin a new conversation with it"),
        ),
        "api_key_required" => ("There is no {provider} API key saved.", account("to enter one")),
        "ambiguous_connection" => (
            "More than one account or key fits, so nothing was sent. Add --provider or --auth to say which one pays.",
            None,
        ),
        "effort_unsupported" => (
            "This effort is not known to be available for this model, so nothing was sent.",
            Some(("/effort", "to choose another one")),
        ),
        "persist_unsupported" => {
            ("Persist needs a model that is known to use tools, and nobody has said that about this one.", OTHER_MODEL)
        }
        "native_unavailable" => (
            "OpenAI's own persistent reasoning is an experiment, and nobody can say yet what one request with it costs at \
                most. So this version of Lemma does not use it, and nothing was sent. Lemma's own Persist is /persist, or \
                --persist for lemma run.",
            None,
        ),
        "native_unsupported" => (
            "OpenAI's own persistent reasoning needs an OpenAI API key and GPT-6.3 Astra, so nothing was sent. Lemma's own \
                Persist is /persist, or --persist for lemma run.",
            None,
        ),
        "native_uncapped" => (
            "OpenAI's own persistent reasoning needs a limit in dollars, so nothing was sent. That is /limits $2, or \
                --max-cost for lemma run.",
            None,
        ),
        "web_unsupported" => (
            "{provider} has no web search for this model or account, so nothing was answered. Nothing else was tried \
                instead.",
            None,
        ),
        "web_not_cached" => (
            "{provider} cannot limit a search to what it has kept, so there is only live search or none. Nothing was sent.",
            None,
        ),
        "web_uncapped" => (
            "Nobody can say what a web search costs at most, so it does not go together with a limit in dollars. Nothing \
                was sent. To go on without that limit, use /limits $off, or --max-cost off for lemma run.",
            None,
        ),
        "web_native" => ("OpenAI's own persistent reasoning does not search the web here. Nothing was sent.", None),
        "cost_of_plan" => (
            "A ChatGPT plan has no price for each request, so nothing can be limited in dollars. Limit the time or the \
                requests instead.",
            None,
        ),
        "cost_unsupported" | "cost_unknown" => (
            "Lemma does not know what this model costs, so it cannot keep to a limit in dollars. Nothing was sent.",
            OTHER_MODEL,
        ),
        "cost_uncounted" => (
            "Nobody knows what an earlier request for this question has cost, so Lemma cannot keep to a limit in \
                dollars. Nothing more was sent. Ask it as a new question to begin with a new limit.",
            None,
        ),
        "prices_outdated" => (
            "The prices that this version of Lemma knows are too old for a limit in dollars. Nothing was sent. Update \
                Lemma, or limit the time or the requests instead.",
            None,
        ),
        "workspace_required" => (
            "This API key is for a whole organization, so {provider} has to know which workspace pays.",
            account("to enter the key again and name the workspace"),
        ),
        "action_unresolved" => (
            "Lemma ended while an action was running. Nobody has confirmed whether it took effect, so it is not repeated.",
            None,
        ),
        // These are about saved conversations.
        "approval_required" => (
            "A program waits for you to say whether it may run.",
            Some(("/resume", "to see it or /stop to end this question")),
        ),
        "held" => ("Paused.", Some(("/resume", "to go on or /stop to end this question"))),
        "interrupted" => (
            "Lemma ended before this question was finished. Everything up to there is saved.",
            Some(("/resume", "to go on or /stop to end this question")),
        ),
        "request_unresolved" => (
            "Lemma ended while a request was on its way. Nobody knows whether it was answered, and it may count toward \
                your usage, so it is not sent again.",
            None,
        ),
        "no_such_limit" => ("This question has no such limit, so there is nothing to add to.", None),
        "history_unavailable" => {
            ("Lemma cannot save conversations in its folder. `lemma run` works without saving anything.", None)
        }
        "history_busy" => ("Another program is using the saved conversations. Try again in a moment.", None),
        "history_full" => ("There is no room left on the disk to save conversations.", None),
        "history_newer" => (
            "The saved conversations come from a newer version of Lemma. This one leaves them alone. `lemma run` works \
                without them.",
            None,
        ),
        "history_damaged" => (
            "The saved conversations cannot be read. Lemma leaves the file as it is. `lemma run` works without it.",
            None,
        ),
        "conversation_busy" => ("Another Lemma window has this conversation open.", None),
        "unknown_conversation" => ("There is no such conversation. `lemma history` lists them.", None),
        "evidence_busy" => ("Another Lemma is busy with the kept files. Try it again later.", None),
        "evidence_unreadable" => (
            "Nobody can say what programs have left, because this Windows does not let Lemma read the folder `artifacts`.",
            None,
        ),
        "evidence_newer" => {
            ("A newer Lemma has changed the records of the kept files. This one cannot read them.", None)
        }
        "evidence_missing" => (
            "There are kept files, but evidence.db with their records is gone from the folder `artifacts` of Lemma.",
            None,
        ),
        "evidence_deep" => ("The way to the folder of Lemma is too long for kept files.", None),
        "evidence_full" => ("There is no more room for the records of the kept files.", None),
        "evidence_damaged" | "evidence_unavailable" => {
            ("The records of the kept files cannot be read or written.", None)
        }
        "payer_changed" => {
            ("This conversation belongs to an account or key that is not connected, so it stays closed.", None)
        }
        "run_open" => (
            "This conversation has a question that can still go on. `lemma delete --anyway` deletes it all the same.",
            None,
        ),
        "superseded" => ("Another Lemma window has taken over this conversation.", None),
        "invalid_api_key" | "authentication_error" | "http_401" => {
            ("{provider} did not accept this API key.", account("to enter another one"))
        }
        "missing_scope" | "insufficient_permissions" | "permission_error" => (
            "This API key is not allowed to ask a model. Its owner can change that in {provider}'s settings.",
            account("to enter another one"),
        ),
        "insufficient_quota" | "credit_balance_exhausted" => (
            "There is no credit left for this API key. Whoever pays for it can add some at https://platform.openai.com/",
            None,
        ),
        "billing_error" => (
            "There is no credit left for this API key, or something is wrong with how it is paid. Whoever pays for it can \
                look at https://platform.claude.com/",
            None,
        ),
        "organization_spend_limit_exceeded"
        | "enforced_spend_limit_reached"
        | "project_spend_limit_exceeded"
        | "api_key_spend_limit_exceeded"
        | "organization_usage_limit_exceeded" => {
            ("A spending limit for this API key, its project or its organization has been reached.", None)
        }
        "rate_limit_exceeded" | "rate_limit_error" | "slow_down" => {
            ("{provider} is getting too many requests from this account. Try again in a moment.", None)
        }
        "unsupported_country_region_territory" | "data_residency_mismatch" | "http_403" | "forbidden" => {
            ("{provider} does not allow this request from this account or region.", None)
        }
        "bio_policy"
        | "content_policy_violation"
        | "cyber_policy"
        | "inference_hook_denied"
        | "misalignment_policy_violation" => (
            "{provider} does not allow this request under its rules. A conversation keeps what was asked, so ask \
                anything else in a new one.",
            None,
        ),
        "invalid_prompt" => (
            "{provider} has turned this request down. A conversation keeps what was asked, so ask anything else in a new \
                one.",
            None,
        ),
        "model_not_found" | "not_found_error" => ("This model is not available to you.", OTHER_MODEL),
        "context_full" => (
            "The question and what was added to it do not fit into what this model can read, so nothing more was sent.",
            OTHER_MODEL,
        ),
        "context_length_exceeded" | "request_too_large" => {
            ("This conversation has become too long for the model. To begin a new one, start Lemma again.", None)
        }
        "server_is_overloaded"
        | "policy_capacity_unavailable"
        | "server_error"
        | "overloaded_error"
        | "api_error"
        | "timeout_error"
        | "http_500"
        | "http_502"
        | "http_503"
        | "http_504"
        | "http_529" => ("{provider} cannot answer right now. Try again later.", None),
        "request_timeout" => {
            ("{provider} says that this request took too long. It may still count toward your usage.", None)
        }
        "unreachable" => ("{provider} could not be reached, so nothing was sent. Check the internet connection.", None),
        "untrusted" => ("The connection could not be verified as {provider}'s, so nothing was sent.", None),
        "connection_lost" => {
            ("The connection was cut before the reply was complete. It may still count toward your usage.", None)
        }
        "stream_ended" => (
            "{provider}, or something on the way there, ended the reply before it was complete. It may still count toward \
                your usage.",
            None,
        ),
        "connection_silent" => (
            "The connection was silent for so long that Lemma has given it up. The reply may still count toward your usage.",
            None,
        ),
        "unreadable_response" | "response_too_large" => {
            ("The reply could not be read to its end. It may still count toward your usage.", None)
        }
        "unsupported_content" | "unexpected_stop" => (
            "The reply contained something that this version of Lemma does not know, so nothing in it was used. It may \
                still count toward your usage.",
            None,
        ),
        "schema_enforcement_failed" => {
            ("The model did not produce a complete reply. It may still count toward your usage.", None)
        }
        // These are not about questions, so nobody has to pay.
        "no_answer" => ("{provider} did not answer in time. Try again.", None),
        "broken_answer" => ("{provider}'s answer broke off or could not be read. Try again.", None),
        "stopped" => ("Canceled. Nothing has changed.", None),
        _ => return None,
    })
}

#[cfg(feature = "chatgpt")]
fn meaning_for_a_plan(code: &str) -> Option<Meaning> {
    let account = |purpose| Some(("/account", purpose));
    Some(match code {
        // It is not known which limit this is or when it ends.
        "subscription_sharing_usage_limit_exceeded" => (
            "Usage limit reached, for your ChatGPT plan or for this app. \
                Manage usage: https://chatgpt.com/settings/usage",
            None,
        ),
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            ("ChatGPT could not check your plan. Try again later.", None)
        }
        "subscription_sharing_user_not_eligible" => (
            "This ChatGPT account does not allow the use of its plan here.",
            account("to use another account or an API key"),
        ),
        "subscription_sharing_unsupported_capability" => {
            ("ChatGPT plans do not support this request with this model.", OTHER_MODEL)
        }
        "subscription_sharing_route_not_supported" => ("ChatGPT does not allow Lemma to make this request.", None),
        "chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context" => (
            "This sign-in does not allow Lemma to make the request.",
            Some(("/logout", "to sign out, and then sign in again")),
        ),
        "subscription_sharing_invalid_user" => {
            ("OpenAI could not confirm your ChatGPT sign-in. Try again later.", None)
        }
        "signed_out" => ("You are signed out of ChatGPT.", account("to sign in again")),
        "plan_off" => (
            "This ChatGPT account has not given Lemma permission to use its plan.",
            account("to change that or to use an API key"),
        ),
        "sign_in_renewed" => {
            ("OpenAI did not accept this sign-in, so Lemma has renewed it. Send the message again.", None)
        }
        "account_rejected" => {
            ("OpenAI did not accept this ChatGPT account.", account("to use another account or an API key"))
        }
        "renewal_failed" => ("Your ChatGPT sign-in could not be renewed. Try again later.", None),
        "registration_gone" => (
            "ChatGPT no longer recognizes this connection, so nothing was sent.",
            account("and choose Another ChatGPT account to set it up again"),
        ),
        "account_busy" => ("Another Lemma window is using this account right now. Try again in a moment.", None),
        "sign_in_declined" => ("The browser reports that you declined. Nothing has changed.", None),
        "sign_in_failed" => ("ChatGPT reported an error. Nothing has changed.", None),
        "sign_in_timed_out" | "invalid_grant" => ("The sign-in took too long. Nothing has changed.", None),
        "no_listener" => ("Lemma could not prepare for the browser's return, so there was no sign-in.", None),
        "registration_incomplete" => ("ChatGPT did not finish connecting Lemma. Nothing has changed.", None),
        "identity_unverified" => ("The answer could not be verified as ChatGPT's. Nothing has changed.", None),
        "clock_wrong" => ("The sign-in could not be verified. Is the clock of this computer right?", None),
        "other_account" => ("That was another ChatGPT account. To add it, choose Another ChatGPT account.", None),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turn::Idle;

    const OPENAI: Option<Vendor> = Some(Vendor::OpenAi);
    const KEY_FAILURES: [&str; 65] = [
        "web_unsupported",
        "web_not_cached",
        "web_uncapped",
        "web_native",
        "bio_policy",
        "content_policy_violation",
        "cyber_policy",
        "inference_hook_denied",
        "invalid_prompt",
        "misalignment_policy_violation",
        "policy_capacity_unavailable",
        "data_residency_mismatch",
        "ambiguous_connection",
        "effort_unsupported",
        "persist_unsupported",
        "native_unavailable",
        "native_unsupported",
        "native_uncapped",
        "workspace_required",
        "action_unresolved",
        "authentication_error",
        "permission_error",
        "billing_error",
        "enforced_spend_limit_reached",
        "rate_limit_error",
        "not_found_error",
        "request_too_large",
        "overloaded_error",
        "http_529",
        "unsupported_content",
        "unexpected_stop",
        "schema_enforcement_failed",
        "not_connected",
        "api_keys_only",
        "storage_unavailable",
        "connection_changed",
        "api_key_required",
        "invalid_api_key",
        "http_401",
        "missing_scope",
        "insufficient_permissions",
        "insufficient_quota",
        "credit_balance_exhausted",
        "organization_spend_limit_exceeded",
        "project_spend_limit_exceeded",
        "api_key_spend_limit_exceeded",
        "organization_usage_limit_exceeded",
        "rate_limit_exceeded",
        "slow_down",
        "unsupported_country_region_territory",
        "http_403",
        "model_not_found",
        "context_length_exceeded",
        "server_is_overloaded",
        "http_503",
        "request_timeout",
        "unreachable",
        "untrusted",
        "connection_lost",
        "stream_ended",
        "connection_silent",
        "unreadable_response",
        "no_answer",
        "broken_answer",
        "stopped",
    ];
    #[cfg(feature = "chatgpt")]
    const PLAN_FAILURES: [&str; 25] = [
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_usage_unavailable",
        "subscription_sharing_user_unavailable",
        "subscription_sharing_user_not_eligible",
        "subscription_sharing_unsupported_capability",
        "subscription_sharing_route_not_supported",
        "subscription_sharing_invalid_user",
        "chatpass_v2_scope_not_authorized",
        "chatpass_v2_invalid_authorization_context",
        "signed_out",
        "plan_off",
        "sign_in_renewed",
        "account_rejected",
        "renewal_failed",
        "registration_gone",
        "account_busy",
        "sign_in_declined",
        "sign_in_failed",
        "sign_in_timed_out",
        "invalid_grant",
        "no_listener",
        "registration_incomplete",
        "identity_unverified",
        "clock_wrong",
        "other_account",
    ];
    #[cfg(not(feature = "chatgpt"))]
    const PLAN_FAILURES: [&str; 0] = [];

    #[test]
    fn a_failure_is_explained_in_words() {
        for vendor in Vendor::ALL {
            let text = failure("http_401", None, Some(vendor), Place::Menu);
            assert_eq!(text, format!("{} did not accept this API key.", vendor.facts().name));
        }
        assert_eq!(failure("http_401", None, None, Place::Menu), "The provider did not accept this API key.");
        for code in KEY_FAILURES.iter().chain(&PLAN_FAILURES) {
            let [talk, shell] =
                [Place::Conversation, Place::Shell].map(|place| failure(code, Some("HTTP 418"), OPENAI, place));
            for text in [&talk, &shell] {
                assert!(text.len() > code.len() + 10 && !text.contains(code), "{code}: {text}");
                assert!(text.ends_with(" (HTTP 418)") && text.starts_with(char::is_uppercase), "{code}: {text}");
                assert!(!text.contains("  ") && !text.contains(".."), "{code}: {text}");
            }
            // A shell has no commands to type, and a conversation needs nobody to start Lemma.
            assert!(!shell.contains("Type /") && !talk.contains("Start `lemma`"), "{code}");
            assert_eq!(talk.contains("Type /"), shell.contains("Start `lemma` in a terminal"), "{code}");
        }
        assert_eq!(
            failure("api_key_required", None, OPENAI, Place::Conversation),
            "There is no OpenAI API key saved. Type /account to enter one."
        );
        assert_eq!(
            failure("api_key_required", None, OPENAI, Place::Shell),
            "There is no OpenAI API key saved. Start `lemma` in a terminal to enter one."
        );
        assert_eq!(failure("api_key_required", None, OPENAI, Place::Menu), "There is no OpenAI API key saved.");
        // What nobody has foreseen still can be traced.
        let unknown = |code, detail| failure(code, detail, OPENAI, Place::Shell);
        assert_eq!(unknown("odd", Some("HTTP 418, request r")), "The request failed (odd, HTTP 418, request r).");
        assert_eq!(unknown("http_418", Some("HTTP 418")), "The request failed (HTTP 418).");
        assert_eq!(unknown("odd", None), "The request failed (odd).");
        // Signing in again changes nothing as long as the old sign-in is there.
        #[cfg(feature = "chatgpt")]
        assert!(
            failure("chatpass_v2_scope_not_authorized", None, OPENAI, Place::Conversation)
                .ends_with("Type /logout to sign out, and then sign in again.")
        );
    }

    fn outcome(reason: Reason, code: Option<std::borrow::Cow<'static, str>>) -> Outcome {
        Outcome {
            reason,
            answer: String::new(),
            code,
            detail: None,
            evidence: None,
            claims: None,
            unaddressed: 0,
            is_overrun: false,
            is_unresolved: false,
            helped: 0,
            cost: None,
            requests: 1,
            checks: 0,
            attempts: 0,
            is_open: false,
            idle: Idle::default(),
            begins: 0,
            draft: None,
            is_lost: false,
        }
    }

    /// The limit does not have to be reached for that.
    #[test]
    fn a_request_that_was_too_dear_is_the_reason_why_nothing_follows() {
        let cost = Some(4 * crate::price::DOLLAR);
        let end = |reason| {
            let outcome = Outcome { is_overrun: true, cost, ..outcome(reason, None) };
            ending(&outcome, OPENAI, Place::Conversation).unwrap()
        };
        let expected = "Nothing more was sent, because the last request has cost more than Lemma had reserved for it. \
            This question has cost $4.00 so far.";
        assert_eq!(end(Reason::Limit(Bound::Cost)), expected);
        assert!(end(Reason::Limit(Bound::Time)).starts_with("Time limit reached. The last request has cost more"));
        assert!(end(Reason::Answered).starts_with("The last request has cost more"));
    }

    #[test]
    fn a_reply_without_text_is_not_called_a_cut_one() {
        let end = |code: &'static str| {
            let outcome = outcome(Reason::Incomplete, Some(code.into()));
            ending(&outcome, OPENAI, Place::Conversation).unwrap()
        };
        assert_eq!(end("empty_response"), "The model sent no text. Ask again.");
        assert_eq!(end("content_filter"), "The reply was cut short (content_filter).");
        assert!(end("max_output_tokens").contains("the most that this model may write"));
        assert!(end("context_length_exceeded").contains("as long as the model can read"));
    }

    #[test]
    fn what_costs_nothing_is_not_said_to_count() {
        for code in ["no_answer", "broken_answer", "stopped"] {
            let text = failure(code, None, OPENAI, Place::Menu);
            assert!(!text.contains("usage"), "{text}");
        }
    }

    #[test]
    fn control_characters_cannot_reach_the_terminal() {
        assert_eq!(escape("a\x1b[2Jb\x07\x7f\u{9b}31m\0"), r"a\x1b[2Jb\x07\x7f\x9b31m\x00");
        assert_eq!(escape("one\r\ntwo\ttabs\rthree"), "one\ntwo\ttabs\\rthree");
        assert_eq!(escape("\u{202e}evil\u{2066}"), r"\u{202e}evil\u{2066}");
        assert_eq!(escape("ℚ[x]/(x²) é 🦀 שלום"), "ℚ[x]/(x²) é 🦀 שלום");
    }

    #[test]
    fn a_label_is_short_and_printed_as_it_is() {
        assert!(is_label("GPT-6.3 Astra") && is_label("模型 ω"));
        for text in ["", "  ", "a\nb", "a\tb", "a\rb", "\u{1b}[2J", "\u{202e}x", &"x".repeat(41), &"模".repeat(21)] {
            assert!(!is_label(text), "{text:?}");
        }
    }

    #[test]
    fn the_mark_is_exact() {
        let dark = "\x1b[38;2;199;184;247m▀▀▀▀▀▀▀▀▀\x1b[0m\n \x1b[38;2;12;12;13;48;2;199;184;247m  ^ ^  \x1b[0m \n\x1b[38;2;199;184;247m▄▄▄▄▄▄▄▄▄\x1b[0m\n";
        let rows = |look: Look| look.mark().map(|row| row + "\n").concat();
        assert_eq!(rows(Look::Dark), dark);
        assert_eq!(rows(Look::Dark).len(), 149);
        assert_eq!(rows(Look::Plain), "=========\n [ ^ ^ ] \n=========\n");
        for look in [Look::Plain, Look::Dark, Look::Light] {
            for row in look.mark() {
                let visible: String = row.split('\x1b').map(|part| part.rsplit('m').next().unwrap()).collect();
                assert_eq!(visible.width(), 9, "{row:?}");
            }
        }
    }

    #[test]
    fn a_header_never_wraps() {
        for columns in 1..=130 {
            for path in [r"C:\work", r"C:\a rather long directory\研究ノート\e\u{301}te\u{301}", ""] {
                let header = Look::Plain.header("Demo · scripted · Provider", path, columns);
                assert_eq!(header.lines().count(), 3);
                assert!(header.is_ascii() || !path.is_ascii(), "{header}");
                // The provider is there whenever the rest leaves room for it.
                let room = columns.saturating_sub(if columns >= 36 { 12 } else { 1 });
                assert_eq!(header.contains("Demo - scripted - Provider"), room >= "Demo - scripted - Provider".width());
                assert!(header.lines().all(|line| line.width() < columns.max(2)), "{columns}: {header}");
                assert_eq!(header.contains('^'), columns >= 36, "{columns}");
            }
        }
        let header = |look: Look| look.header("Demo · scripted", r"C:\one\two\three\four\five\six\seven", 40);
        let (plain, dark) = (header(Look::Plain), header(Look::Dark));
        assert!(plain.contains("=========  ...") && plain.trim_end().ends_with(r"\six\seven"), "{plain}");
        assert!(dark.contains("Demo · scripted") && dark.contains("…"), "{dark}");
    }

    #[test]
    fn a_narrow_terminal_gets_more_lines_and_nothing_less() {
        let parts = ["Using ChatGPT plan", "Manage usage: https://chatgpt.com/settings/usage", "ℚ ω"];
        let whole = "Using ChatGPT plan · Manage usage: https://chatgpt.com/settings/usage";
        assert_eq!(flow(parts[..2].iter().copied(), " · ", whole.width()), [whole]);
        assert_eq!(flow(parts[..2].iter().copied(), " · ", whole.width() - 1), parts[..2]);
        for columns in 1..=100 {
            let lines = flow(parts, " · ", columns);
            let all: Vec<_> = lines.iter().flat_map(|line| line.split(" · ")).collect();
            assert_eq!(all, parts, "{columns}");
            assert!(lines.iter().all(|line| line.width() <= columns || !line.contains(" · ")), "{columns}: {lines:?}");
        }
        assert_eq!(flow(["a\u{1b}[2J"], " · ", 80), [r"a\x1b[2J"]);
    }

    #[test]
    fn text_breaks_between_words_only() {
        let words = |text: &'static str, columns| flow(text.split(' '), " ", columns);
        let limit = "Usage limit reached. See https://chatgpt.com/settings/usage  to go on.";
        assert_eq!(words(limit, 30), ["Usage limit reached. See", "https://chatgpt.com/settings/usage", "to go on."]);
        assert_eq!(words(limit, 70), [limit]);
        assert_eq!(words("1  Low", 80), ["1  Low"]);
        assert_eq!(words("", 80), [""]);
    }

    /// A terminal that shows a stream. It draws `#` as wide as two others and gives some accents a place of their own.
    /// Nobody has told [`Wrap`].
    struct Screen {
        wrap: Wrap,
        terminal: vt100::Parser,
        columns: usize,
        printed: String,
    }

    impl Screen {
        fn new(columns: usize) -> Self {
            let size = |size: usize| std::num::NonZero::new(size as u16).unwrap();
            let terminal = vt100::Parser::new(size(200), size(columns), 0);
            Self { wrap: Wrap::default(), terminal, columns, printed: String::new() }
        }

        /// Returns what was printed for this.
        fn show(&mut self, add: impl FnOnce(&mut Wrap, &mut Cursor, &mut String)) -> String {
            let mut cursor =
                Cursor { column: self.terminal.screen().cursor_position().1.into(), columns: self.columns };
            let mut out = String::new();
            add(&mut self.wrap, &mut cursor, &mut out);
            assert!(!out.contains(['\u{8}', '\r', '\u{1b}']), "{out:?}");
            self.terminal.process(Self::drawn(&out).replace('\n', "\r\n").as_bytes());
            self.printed.push_str(&out);
            out
        }

        fn drawn(text: &str) -> String {
            text.replace('#', "##").replace('\u{302}', "^")
        }

        fn push(&mut self, text: &str) -> String {
            self.show(|wrap, cursor, out| wrap.push(text, cursor, out))
        }

        fn stream(columns: usize, text: &str, size: usize) -> Self {
            let mut screen = Self::new(columns);
            for piece in text.chars().collect::<Vec<_>>().chunks(size) {
                screen.push(&piece.iter().collect::<String>());
            }
            screen.show(|wrap, cursor, out| {
                wrap.finish(cursor, out);
            });
            screen
        }

        fn rows(&self) -> Vec<String> {
            let rows = self.terminal.screen().rows(0, self.columns as u16);
            let mut rows: Vec<_> = rows.map(|row| row.trim_end().to_owned()).collect();
            rows.truncate(rows.iter().rposition(|row| !row.is_empty()).map_or(0, |last| last + 1));
            rows
        }
    }

    #[test]
    fn the_words_of_a_stream_stay_whole() {
        let link = "see https://example.com/a/long/address now or then";
        // However the text comes in.
        for size in [1, 2, 7, 100] {
            let shown = |text, columns| Screen::stream(columns, text, size).rows();
            assert_eq!(shown("one two three", 9), ["one two", "three"]);
            assert_eq!(shown("one two  three", 9), ["one two", "three"]);
            assert_eq!(shown("one two three", 14), ["one two three"]);
            assert_eq!(shown("one two three", 13), ["one two", "three"]);
            assert_eq!(shown("a\n\n  b c \nd", 9), ["a", "", "  b c", "d"]);
            // Space at the edge does not start a line, and neither does it add one.
            assert_eq!(shown("one two   \nthree", 8), ["one two", "three"]);
            assert_eq!(shown("a\tbcd ef", 12), ["a       bcd", "ef"]);
            // The terminal has to break this one, and what follows goes on in the same line.
            assert_eq!(shown(link, 20), ["see", "https://example.com/", "a/long/address now", "or then"]);
            assert_eq!(shown(link, 34), ["see", "https://example.com/a/long/address", "now or then"]);
            // Some scripts have no spaces.
            assert_eq!(shown("研究研究研究 e\u{301} x", 8), ["研究研", "究研究", "e\u{301} x"]);
            assert_eq!(shown("ab研究cd", 6), ["ab研", "究cd"]);
            // Nothing is changed where nobody knows the width, as in a file.
            for text in [link, "a\tb  c\n d ", "研究 x \n\n", "a\n  ", ""] {
                let (mut wrap, mut out) = (Wrap::default(), String::new());
                for piece in text.chars().collect::<Vec<_>>().chunks(size) {
                    let mut cursor = Cursor { column: 0, columns: usize::MAX };
                    wrap.push(&piece.iter().collect::<String>(), &mut cursor, &mut out);
                }
                wrap.finish(&mut Cursor { column: 0, columns: usize::MAX }, &mut out);
                assert_eq!(out, text);
            }
        }
        let text = "In a ring R, x² = 0 has a nonzero solution (ℤ/4ℤ: x = 2). ".repeat(9);
        for columns in 12..=130 {
            let shown = Screen::stream(columns, &text, 5).rows();
            assert!(shown.iter().flat_map(|row| row.split_whitespace()).eq(text.split_whitespace()), "{shown:#?}");
            assert!(shown.iter().all(|row| row.width() < columns), "{columns}: {shown:#?}");
        }
    }

    #[test]
    fn the_terminal_decides_how_wide_a_character_is() {
        // What a piece brings is measured once it is there. Until then it takes the free column, if it is a little wider.
        let text = "# one # two x\u{302}y\u{302}z\u{302} # three # a\u{302}b\u{302}c\u{302}d\u{302} = 0 ".repeat(9);
        for columns in 12..=130 {
            let shown = Screen::stream(columns, &text, 3).rows();
            let words = shown.iter().flat_map(|row| row.split_whitespace());
            assert!(words.eq(Screen::drawn(&text).split_whitespace()), "{columns}: {shown:#?}");
        }
    }

    #[test]
    fn a_stream_is_shown_as_soon_as_possible() {
        let mut screen = Screen::new(15);
        assert_eq!(["Le", "t m", "e", " ch"].map(|text| screen.push(text)), ["Le", "t", "", " me"]);
        // The rest is on its way. Nobody knows how long that takes, so sooner or later the beginning has to be enough.
        assert_eq!((screen.show(Wrap::look), screen.push("e"), screen.show(Wrap::look)), Default::default());
        assert_eq!(screen.show(Wrap::look), " che");
        assert_eq!(["c", "k "].map(|text| screen.push(text)), ["c", "k"]);
        // This word turns out to be too long for the first line.
        assert_eq!(["i", "t", "."].map(|text| screen.push(text)), ["", "\nit", "."]);
        assert_eq!([Wrap::look, Wrap::look].map(|look| screen.show(look)), ["", ""]);
        assert_eq!(["研", "究"].map(|text| screen.push(text)), ["研", "究"]);
    }

    #[test]
    fn a_word_can_be_read_after_an_interruption() {
        let after = [("lf and", "half and"), (" and", "and"), ("\nand", "and"), ("\n\nand", "\nand")];
        for (rest, expected) in after {
            for is_seen in [true, false] {
                let mut screen = Screen::new(80);
                assert!(!screen.wrap.interrupt());
                screen.push("The first ha");
                for _ in 0..if is_seen { 2 } else { 1 } {
                    screen.show(Wrap::look);
                }
                assert_eq!(screen.printed, if is_seen { "The first ha" } else { "The first" });
                // Nothing is left to interrupt after that.
                assert!(screen.wrap.interrupt() && !screen.wrap.interrupt());
                screen.terminal.process(b"\r\n");
                let mut shown = screen.push(rest);
                shown += &screen.show(|wrap, cursor, out| assert_eq!(wrap.finish(cursor, out), Line::Text));
                let start = if is_seen || rest.starts_with("lf") { "" } else { "ha" };
                assert_eq!(shown, format!("{start}{}{expected}", if start.is_empty() { "" } else { &rest[..1] }));
                screen.show(|wrap, cursor, out| assert_eq!(wrap.finish(cursor, out), Line::Nothing));
            }
        }
        let mut screen = Screen::new(80);
        screen.push("Done. ");
        assert!(screen.wrap.interrupt());
        screen.show(|wrap, cursor, out| assert_eq!(wrap.finish(cursor, out), Line::Ended));
    }

    #[test]
    fn a_path_cannot_carry_escapes() {
        assert!(!Look::Plain.header("Demo", "a\x1b[31mb\n", 80).contains('\x1b'));
    }

    #[test]
    fn styling_follows_the_environment() {
        let look = |variables: &[(&str, &str)], styles, wide| {
            let find = |name: &str| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string());
            Look::choose(find, styles, wide)
        };
        assert_eq!(look(&[], true, false), Look::Dark);
        assert_eq!(look(&[], false, false), Look::Plain);
        assert_eq!(look(&[], true, true), Look::Plain);
        assert_eq!(look(&[("NO_COLOR", "1"), ("LEMMA_THEME", "light")], true, false), Look::Plain);
        assert_eq!(look(&[("NO_COLOR", "")], true, false), Look::Dark);
        assert_eq!(look(&[("TERM", "dumb")], true, false), Look::Plain);
        assert_eq!(look(&[("COLORFGBG", "0;15")], true, false), Look::Light);
        assert_eq!(look(&[("COLORFGBG", "0;15"), ("LEMMA_THEME", "dark")], true, false), Look::Dark);
    }

    #[test]
    fn a_line_ending_may_be_split_between_pieces() {
        let (mut escaper, mut out) = (Escaper::default(), String::new());
        for piece in ["a\r", "\nb\r", "c"] {
            escaper.push(piece, &mut out);
        }
        assert_eq!(out, "a\nb\\rc");
    }

    #[test]
    fn nothing_in_a_program_is_invisible() {
        assert_eq!(visible("x = 'ℚ ∂'\n\ty\n"), "x = 'ℚ ∂'\n\ty\n");
        let hidden = "a\u{200b}b\u{feff}c\u{3164}d\u{e0041}e\u{202e}f";
        assert_eq!(visible(hidden), r"a\u{200b}b\u{feff}c\u{3164}d\u{e0041}e\u{202e}f");
    }
}
