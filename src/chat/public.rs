//! Looking around in public: whether a conversation may, questions that have one of their own for it, and what was found.

use super::saved::Open;
use super::{Chat, Leave};
use crate::cancel::lock;
use crate::connect::Auth;
use crate::engine::{Conversation, Failure, Limits, Mode};
use crate::history::ago;
use crate::record::Message;
use crate::screen::{self, Place};
use crate::settings;
use crate::store::{Refusal, Run, Status};
use crate::turn::Reason;
use crate::web::{Form, Research, Source, Web};

/// How many sources are listed below an answer.
const CITED: usize = 8;
/// How many places are listed that were only found.
const FOUND: usize = 20;

/// A conversation that waits while another one is in front of it.
pub(super) struct Aside {
    conversation: Conversation,
    open: Option<Open>,
    is_stale: bool,
    withdrawn: Vec<String>,
    unclear: Vec<Message>,
    here: Option<Web>,
    is_apart: bool,
}

impl Chat {
    /// What somebody wants for the conversation that is here.
    fn wish(&self) -> Web {
        self.here.unwrap_or(self.web)
    }

    /// How far the model may look around for a question that comes now, and why not further if somebody could expect that.
    /// The engine asks all of it again right before each request.
    pub(super) fn reach(&self, mode: Mode, limits: &Limits) -> (Web, Option<Refusal>) {
        let wish = self.wish();
        let Some(connection) = self.connection.as_ref().filter(|_| wish.is_on()) else { return (Web::Off, None) };
        if self.is_turned_down {
            return (Web::Off, Some("web_unsupported"));
        }
        match connection.searches(wish, mode, limits) {
            Err(code) => (Web::Off, Some(code)),
            Ok(()) if self.conversation.mood.sealed => (wish, Some("web_sealed")),
            Ok(()) => (wish, None),
        }
    }

    /// The same for the next question as it stands.
    pub(super) fn next_reach(&self) -> (Web, Option<Refusal>) {
        self.reach(self.mode, &self.limits_of(self.mode))
    }

    /// What the line about the state says. Somebody who has turned it off does not have to read about it.
    pub(super) fn web_state(&self) -> Option<&'static str> {
        self.services.as_ref()?;
        Some(match self.next_reach() {
            (Web::Off, None) => return None,
            (_, Some(_)) => "Web off",
            (Web::Cached, None) => "Web cached",
            (Web::Live, None) => "Web live",
        })
    }

    pub(super) fn web_status(&self) -> String {
        let (web, why) = self.next_reach();
        match (web, why) {
            (_, Some(code)) => format!("Web off for the next question. {}", screen::no_web(code)),
            (Web::Off, None) => "Web off. /web live lets the model look things up.".into(),
            (Web::Cached, None) => "Web cached: the model can search what the provider has kept from before.".into(),
            (Web::Live, None) => "Web live: the model can search and open pages if a question needs that.".into(),
        }
    }

    /// Says so if somebody expects a search and there is none for the next question.
    pub(super) fn why_no_web(&self) -> String {
        no_web(self.next_reach())
    }

    /// The same for a question with these limits.
    pub(super) fn why_no_web_with(&self, limits: &Limits) -> String {
        no_web(self.reach(Mode::Usual, limits))
    }

    /// The same for a question that waits.
    pub(super) fn why_no_web_for(&self, run: &Run) -> String {
        no_web(self.reach_of(run))
    }

    /// How far the model may look around for a question that waits.
    pub(super) fn reach_of(&self, run: &Run) -> (Web, Option<Refusal>) {
        self.reach(if run.is_native { Mode::Native } else { Mode::Usual }, &run.limits)
    }

    /// `/web`
    pub(super) fn set_web(&mut self, words: &str) -> Result<(), Leave> {
        if self.services.is_none() {
            self.note("The demo never leaves this computer, so there is no web search.");
            return Ok(());
        }
        match (words, Web::named(words)) {
            ("", _) => match self.in_panel(Self::choose_web)? {
                Some(web) => self.allow(web),
                None => Ok(()),
            },
            (_, Some(web)) => self.allow(web),
            _ => {
                self.note("Type /web live, /web cached or /web off.");
                Ok(())
            }
        }
    }

    fn choose_web(&mut self) -> Result<Option<Web>, Leave> {
        let has_price =
            matches!(self.connection.as_ref().and_then(|connection| connection.auth), Some(Auth::ApiKey(_)));
        let price = if has_price { " With a key, each search has a price of its own." } else { "" };
        let title = format!(
            "May the model look things up on the web?\n\nIt decides by itself whether a question needs that. What it \
                searches for can contain anything from the conversation.{price}"
        );
        let names = [
            "Live     search, and open pages",
            "Cached   search only what the provider has kept",
            "Off      stay with what is in the conversation",
        ];
        let current = Web::ALL.iter().position(|web| *web == self.wish()).unwrap_or_default();
        let chosen = self.choose(&title, &names.map(str::to_owned), current, super::setup::BACK)?;
        Ok(chosen.map(|index| Web::ALL[index]))
    }

    /// Lets the model look around that far from now on. What is there already was said without that in mind, so somebody
    /// has to say that it can be used.
    fn allow(&mut self, web: Web) -> Result<(), Leave> {
        let can = |web| {
            self.connection.as_ref().map_or(Ok(()), |one| one.searches(web, Mode::Usual, &self.limits_of(Mode::Usual)))
        };
        if let Err(code) =
            can(web).and(if web.is_on() && self.is_turned_down { Err("web_unsupported") } else { Ok(()) })
        {
            self.note(screen::no_web(code));
            return Ok(());
        }
        // A limit is about one question. Whatever was said under it is closed already.
        let was_off = !self.reach(Mode::Usual, &self.limits_of(Mode::Usual)).0.is_on();
        // What waits here was written while nothing of it could get into a search.
        let is_closed = self.conversation.mood.sealed || was_off && self.open.is_some();
        self.web = web;
        self.forget_here();
        self.keep_web();
        if web.is_on() && is_closed {
            let is_open = match self.ask_and_seal()? {
                Ok(is_open) => is_open,
                Err(code) => {
                    // Nobody can tell what counts now, so nothing gets out of here.
                    self.here = Some(Web::Off);
                    self.explain(&Failure::new(Reason::Paused, code), Place::Conversation);
                    return Ok(());
                }
            };
            if !is_open {
                self.note(&format!("Web {} for other conversations. This one stays off the web.", web.word()));
                return Ok(());
            }
        }
        let text = match web {
            Web::Off => "Web off. Nothing from here on gets into a search.".to_owned(),
            _ => self.web_status(),
        };
        self.note(&text);
        Ok(())
    }

    /// What somebody chooses now counts for every conversation in this window, also for the one that /back leads to. Only
    /// one that has to stay off the web stays that way.
    pub(super) fn forget_here(&mut self) {
        self.here = None;
        if let Some(aside) = &mut self.aside {
            aside.here = aside.here.take().filter(|web| !web.is_on());
        }
    }

    /// Asks whether what is here can be used, and keeps the answer. Whoever leaves instead of one has not agreed to anything.
    fn ask_and_seal(&mut self) -> Result<Result<bool, Refusal>, Leave> {
        if let Err(code) = self.seal(true) {
            return Ok(Err(code));
        }
        let is_open = self.in_panel(Self::ask_to_open)?;
        if is_open {
            self.open_folder();
        }
        Ok(if is_open { self.seal(false).map(|()| true) } else { Ok(false) })
    }

    fn ask_to_open(&mut self) -> Result<bool, Leave> {
        let files = match self.folder() {
            Some(_) => " That includes what the model has read in this folder, and what it reads there from now on.",
            None => "",
        };
        let title = format!(
            "Can what was said in this conversation be used for a search?\n\nIt was said while the web was off, or nobody \
                knows.{files} A model that searches can put any of it into what it looks for, and then the provider and the pages \
                that it opens can see that. /research asks something without any of this."
        );
        let names = ["No, this conversation stays off the web", "Yes, all of this conversation can be used"];
        Ok(self.choose(&title, &names.map(str::to_owned), 0, super::setup::BACK)? == Some(1))
    }

    fn keep_web(&self) {
        let word = self.web.word().to_owned();
        let saved = self.services.as_ref().map(|services| settings::update(&services.home, |all| all.web = Some(word)));
        if let Some(Err(_)) = saved {
            self.note("This could not be saved, so it counts for this window only.");
        }
    }

    /// Says whether what is here can be used for a search. It counts once it is saved.
    pub(super) fn seal(&mut self, sealed: bool) -> Result<(), Refusal> {
        if let (Some(store), Some(open)) = (&self.store, &self.open) {
            lock(store).set_sealed(open.saved(), sealed)?;
        }
        self.conversation.mood.sealed = sealed;
        Ok(())
    }

    /// `/research`: asks this in a conversation of its own, so that a search can contain nothing but what somebody has
    /// written for it.
    pub(super) fn research(&mut self, text: &str) -> Result<(), Leave> {
        if text.is_empty() {
            self.note("Type /research and what to look into. Nothing else from here goes along.");
            return Ok(());
        }
        let web = if self.wish() == Web::Cached { Web::Cached } else { Web::Live };
        let can = match &self.connection {
            Some(_) if self.is_turned_down => Err("web_unsupported"),
            Some(connection) => connection.searches(web, self.mode, &self.limits_of(self.mode)),
            None => return Ok(()),
        };
        if let Err(code) = can {
            self.note(&format!("This was not sent. {}", screen::no_web(code)));
            if let Some(live) = self.paper.live {
                live.give_back(format!("/research {text}"));
            }
            return Ok(());
        }
        let is_empty = self.open.is_none() && self.conversation.items.is_empty();
        let (front, waits) = self.put_aside();
        if self.aside.is_some() {
            // /back leads to the first one, so somebody has to know where this one is.
            front.unclear.iter().for_each(|message| self.not_sent(&message.text));
            front.open.iter().for_each(|open| self.note(&left(open, waits)));
        } else if !is_empty {
            self.aside = Some(front);
        }
        (self.here, self.is_apart) = (Some(web), true);
        if self.aside.is_some() {
            self.note("This is a conversation of its own. Nothing from the other one is in it, and /back leads there.");
        }
        self.ask(text.to_owned(), false)
    }

    /// Takes away the conversation that is here. What it has saved stays. Also says whether something waits in there.
    fn put_aside(&mut self) -> (Aside, bool) {
        // What was taken back there should be gone by then.
        let waits = self.runs().is_ok_and(|runs| runs.iter().any(|run| run.status != Status::Finished));
        self.is_answered = true;
        let aside = Aside {
            conversation: std::mem::take(&mut self.conversation),
            open: self.open.take(),
            is_stale: std::mem::take(&mut self.is_stale),
            withdrawn: std::mem::take(&mut self.withdrawn),
            unclear: std::mem::take(&mut self.unclear),
            here: self.here.take(),
            is_apart: std::mem::take(&mut self.is_apart),
        };
        (aside, waits)
    }

    /// `/back`
    pub(super) fn back(&mut self) {
        let Some(aside) = self.aside.take() else {
            return self.note("There is no other conversation to go back to.");
        };
        let (front, waits) = self.put_aside();
        (self.conversation, self.open, self.is_stale) = (aside.conversation, aside.open, aside.is_stale);
        (self.withdrawn, self.unclear, self.here) = (aside.withdrawn, aside.unclear, aside.here);
        self.is_apart = aside.is_apart;
        let left = front.open.map(|open| format!("\n{}", left(&open, waits)));
        self.note(&format!(
            "Back in the conversation from before. Nothing from the other one is in it.{}",
            left.unwrap_or_default()
        ));
    }

    /// `/sources`: everything that a provider has said about where the model has looked. It comes from the disk.
    pub(super) fn sources(&mut self) {
        let (Some(store), Some(open)) = (&self.store, &self.open) else {
            return self.note("No sources are saved in this conversation.");
        };
        let store = lock(store);
        let found = store.research(open.saved()).map(|(research, times)| (research, times, (store.wall())()));
        drop(store);
        let (research, times, now) = match found {
            Ok(found) => found,
            Err(code) => return self.explain(&Failure::new(Reason::Paused, code), Place::Conversation),
        };
        let Some(counts) = research.counts.words() else {
            return self.note("No sources are saved in this conversation.");
        };
        self.paper.aside("\n");
        self.note(&format!("Looked up in this conversation: {counts}."));
        let unlisted = screen::unlisted(research.unlisted.len());
        let is_used = |source: &&Source| !source.citations.is_empty() || source.is_opened();
        let (mut used, found): (Vec<_>, Vec<_>) = research.sources.iter().partition(is_used);
        used.sort_by_key(|source| source.citations.is_empty());
        let more = found.len().saturating_sub(FOUND);
        for source in used.into_iter().chain(found.into_iter().take(FOUND)) {
            self.paper.aside("\n");
            // OpenAI names the title only of what an answer cites.
            source.title().into_iter().for_each(|title| self.paper.say(title));
            for form in source.shown() {
                self.paper.say(&form.url);
                self.note(&details(source, form));
            }
            if let Some(lookup) = times.get(&source.item) {
                let time = ago(now - lookup.time);
                self.note(&if time == "just now" { "Found just now.".into() } else { format!("Found {time} ago.") });
            }
        }
        self.paper.aside("\n");
        if more > 0 {
            let is = if more == 1 { "is" } else { "are" };
            let more = screen::count(more as i64, "more place");
            self.note(&format!("{more} {is} not listed. The model has neither opened nor cited anything there."));
        }
        unlisted.iter().for_each(|text| self.note(text));
        self.note(
            "This is what the provider says about it. Whether a source says what an answer makes of it, only reading it \
                tells.",
        );
    }

    /// Lists what an answer cites, below it. It is after the first of these items, and no later than the second.
    pub(super) fn cite(&self, (after, last): (u64, u64)) {
        let research = Research::of((self.conversation.before() + 1..).zip(&self.conversation.items));
        let cited: Vec<_> = research.cited(after, last).collect();
        let unlisted =
            screen::unlisted(research.unlisted.iter().filter(|item| **item > after && **item <= last).count());
        if !cited.is_empty() || unlisted.is_some() {
            self.paper.aside("\n");
        }
        if !cited.is_empty() {
            self.note(if cited.len() == 1 { "Source" } else { "Sources" });
        }
        for (source, form) in cited.iter().take(CITED) {
            // An address has a line of its own, because terminals make a link of it then.
            let title = form.title.as_deref().or(source.title());
            let title = title.map(|title| format!("{title}\n")).unwrap_or_default();
            self.paper.say(&format!("{title}{}", form.url));
        }
        if cited.len() > CITED {
            self.note(&format!("{} more. /sources shows them.", cited.len() - CITED));
        }
        unlisted.iter().for_each(|text| self.note(text));
    }

    /// The provider has no search for this, so nobody asks for one again until something else answers.
    pub(super) fn turn_down(&mut self) {
        self.is_turned_down = true;
        self.note("From here on there is no search with this model. Ask again to go on without it.");
    }

    /// Something else answers now, and that can have a search. Returns how to get to what /back would have led to.
    pub(super) fn reconsider(&mut self, is_new: bool, is_same: bool) -> Option<String> {
        // Another effort changes nothing about that.
        self.is_turned_down &= is_same;
        if !is_same {
            self.here = None;
        }
        let aside = self.aside.take_if(|_| is_new)?;
        Some(left(&aside.open?, false))
    }
}

fn no_web((_, why): (Web, Option<Refusal>)) -> String {
    match why.filter(|code| matches!(*code, "web_native" | "web_uncapped")) {
        Some(code) => format!(" Web off for it. {}", screen::no_web(code)),
        None => String::new(),
    }
}

/// How to get to a conversation that is no longer here.
fn left(open: &Open, waits: bool) -> String {
    let what = if waits { "goes on with what waits in the other one" } else { "opens the other one again" };
    format!("`lemma resume {}` {what}.", open.saved().id)
}

/// What there is to know about one address of a source, on one line.
fn details(source: &Source, form: &Form) -> String {
    let mut parts = vec![source.standing(form)];
    let version = form.version.map(|version| format!("v{version}")).unwrap_or_default();
    parts.extend(source.arxiv.iter().map(|id| format!("arXiv:{id}{version}")));
    parts.extend(source.doi.iter().map(|doi| format!("doi:{doi}")));
    let citations = source.citations.iter().filter(|citation| citation.url == form.url);
    let mut pages: Vec<_> = citations.filter_map(|citation| citation.pages).collect();
    pages.sort_unstable();
    pages.dedup();
    parts.extend(pages.into_iter().map(|(first, last)| match first == last {
        true => format!("page {first}"),
        false => format!("pages {first} to {last}"),
    }));
    parts.extend(form.age.iter().map(|age| format!("page from {age}")));
    parts.join(" · ")
}
