//! Text for people: safe to print, and free of decoration unless a terminal asked for it.

use std::fmt::Write;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::engine::Outcome;
use crate::os::{self, Cursor};
use crate::turn::{Bound, Reason};

/// How a terminal is decorated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// No styling, and no decoration beyond ASCII. Some terminals would draw that wider than it is.
    Plain,
    Dark,
    Light,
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
        match theme.as_deref() {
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
        self.styled("2", text)
    }

    pub fn bold(self, text: &str) -> String {
        self.styled("1", text)
    }

    /// Lemma's own words, with separators that this look allows.
    pub fn own(self, text: &str) -> String {
        if self == Self::Plain { text.replace(" · ", " - ") } else { text.to_owned() }
    }

    fn styled(self, code: &str, text: &str) -> String {
        if self == Self::Plain { text.to_owned() } else { format!("\x1b[{code}m{text}\x1b[0m") }
    }

    /// The three rows of the mark, each nine columns wide.
    pub fn mark(self) -> [String; 3] {
        let lavender = match self {
            Self::Plain => return ["=========", " [ ^ ^ ] ", "========="].map(str::to_owned),
            Self::Dark => "199;184;247",
            // The same hue, dark enough for a light background.
            Self::Light => "139;116;224",
        };
        let bar = |block: &str| self.styled(&format!("38;2;{lavender}"), &block.repeat(9));
        let face = self.styled(&format!("38;2;12;12;13;48;2;{lavender}"), "  ^ ^  ");
        [bar("▀"), format!(" {face} "), bar("▄")]
    }

    /// The opening of a conversation. The mark gives way before any text has to wrap, and the provider before that.
    pub fn header(self, state: &str, provider: Option<&str>, directory: &str, columns: usize) -> String {
        const MARK: usize = 11;
        let version = env!("CARGO_PKG_VERSION");
        let directory = escape(directory);
        // The last column stays free, because some terminals wrap as soon as it is filled.
        let columns = columns.saturating_sub(1).max(1);
        let title = format!("Lemma CLI {version}").width();
        let with_mark = columns >= MARK + title.max(escape(state).width()).max(24);
        let room = if with_mark { columns - MARK } else { columns };
        let state = self.own(&flow(std::iter::once(state).chain(provider), " · ", room).swap_remove(0));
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
                // Direction overrides can make text read differently from what it is.
                '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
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

/// Whether this can stand in a line with others exactly as it is.
pub fn is_label(text: &str) -> bool {
    (1..=40).contains(&text.trim().width()) && !text.contains(['\n', '\t']) && escape(text) == text
}

/// What to tell a person about how a run ended. A plain answer needs no comment.
pub fn ending(outcome: &Outcome, place: Place) -> Option<String> {
    let code = || outcome.code.as_deref().unwrap_or("unknown");
    Some(match outcome.reason {
        Reason::Answered => return None,
        Reason::Supported => "Supported: the answer cites an accepted check.".into(),
        Reason::Unverified => "Not verified: the check rejected this attempt.".into(),
        Reason::Blocked => "Ended: another attempt would not have added anything new.".into(),
        Reason::Stopped => "Stopped.".into(),
        Reason::Limit(Bound::Time) => "Time limit reached.".into(),
        Reason::Limit(Bound::Requests) => "Request limit reached.".into(),
        Reason::Refused => "The model declined to answer.".into(),
        Reason::Incomplete if code() == "empty_response" => "The model sent no text. Ask again.".into(),
        Reason::Incomplete => format!("The reply was cut short ({}).", code()),
        Reason::Interrupted | Reason::Paused | Reason::Failed => failure(code(), outcome.detail.as_deref(), place),
    })
}

/// For example `4 requests, 2 checks, 2 attempts`.
pub fn work(outcome: &Outcome) -> String {
    let count = |number: u32, what: &str| format!("{number} {what}{}", if number == 1 { "" } else { "s" });
    [count(outcome.requests, "request"), count(outcome.checks, "check"), count(outcome.attempts, "attempt")].join(", ")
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
pub fn failure(code: &str, detail: Option<&str>, place: Place) -> String {
    let Some((meaning, help)) = meaning(code) else {
        // The status already says what such a code would.
        let known = [Some(code).filter(|code| !code.starts_with("http_") || detail.is_none()), detail];
        return format!("The request failed ({}).", known.into_iter().flatten().collect::<Vec<_>>().join(", "));
    };
    let mut text = meaning.to_owned();
    match (help, place) {
        (Some((command, purpose)), Place::Conversation) => text += &format!(" Type {command} {purpose}."),
        (Some((_, purpose)), Place::Shell) => text += &format!(" Start `lemma` in a terminal {purpose}."),
        _ => {}
    }
    detail.map_or(text.clone(), |detail| format!("{text} ({detail})"))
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
            "The saved account or key is no longer the one this conversation began with, so nothing was sent.",
            account("to begin a new conversation with it"),
        ),
        "api_key_required" => ("There is no OpenAI API key saved.", account("to enter one")),
        "invalid_api_key" | "http_401" => ("OpenAI did not accept this API key.", account("to enter another one")),
        "missing_scope" | "insufficient_permissions" => (
            "This API key is not allowed to ask a model. Its owner can change that in OpenAI's settings.",
            account("to enter another one"),
        ),
        "insufficient_quota" | "credit_balance_exhausted" => (
            "There is no credit left for this API key. Whoever pays for it can add some at https://platform.openai.com/",
            None,
        ),
        "organization_spend_limit_exceeded"
        | "project_spend_limit_exceeded"
        | "api_key_spend_limit_exceeded"
        | "organization_usage_limit_exceeded" => {
            ("A spending limit for this API key, its project or its organization has been reached.", None)
        }
        "rate_limit_exceeded" | "slow_down" => {
            ("OpenAI is getting too many requests from this account. Try again in a moment.", None)
        }
        "unsupported_country_region_territory" | "http_403" => {
            ("OpenAI does not allow this request from this account or region.", None)
        }
        "model_not_found" => ("This model is not available to you.", OTHER_MODEL),
        "context_length_exceeded" => {
            ("This conversation has become too long for the model. To begin a new one, start Lemma again.", None)
        }
        "server_is_overloaded" | "server_error" | "http_500" | "http_502" | "http_503" | "http_504" => {
            ("OpenAI cannot answer right now. Try again later.", None)
        }
        "unreachable" => ("OpenAI could not be reached, so nothing was sent. Check the internet connection.", None),
        "untrusted" => ("The connection could not be verified as OpenAI's, so nothing was sent.", None),
        "connection_lost" => {
            ("The connection ended before the reply was complete. It may still count toward your usage.", None)
        }
        "unreadable_response" | "response_too_large" => {
            ("The reply could not be read to its end. It may still count toward your usage.", None)
        }
        // These are not about questions, so nobody has to pay.
        "no_answer" => ("OpenAI did not answer in time. Try again.", None),
        "broken_answer" => ("OpenAI's answer broke off or could not be read. Try again.", None),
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
        "subscription_sharing_route_not_supported"
        | "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context" => ("ChatGPT does not allow Lemma to make this request.", None),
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

    const KEY_FAILURES: [&str; 30] = [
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
        "unreachable",
        "untrusted",
        "connection_lost",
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
        for code in KEY_FAILURES.iter().chain(&PLAN_FAILURES) {
            let [talk, shell] = [Place::Conversation, Place::Shell].map(|place| failure(code, Some("HTTP 418"), place));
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
            failure("api_key_required", None, Place::Conversation),
            "There is no OpenAI API key saved. Type /account to enter one."
        );
        assert_eq!(
            failure("api_key_required", None, Place::Shell),
            "There is no OpenAI API key saved. Start `lemma` in a terminal to enter one."
        );
        assert_eq!(failure("api_key_required", None, Place::Menu), "There is no OpenAI API key saved.");
        // What nobody has foreseen still can be traced.
        let unknown = |code, detail| failure(code, detail, Place::Shell);
        assert_eq!(unknown("odd", Some("HTTP 418, request r")), "The request failed (odd, HTTP 418, request r).");
        assert_eq!(unknown("http_418", Some("HTTP 418")), "The request failed (HTTP 418).");
        assert_eq!(unknown("odd", None), "The request failed (odd).");
    }

    #[test]
    fn a_reply_without_text_is_not_called_a_cut_one() {
        let end = |code: &'static str| {
            let (code, answer) = (Some(code.into()), String::new());
            let reason = Reason::Incomplete;
            let outcome =
                Outcome { reason, answer, code, detail: None, evidence: None, requests: 1, checks: 0, attempts: 0 };
            ending(&outcome, Place::Conversation).unwrap()
        };
        assert_eq!(end("empty_response"), "The model sent no text. Ask again.");
        assert_eq!(end("max_output_tokens"), "The reply was cut short (max_output_tokens).");
    }

    #[test]
    fn what_costs_nothing_is_not_said_to_count() {
        for code in ["no_answer", "broken_answer", "stopped"] {
            let text = failure(code, None, Place::Menu);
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
                let header = Look::Plain.header("Demo · scripted", Some("Provider"), path, columns);
                assert_eq!(header.lines().count(), 3);
                assert!(header.is_ascii() || !path.is_ascii(), "{header}");
                // The provider is there whenever the rest leaves room for it.
                let room = columns.saturating_sub(if columns >= 36 { 12 } else { 1 });
                assert_eq!(header.contains("Demo - scripted - Provider"), room >= "Demo - scripted - Provider".width());
                assert!(header.lines().all(|line| line.width() < columns.max(2)), "{columns}: {header}");
                assert_eq!(header.contains('^'), columns >= 36, "{columns}");
            }
        }
        let header = |look: Look| look.header("Demo · scripted", None, r"C:\one\two\three\four\five\six\seven", 40);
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
        assert!(!Look::Plain.header("Demo", None, "a\x1b[31mb\n", 80).contains('\x1b'));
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
}
