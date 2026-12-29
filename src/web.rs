//! Public web research: what the user allows, what a provider has done, and where it has looked.
//!
//! Lemma opens no page itself. The provider does, and this reads what it says about that. All of it comes from
//! somewhere else, so it is only ever shown and counted.

use std::borrow::Cow;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::context;
use crate::engine::Item;

/// How far a model may look around in public. Each one allows more than those before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Web {
    #[default]
    Off,
    /// Only what the provider has kept from before. Nothing is fetched for this.
    Cached,
    Live,
}

impl Web {
    pub const ALL: [Self; 3] = [Self::Live, Self::Cached, Self::Off];

    pub fn word(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Cached => "cached",
            Self::Live => "live",
        }
    }

    pub fn named(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|web| web.word() == word)
    }

    pub fn is_on(self) -> bool {
        self != Self::Off
    }
}

/// What a provider does while it looks around.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum What {
    Search,
    Open,
    Find,
    /// It has not said yet, or it is something new.
    #[default]
    Other,
}

impl What {
    const ALL: [Self; 4] = [Self::Search, Self::Open, Self::Find, Self::Other];

    pub fn word(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Open => "open",
            Self::Find => "find",
            Self::Other => "other",
        }
    }

    /// A word from a later version can be anything.
    pub fn named(word: &str) -> Self {
        Self::ALL.into_iter().find(|what| what.word() == word).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Begun,
    Done,
    Failed,
}

/// One step of that. The words in it are the model's or a page's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Act {
    pub what: What,
    pub stage: Stage,
    /// What was searched for. A provider does not always say.
    pub queries: Vec<String>,
    /// The page, if it is about one.
    pub url: Option<String>,
    /// What was looked for in that page.
    pub pattern: Option<String>,
    /// How many places it has brought, if the provider says so.
    pub found: Option<u32>,
}

/// How much of that there was. None of these stands for another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Calls that have searched. One can contain several queries, and each call has a price.
    pub searches: u32,
    pub queries: u32,
    pub pages: u32,
    /// Looks for something in a page.
    pub finds: u32,
    /// Those of all of them that have brought nothing because something went wrong.
    pub failed: u32,
    /// Calls that do not say what they were.
    pub others: u32,
    /// How many of the searches have a price, if the provider says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid: Option<u32>,
}

impl Counts {
    pub fn count(&mut self, act: &Act) {
        let kind = match act.what {
            What::Search => &mut self.searches,
            What::Open => &mut self.pages,
            What::Find => &mut self.finds,
            What::Other => &mut self.others,
        };
        *kind += 1;
        self.queries += act.queries.len() as u32;
        self.failed += u32::from(act.stage == Stage::Failed);
    }

    pub fn add(&mut self, other: &Self) {
        let says = self.paid.is_some() || other.paid.is_some();
        self.paid = says.then(|| self.priced() + other.priced());
        self.searches += other.searches;
        self.queries += other.queries;
        self.pages += other.pages;
        self.finds += other.finds;
        self.failed += other.failed;
        self.others += other.others;
    }

    /// For people, such as `2 searches (5 queries), 1 page, 1 failed`. Nothing if there was nothing.
    pub fn words(&self) -> Option<String> {
        let some = |number: u32, one: &str, more: &str| match number {
            0 => None,
            1 => Some(format!("1 {one}")),
            number => Some(format!("{number} {more}")),
        };
        let queries = some(self.queries, "query", "queries").filter(|_| self.queries != self.searches);
        let searches = some(self.searches, "search", "searches");
        let searches = searches.map(|searches| match queries {
            Some(queries) => format!("{searches} ({queries})"),
            None => searches,
        });
        let parts = [
            searches,
            some(self.pages, "page opened", "pages opened"),
            some(self.finds, "look within a page", "looks within a page"),
            some(self.others, "lookup of an unknown kind", "lookups of an unknown kind"),
            some(self.failed, "of them failed", "of them failed"),
        ];
        Some(parts.into_iter().flatten().collect::<Vec<_>>().join(", ")).filter(|words| !words.is_empty())
    }

    /// How many of these have a price. If nobody says so, every one that can be a search counts.
    pub fn priced(&self) -> u32 {
        self.paid.unwrap_or(self.searches + self.others)
    }

    /// Whether anything was looked up. A provider can also say that nothing of that has a price.
    pub fn is_any(&self) -> bool {
        Self { paid: None, ..*self } != Self::default()
    }
}

/// Where a text says that something comes from. The provider has put it there, and nobody has checked it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Citation {
    /// The item of the conversation whose text cites it.
    pub item: u64,
    /// Which of the texts in that item, from 0.
    pub part: u32,
    /// The one of the addresses that it names.
    pub url: String,
    /// The place in that text, in the units of the provider. Missing if it has not said that, or if it makes no sense.
    pub start: Option<u64>,
    pub end: Option<u64>,
    /// The first and the last page of the document that it is about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<(u64, u64)>,
}

/// A place that a provider has named. Whatever it did not say is missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The number of a paper on arXiv, without its version.
    pub arxiv: Option<String>,
    pub doi: Option<String>,
    /// The item that has named it first.
    pub item: u64,
    /// Every address that has been named for it. For a paper, its abstract is one and its whole text is another, and so is
    /// each version of both.
    pub forms: Vec<Form>,
    pub citations: Vec<Citation>,
    /// What all of these addresses have in common.
    identity: String,
}

/// One address of a [`Source`], and what has become of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Form {
    pub url: String,
    pub title: Option<String>,
    /// Which version of a paper this is, if the address says so.
    pub version: Option<u32>,
    /// How old the page is, as the provider puts it.
    pub age: Option<String>,
    /// The provider says that it has opened the page, or looked for something in it. It does not say how much of it the
    /// model has read.
    pub opened: bool,
    /// A text names it as where something comes from.
    pub cited: bool,
}

impl Source {
    pub fn is_opened(&self) -> bool {
        self.forms.iter().any(|form| form.opened)
    }

    /// The addresses that something has become of, or else the first one.
    pub fn shown(&self) -> impl Iterator<Item = &Form> {
        let is_used = |form: &Form| form.opened || form.cited;
        let has_used = self.forms.iter().any(is_used);
        self.forms
            .iter()
            .enumerate()
            .filter(move |(index, form)| is_used(form) || !has_used && *index == 0)
            .map(|(_, form)| form)
    }

    /// What it is called where it is cited or opened, or else anywhere.
    pub fn title(&self) -> Option<&str> {
        self.shown().chain(&self.forms).find_map(|form| form.title.as_deref())
    }

    /// What there is to say about how one of its addresses was used. Whether a page says what an answer makes of it is
    /// nothing that anybody but a reader can tell.
    pub fn standing(&self, form: &Form) -> String {
        let standing = match (form.cited, form.opened) {
            (true, true) => "cited, opened",
            (true, false) => "cited, not opened",
            (false, true) => "opened",
            (false, false) => "found, not opened",
        };
        if self.arxiv.is_none() {
            return standing.into();
        }
        // For a paper it makes a difference what there was to read.
        format!("{standing}, {}", if is_abstract(&form.url) { "the abstract page" } else { "the paper itself" })
    }
}

/// Everything that there is to know from a history about where a model has looked.
#[derive(Debug, Default)]
pub struct Research {
    pub sources: Vec<Source>,
    /// What was searched for without anything going wrong.
    pub queries: Vec<String>,
    pub counts: Counts,
    /// The items that cite something without an address that anybody could be sent to, once for each time.
    pub unlisted: Vec<u64>,
    /// Every single thing in here that would be new to somebody who does not have it.
    signs: BTreeSet<String>,
    /// Those of them that could already be new once more in another window.
    again: BTreeSet<String>,
    /// Calls that nobody has said the end of yet.
    asked: Vec<Value>,
    /// The address and the title of every document that a request contains, in order. Some citations only have its number.
    documents: Vec<(String, Option<String>)>,
    /// Not all of these documents are here, so the numbers mean nothing.
    is_part: bool,
}

impl Act {
    /// What to tell a person. Nothing as long as it has only begun.
    pub fn words(&self) -> Option<String> {
        let quoted: Vec<String> = self.queries.iter().map(|query| format!("\"{query}\"")).collect();
        let queries = match &quoted[..] {
            [] => String::new(),
            [query] => format!(" for {query}"),
            [queries @ .., last] => format!(" for {} and {last}", queries.join(", ")),
        };
        let page = self.url.as_deref().unwrap_or("a page");
        let pattern = self.pattern.as_deref().map_or("something".into(), |pattern| format!("\"{pattern}\""));
        let has_failed = self.stage == Stage::Failed;
        let found = self.found.filter(|_| !has_failed && self.what == What::Search);
        let found = found.map(|found| match found {
            0 => ": nothing".into(),
            1 => ": 1 source".into(),
            found => format!(": {found} sources"),
        });
        Some(match (self.what, has_failed) {
            _ if self.stage == Stage::Begun => return None,
            (What::Search, false) => format!("Searched the web{queries}{}", found.unwrap_or_default()),
            (What::Search, true) => format!("A web search{queries} has failed"),
            (What::Open, false) => format!("Opened {page}"),
            (What::Open, true) => format!("Could not open {page}"),
            (What::Find, false) => format!("Looked for {pattern} in {page}"),
            (What::Find, true) => format!("Could not look for {pattern} in {page}"),
            (What::Other, false) => "Looked something up on the web".into(),
            (What::Other, true) => "Could not look something up on the web".into(),
        })
    }
}

impl Research {
    pub fn of<'a>(items: impl IntoIterator<Item = (u64, &'a Item)>) -> Self {
        let mut research = Self::default();
        items.into_iter().for_each(|(number, item)| research.read(number, item));
        research
    }

    /// The same for one item without those before it.
    pub fn of_part(item: &Item) -> Self {
        let mut research = Self { is_part: true, ..Self::default() };
        research.read(0, item);
        research
    }

    pub fn read(&mut self, number: u64, item: &Item) {
        match item {
            Item::Model(blocks) => self.read_blocks(number, blocks),
            // From here on, requests contain nothing of what came before. What a page says is gone as well, so reading it
            // once more is something new.
            Item::Guidance(text) if context::is_record(text) => {
                (self.asked, self.documents) = Default::default();
                // That is so once. Whoever has to read it a third time gets no further.
                let read: Vec<_> = self.signs.iter().filter(|sign| sign.starts_with(READ)).cloned().collect();
                for sign in read {
                    if self.again.insert(sign.clone()) {
                        self.signs.remove(&sign);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn read_blocks(&mut self, number: u64, blocks: &[Box<RawValue>]) {
        if !blocks.iter().any(|block| is_about(block.get())) {
            return;
        }
        let mut part = 0;
        // A text without any of this still counts as one of the texts.
        for block in blocks.iter().filter(|block| is_about(block.get()) || is_text(block.get())) {
            if let Ok(block) = serde_json::from_str::<Value>(block.get()) {
                self.read_block(number, &mut part, &block);
            }
        }
    }

    fn read_block(&mut self, number: u64, part: &mut u32, block: &Value) {
        if let Some(act) = act(block, &mut self.asked) {
            self.counts.count(&act);
            // What has failed has brought nothing, whatever it says, and an address that nobody could open can be made up.
            if act.stage != Stage::Done {
                return;
            }
            self.take(number, act);
        }
        let content = &block["content"];
        let is_page = content["type"] == "web_fetch_result";
        if is_page && let Some(url) = content["url"].as_str() {
            self.documents.push((url.to_owned(), content["content"]["title"].as_str().map(str::to_owned)));
        }
        // OpenAI names what a search has brought, Anthropic returns it.
        let page = Some(content).filter(|_| is_page);
        for place in list(&block["action"]["sources"]).chain(list(content)).chain(page) {
            let title = place["title"].as_str().or_else(|| place["content"]["title"].as_str());
            if let Some((source, form)) = place["url"].as_str().and_then(|url| self.meet(number, url, title)) {
                let known = &mut source.forms[form].age;
                *known = known.take().or_else(|| place["page_age"].as_str().and_then(line));
            }
        }
        match block["type"].as_str() {
            Some("message") => {
                for text in list(content) {
                    let words = text["text"].as_str().unwrap_or_default();
                    let (seen, marks) = Marks::without(words);
                    // The provider has replaced all that it could.
                    self.unlisted.extend(std::iter::repeat_n(number, marks));
                    // A place in there is another one if somebody sees less of it.
                    let has_place = seen == words;
                    list(&text["annotations"]).for_each(|cited| self.cite(number, *part, cited, has_place));
                    *part += 1;
                }
            }
            Some("text") => {
                list(&block["citations"]).for_each(|cited| self.cite(number, *part, cited, true));
                *part += 1;
            }
            _ => {}
        }
    }

    /// Takes in something that a provider has done.
    fn take(&mut self, number: u64, act: Act) {
        for query in act.queries {
            // If the provider does not say what this has found, somebody else has to see whether it was worth it.
            if act.found.is_none() {
                self.signs.insert(format!("asked {query}"));
            }
            if !self.queries.contains(&query) {
                self.queries.push(query);
            }
        }
        let Some(url) = act.url else { return };
        let place = place(&url);
        self.signs.insert(match act.pattern {
            Some(pattern) => format!("{READ}{pattern} in {place}"),
            None => format!("{READ}{place}"),
        });
        if let Some((source, _)) = self.meet(number, &url, None) {
            source.forms.iter_mut().filter(|form| self::place(&form.url) == place).for_each(|form| form.opened = true);
        }
    }

    /// Takes in where a text says that something comes from.
    fn cite(&mut self, item: u64, part: u32, cited: &Value, has_place: bool) {
        let place = |name: &str| cited[name].as_u64();
        let document = || {
            let index = place("document_index").filter(|_| !self.is_part)?;
            let (url, title) = self.documents.get(usize::try_from(index).ok()?)?;
            let is_it = cited["document_title"].as_str().zip(title.as_deref()).is_none_or(|(one, other)| one == other);
            is_it.then(|| (url.clone(), title.clone()))
        };
        let named = cited["url"].as_str().map(|url| (url.to_owned(), cited["title"].as_str().map(str::to_owned)));
        let range = place("start_index").zip(place("end_index")).filter(|(start, end)| has_place && start <= end);
        // The page after the last one is where it says that this ends.
        let pages = place("start_page_number").zip(place("end_page_number"));
        let pages = pages.filter(|(start, end)| (1..*end).contains(start)).map(|(start, end)| (start, end - 1));
        let (start, end) = (range.map(|(start, _)| start), range.map(|(_, end)| end));
        let found = named.or_else(document);
        let Some((source, form)) = found.and_then(|(url, title)| self.meet(item, &url, title.as_deref())) else {
            // Nobody should think that such a text cites nothing.
            return self.unlisted.push(item);
        };
        source.forms[form].cited = true;
        let citation = Citation { item, part, url: source.forms[form].url.clone(), start, end, pages };
        if !source.citations.contains(&citation) {
            source.citations.push(citation);
        }
    }

    /// The source that an address belongs to, and which of its addresses that is. The same place counts once, however it is
    /// named. Nothing if this is no address that anybody should follow.
    fn meet(&mut self, item: u64, url: &str, title: Option<&str>) -> Option<(&mut Source, usize)> {
        let url = address(url)?;
        let (paper, doi) = (arxiv(&url), doi(&url));
        let identity = match (&paper, &doi) {
            (Some((id, _)), _) => format!("arxiv:{id}"),
            // Upper and lower case make no difference in these.
            (None, Some(doi)) => format!("doi:{}", doi.to_ascii_lowercase()),
            (None, None) => page(&url).to_owned(),
        };
        let index = self.sources.iter().position(|source| source.identity == identity).unwrap_or_else(|| {
            let arxiv = paper.map(|(id, _)| id);
            let doi = doi.filter(|_| arxiv.is_none());
            self.sources.push(Source { arxiv, doi, item, forms: vec![], citations: vec![], identity });
            self.sources.len() - 1
        });
        let source = &mut self.sources[index];
        let form = source.forms.iter().position(|form| form.url == url).unwrap_or_else(|| {
            self.signs.insert(format!("found {}", place(&url)));
            let version = arxiv(&url).and_then(|(_, version)| version);
            // It can be another address of what was opened, or another place in there.
            let opened = source.forms.iter().any(|form| form.opened && place(&form.url) == place(&url));
            source.forms.push(Form { url, title: None, version, age: None, opened, cited: false });
            source.forms.len() - 1
        });
        let known = &mut source.forms[form].title;
        *known = known.take().or_else(|| title.and_then(line));
        Some((source, form))
    }

    /// The addresses that texts after the first of these items and no later than the second cite, each with what it belongs
    /// to.
    pub fn cited(&self, after: u64, last: u64) -> impl Iterator<Item = (&Source, &Form)> {
        let forms = self.sources.iter().flat_map(|source| source.forms.iter().map(move |form| (source, form)));
        forms.filter(move |(source, form)| {
            source
                .citations
                .iter()
                .any(|citation| citation.item > after && citation.item <= last && citation.url == form.url)
        })
    }

    /// Whether this has found, opened or looked into anything that the other has not. Asking in other words alone is not
    /// more than that.
    pub fn is_more_than(&self, other: &Self) -> bool {
        !self.signs.is_subset(&other.signs)
    }
}

/// What the signs of a page that was read begin with.
const READ: &str = "read ";

/// Leaves out the marks with which a model of OpenAI names what it cites. The provider puts a link in their place if it can.
/// It cannot if an earlier reply has looked that up, and then nobody else knows what they stand for. Text can come in pieces.
#[derive(Default)]
pub struct Marks {
    /// What there is of a mark that has begun. If it does not go on like one, it is text.
    held: Option<String>,
    pub count: usize,
}

impl Marks {
    /// No mark is longer than this, in bytes.
    const LONGEST: usize = 1_000;

    pub fn push(&mut self, text: &str, out: &mut String) {
        for character in text.chars() {
            match (&mut self.held, character) {
                // The name of what kind of mark it is ends with a separator.
                (Some(held), '\u{e201}') if held.contains('\u{e202}') => {
                    (self.held, self.count) = (None, self.count + 1)
                }
                (Some(held), '!'..='~' | '\u{e202}') if held.len() < Self::LONGEST => held.push(character),
                (_, '\u{e200}') => {
                    self.release(out);
                    self.held = Some(String::new());
                }
                (_, '\u{e201}' | '\u{e202}') => self.release(out),
                (_, _) => {
                    self.release(out);
                    out.push(character);
                }
            }
        }
    }

    /// The same for a text that is there as a whole, with the number of marks in it.
    pub fn without(text: &str) -> (String, usize) {
        let (mut marks, mut out) = (Self::default(), String::with_capacity(text.len()));
        marks.push(text, &mut out);
        (out, marks.count)
    }

    fn release(&mut self, out: &mut String) {
        out.extend(self.held.take().unwrap_or_default().chars().filter(|character| *character != '\u{e202}'));
    }
}

/// Whether it can be worth it to look into this at all. Nearly everything in a history is something else.
fn is_about(block: &str) -> bool {
    ["\"web_", "\"url_citation\"", "\"server_tool_use\"", "\"document_index\"", "\u{e200}", r"\ue200"]
        .iter()
        .any(|mark| block.contains(mark))
}

fn is_text(block: &str) -> bool {
    ["\"text\"", "\"output_text\"", "\"refusal\""].iter().any(|mark| block.contains(mark))
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// A text on one line, if there is any.
fn line(text: &str) -> Option<String> {
    shortened(text, 300)
}

/// What a model has searched for. A person has to see all of it, because anything that was said can be in there.
fn query(text: &str) -> Option<String> {
    shortened(text, 4_000)
}

fn shortened(text: &str, most: usize) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = line.floor_char_boundary(most);
    let mark = if end < line.len() { "…" } else { "" };
    Some(format!("{}{mark}", &line[..end])).filter(|line| !line.is_empty())
}

/// What an entry of a response says that the provider has done, if it is about that. Anthropic says in one entry what it
/// is about to do and in another one, maybe of a later response, what has come of it. `asked` keeps those in between.
pub fn act(block: &Value, asked: &mut Vec<Value>) -> Option<Act> {
    match block["type"].as_str()? {
        "web_search_call" => Some(called(block)),
        "server_tool_use" => {
            asked.push(block.clone());
            None
        }
        "web_search_tool_result" | "web_fetch_tool_result" => {
            let at = asked.iter().position(|call| call["id"] == block["tool_use_id"]);
            Some(returned(&at.map(|at| asked.remove(at)).unwrap_or_default(), block))
        }
        _ => None,
    }
}

/// A step as OpenAI describes it.
fn called(call: &Value) -> Act {
    let action = &call["action"];
    let what = match action["type"].as_str() {
        Some("search") => What::Search,
        Some("open_page") => What::Open,
        Some("find_in_page") => What::Find,
        _ => What::Other,
    };
    let stage = match call["status"].as_str() {
        Some("completed") => Stage::Done,
        Some("failed" | "incomplete") => Stage::Failed,
        // Nobody has said that it has come to anything.
        _ => Stage::Begun,
    };
    let mut queries: Vec<String> = list(&action["queries"]).filter_map(|text| query(text.as_str()?)).collect();
    if queries.is_empty() {
        queries.extend(action["query"].as_str().and_then(query));
    }
    let (url, pattern) = (action["url"].as_str().and_then(address), action["pattern"].as_str().and_then(line));
    Act { what, stage, queries, url, pattern, found: action["sources"].as_array().map(|sources| sources.len() as u32) }
}

/// What a tool of Anthropic does, if it is about this.
pub fn what(tool: &str) -> Option<What> {
    match tool {
        "web_search" => Some(What::Search),
        "web_fetch" => Some(What::Open),
        _ => None,
    }
}

/// A step as Anthropic describes it. What it was about may be in an earlier response, and then it is not known here.
fn returned(call: &Value, result: &Value) -> Act {
    let (input, content) = (&call["input"], &result["content"]);
    let is_search = result["type"] == "web_search_tool_result";
    let has_failed = content["type"].as_str().is_some_and(|kind| kind.ends_with("_error"));
    let url = content["url"].as_str().or(input["url"].as_str());
    Act {
        what: if is_search { What::Search } else { What::Open },
        stage: if has_failed { Stage::Failed } else { Stage::Done },
        queries: input["query"].as_str().and_then(query).into_iter().collect(),
        url: url.and_then(address),
        pattern: None,
        found: content.as_array().map(|places| places.len() as u32),
    }
}

/// An address that a person can follow, always in the same form. What only says where somebody came from goes. Nothing if
/// it could lead anywhere else than it seems to.
pub fn address(url: &str) -> Option<String> {
    const MOST: usize = 2_000;
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let scheme = ["https", "http"].into_iter().find(|known| scheme.eq_ignore_ascii_case(known))?;
    let is_plain = |character: char| character.is_ascii_graphic() && !"\"<>\\^`{|}".contains(character);
    if url.len() > MOST {
        return None;
    }
    // An address has no other characters. Some pages use them all the same, and then they stand for their bytes.
    let rest: Cow<'_, str> = match rest.chars().all(is_plain) {
        true => rest.into(),
        false if rest.chars().any(|character| character.is_control() || character.is_whitespace()) => return None,
        false => {
            let mut plain = String::new();
            for character in rest.chars() {
                match is_plain(character) {
                    true => plain.push(character),
                    false => {
                        let mut bytes = [0; 4];
                        let bytes = character.encode_utf8(&mut bytes).bytes();
                        plain.extend(bytes.map(|byte| format!("%{byte:02X}")));
                    }
                }
            }
            plain.into()
        }
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    let host = host.to_ascii_lowercase();
    let name = host.split(':').next().unwrap_or_default();
    // Numbers and these names are for places within somebody's own network.
    let end = name.rsplit('.').next().unwrap_or_default();
    let is_public = end.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && !["local", "localhost", "internal"].contains(&end);
    let is_name = name.contains('.')
        && is_public
        && !name.starts_with('.')
        && host.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte));
    if !is_name {
        return None;
    }
    let (path, fragment) = path.split_once('#').unwrap_or((path, ""));
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let query: Vec<&str> = query.split('&').filter(|part| !part.is_empty() && !part.starts_with("utm_")).collect();
    let mut address = format!("{scheme}://{host}{}", if path.is_empty() { "/" } else { path });
    for (mark, part) in [("?", query.join("&")), ("#", fragment.to_owned())] {
        if !part.is_empty() {
            address += mark;
            address += &part;
        }
    }
    Some(address)
}

/// The host of an [`address`].
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

/// The page that an [`address`] leads to, whichever place in it that is about.
fn page(url: &str) -> &str {
    let page = url.split_once("://").map_or(url, |(_, rest)| rest);
    match page.split_once('#') {
        // Some sites have all of their pages behind this.
        Some((page, place)) if !place.starts_with(['/', '!']) => page,
        _ => page,
    }
}

/// Whether an address of a paper on arXiv leads to what is said about it and not to the paper.
fn is_abstract(url: &str) -> bool {
    ["/abs/", "/format/", "doi.org/"].iter().any(|mark| url.contains(mark))
}

/// What an [`address`] leads to. The same file can have several of them, and an abstract is not the paper.
fn place(url: &str) -> String {
    if let Some((id, version)) = arxiv(url) {
        let kind = if is_abstract(url) { "abs" } else { page(url).split('/').nth(1).unwrap_or_default() };
        return format!("{kind} {id} {}", version.unwrap_or_default());
    }
    doi(url).map_or_else(|| page(url).to_owned(), |doi| doi.to_ascii_lowercase())
}

/// The paper that an address on arXiv is about, and which version of it if the address says so.
fn arxiv(url: &str) -> Option<(String, Option<u32>)> {
    let (_, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    // arXiv also gives each paper a DOI.
    let registered = || {
        let doi = doi(url)?;
        let (own, id) = doi.split_at_checked("10.48550/arxiv.".len())?;
        own.eq_ignore_ascii_case("10.48550/arxiv.").then(|| id.to_owned())
    };
    let path = path.split(['?', '#']).next()?;
    let id = if ["arxiv.org", "www.arxiv.org", "export.arxiv.org"].contains(&host) {
        let kinds = ["abs/", "pdf/", "html/", "format/", "ps/", "src/", "e-print/"];
        kinds.iter().find_map(|kind| path.strip_prefix(kind))?.to_owned()
    } else {
        registered()?
    };
    let id = id.trim_end_matches('/');
    let id = id.strip_suffix(".pdf").unwrap_or(id);
    let (id, version) = match id.rsplit_once('v') {
        Some((id, version)) if version.parse::<u32>().is_ok() => (id, version.parse().ok()),
        _ => (id, None),
    };
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let is_new = id.split_once('.').is_some_and(|(month, number)| {
        month.len() == 4 && (4..=5).contains(&number.len()) && is_number(month) && is_number(number)
    });
    let is_old = id.split_once('/').is_some_and(|(field, number)| {
        let is_field = |byte: u8| byte.is_ascii_alphabetic() || b"-.".contains(&byte);
        !field.is_empty() && field.bytes().all(is_field) && number.len() == 7 && is_number(number)
    });
    // The field within an archive can be left out, and it is the same paper.
    let id = match id.split_once('/') {
        Some((field, number)) if is_old => format!("{}/{number}", field.split('.').next().unwrap_or(field)),
        _ => id.to_owned(),
    };
    (is_new || is_old).then_some((id, version))
}

fn doi(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let doi = decoded(path.split(['?', '#']).next()?);
    let is_there =
        ["doi.org", "dx.doi.org", "www.doi.org"].contains(&host) && doi.starts_with("10.") && doi.contains('/');
    is_there.then_some(doi)
}

/// What a part of an address says in full, if that is something to read.
fn decoded(part: &str) -> String {
    let (mut bytes, mut rest) = (Vec::new(), part.as_bytes());
    while let [first, others @ ..] = rest {
        let code = others.get(..2).filter(|_| *first == b'%').and_then(|code| std::str::from_utf8(code).ok());
        let code = code.and_then(|code| u8::from_str_radix(code, 16).ok());
        bytes.push(code.unwrap_or(*first));
        rest = if code.is_some() { &others[2..] } else { others };
    }
    let text = String::from_utf8(bytes).ok().filter(|text| text.chars().all(|character| character.is_ascii_graphic()));
    text.unwrap_or_else(|| part.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn raw(values: &[Value]) -> Vec<Box<RawValue>> {
        values.iter().map(|value| serde_json::value::to_raw_value(value).unwrap()).collect()
    }

    fn research(values: &[Value]) -> Research {
        Research::of([(7, &Item::Model(raw(values)))])
    }

    #[test]
    fn an_address_always_has_the_same_form_and_leads_where_it_says() {
        for (url, expected) in [
            ("https://arXiv.org/abs/2501.01234", Some("https://arxiv.org/abs/2501.01234")),
            ("HTTPS://example.org", Some("https://example.org/")),
            ("https://example.org/a?utm_source=openai", Some("https://example.org/a")),
            ("https://example.org/a?b=1&utm_source=openai&c=2#d", Some("https://example.org/a?b=1&c=2#d")),
            ("https://example.org/Erdős", Some("https://example.org/Erd%C5%91s")),
            ("https://example.org/a%20b", Some("https://example.org/a%20b")),
            // Neither of these is a place on the web that a person should be sent to.
            ("javascript:alert(1)", None),
            ("file:///C:/secret", None),
            ("ftp://example.org/", None),
            ("https://example.org@evil.example/", None),
            ("https://localhost/", None),
            ("http://127.0.0.1:8080/x", None),
            ("http://192.168.1.1/", None),
            ("http://127.0.0.0x1/", None),
            ("http://169.254.169.254/latest", None),
            ("https://printer.local/", None),
            ("https://a.localhost/", None),
            ("https://", None),
            ("https://.org/", None),
            ("https://exa\u{202e}mple.org/", None),
            ("https://example.org/\u{1b}]8;;evil", None),
            ("https://example.org/a b", None),
            ("oai-weather", None),
            ("", None),
        ] {
            assert_eq!(address(url).as_deref(), expected, "{url:?}");
        }
        assert_eq!(address(&format!("https://example.org/{}", "a".repeat(2_000))), None);
        // What turns the direction of a text around stays visible as its bytes.
        assert_eq!(address("https://example.org/\u{202e}a").as_deref(), Some("https://example.org/%E2%80%AEa"));
    }

    #[test]
    fn a_paper_is_the_same_one_wherever_it_was_opened() {
        for (url, expected) in [
            ("https://arxiv.org/abs/2501.01234v2", Some(("2501.01234", Some(2)))),
            ("https://arxiv.org/pdf/2501.01234.pdf", Some(("2501.01234", None))),
            ("https://arxiv.org/pdf/2501.01234v3", Some(("2501.01234", Some(3)))),
            ("https://export.arxiv.org/abs/math/0309136", Some(("math/0309136", None))),
            // The field within the archive makes no difference.
            ("https://arxiv.org/abs/math.CO/0309136v1#x", Some(("math/0309136", Some(1)))),
            ("https://arxiv.org/abs/hep-th/9901001", Some(("hep-th/9901001", None))),
            ("https://arxiv.org/e-print/2501.01234v1", Some(("2501.01234", Some(1)))),
            ("https://doi.org/10.48550/arXiv.2501.01234", Some(("2501.01234", None))),
            ("https://arxiv.org/list/math.CO/recent", None),
            ("https://arxiv.org/abs/v2", None),
            ("https://arxiv.org.evil.example/abs/2501.01234", None),
        ] {
            let expected = expected.map(|(id, version)| (id.to_owned(), version));
            assert_eq!(arxiv(url), expected, "{url}");
        }
        assert_eq!(doi("https://doi.org/10.4007/annals.2008.167.481").as_deref(), Some("10.4007/annals.2008.167.481"));
        assert_eq!(doi("https://example.org/10.4007/x"), None);
        assert_eq!(doi("https://doi.org/10.1002%2Fcpa.1").as_deref(), Some("10.1002/cpa.1"));
        assert_eq!(doi("https://doi.org/10.1002/(SICI)1097%3C1::X%3E2").as_deref(), Some("10.1002/(SICI)1097<1::X>2"));
        assert_eq!(doi("https://doi.org/10.1002/a%0Ab").as_deref(), Some("10.1002/a%0Ab"));
    }

    /// What a text cites, from the item that this is.
    fn citing(urls: &[&str]) -> Value {
        let cited =
            |url: &&str| json!({"type": "url_citation", "url": url, "title": url, "start_index": 0, "end_index": 1});
        let annotations: Vec<_> = urls.iter().map(cited).collect();
        json!({"type": "message", "content": [{"type": "output_text", "text": "x", "annotations": annotations}]})
    }

    fn opening(url: &str, status: &str) -> Value {
        json!({"type": "web_search_call", "status": status, "action": {"type": "open_page", "url": url}})
    }

    #[test]
    fn a_version_that_was_cited_is_not_the_one_that_was_opened() {
        let (first, third) = ("https://arxiv.org/pdf/2501.01234v1", "https://arxiv.org/abs/2501.01234v3");
        let Research { sources, .. } = research(&[opening(first, "completed"), citing(&[third])]);
        let [paper] = &sources[..] else { panic!("{sources:?}") };
        let shown: Vec<_> = paper.shown().map(|form| (&*form.url, form.version, paper.standing(form))).collect();
        let expected = [
            (first, Some(1), "opened, the paper itself".to_owned()),
            (third, Some(3), "cited, not opened, the abstract page".to_owned()),
        ];
        assert_eq!(shown, expected);
        // An address that names no version has none.
        let Research { sources, .. } =
            research(&[opening(first, "completed"), citing(&["https://arxiv.org/abs/2501.01234"])]);
        assert_eq!(sources[0].forms[1].version, None);
    }

    #[test]
    fn a_place_in_a_page_belongs_to_that_page() {
        let (page, place) = ("https://example.org/a", "https://example.org/a#thm3");
        for steps in [[opening(page, "completed"), citing(&[place])], [citing(&[place]), opening(page, "completed")]] {
            let Research { sources, .. } = research(&steps);
            let [source] = &sources[..] else { panic!("{sources:?}") };
            let form = source.forms.iter().find(|form| form.url == place).unwrap();
            assert_eq!(source.standing(form), "cited, opened");
        }
        // The same file has these addresses as well.
        for (one, other) in [
            ("https://arxiv.org/pdf/2501.01234v2.pdf", "https://export.arxiv.org/pdf/2501.01234v2"),
            ("https://doi.org/10.1002/cpa.1", "https://dx.doi.org/10.1002/CPA.1"),
        ] {
            let Research { sources, .. } = research(&[opening(one, "completed"), citing(&[other])]);
            assert!(sources.len() == 1 && sources[0].forms.iter().all(|form| form.opened), "{sources:?}");
        }
        // Behind these is another page.
        let apart = research(&[opening("https://example.org/#/a", "completed"), citing(&["https://example.org/#/b"])]);
        assert_eq!(apart.sources.len(), 2);
        // The same work can have more than one address.
        let dois = ["https://doi.org/10.1002/CPA.1", "http://dx.doi.org/10.1002/cpa.1"];
        assert_eq!(research(&[citing(&dois)]).sources.len(), 1);
    }

    #[test]
    fn what_has_failed_has_found_nothing() {
        for status in ["failed", "incomplete", "in_progress"] {
            let search = json!({"type": "web_search_call", "status": status, "action": {"type": "search", "query": "one",
                    "sources": [{"type": "url", "url": "https://a.example/"}]}});
            let looked = research(&[search, opening("https://arxiv.org/abs/2601.99999", status)]);
            assert!(looked.sources.is_empty() && looked.queries.is_empty(), "{status}");
            assert!(!looked.is_more_than(&Research::default()), "{status}");
            // That is no more than a guess for a call without an end.
            assert_eq!(looked.counts.failed, if status == "in_progress" { 0 } else { 2 }, "{status}");
        }
    }

    #[test]
    fn every_citation_says_which_address_and_which_text_it_is_about() {
        let (abs, pdf) = ("https://arxiv.org/abs/2501.01234", "https://arxiv.org/pdf/2501.01234v2");
        let plain = json!({"type": "message", "content": [{"type": "output_text", "text": "y", "annotations": []}]});
        let items = [
            Item::Model(raw(&[citing(&[abs])])),
            Item::Model(raw(&[
                plain,
                citing(&[pdf]),
                citing(&[pdf, "https://b\u{fc}cher.example/", "https://a.example/ b"]),
            ])),
        ];
        let research = Research::of((1..).zip(&items));
        let cited: Vec<_> = research.sources[0]
            .citations
            .iter()
            .map(|citation| (citation.item, citation.part, &*citation.url))
            .collect();
        assert_eq!(cited, [(1, 0, abs), (2, 1, pdf), (2, 2, pdf)]);
        // Only what the later one cites stands below it, and what cannot be shown is not kept quiet about.
        let since: Vec<_> = research.cited(1, 2).map(|(_, form)| &*form.url).collect();
        assert_eq!((since, &research.unlisted[..]), (vec![pdf], &[2, 2][..]));
    }

    /// Such a text cites something, and nobody can say what.
    #[test]
    fn a_mark_without_an_address_is_counted_and_not_kept_quiet_about() {
        let text = |annotations: Value| {
            json!({"type": "message", "content": [{"type": "output_text", "annotations": annotations,
                "text": "It holds. \u{e200}cite\u{e202}turn8view0\u{e201} So does this. \u{e200}cite\u{e202}turn6view0\u{e201}"}]})
        };
        let page = "https://a.example/";
        let named = json!([{"type": "url_citation", "url": page, "title": "A", "start_index": 40, "end_index": 50}]);
        let plain = Item::Model(raw(&[text(json!([]))]));
        let escaped = text(json!([])).to_string().replace('\u{e200}', &format!("{}ue200", '\\'));
        let escaped = Item::Model(vec![RawValue::from_string(escaped).unwrap()]);
        let research = Research::of((1..).zip(&[plain, escaped, Item::Model(raw(&[text(named)]))]));
        assert_eq!(research.unlisted, [1, 1, 2, 2, 3, 3]);
        // Where a text without the marks has the place, nobody knows. The address still counts.
        let expected = Citation { item: 3, part: 0, url: page.into(), start: None, end: None, pages: None };
        assert_eq!(research.sources[0].citations, [expected]);
        // What only looks like one is text, without the characters that nobody can see.
        for (text, seen) in [
            ("\u{e200}cite\u{e202}turn 8\u{e201}.", "citeturn 8."),
            ("a \u{e200}b\u{e201} c", "a b c"),
            ("\u{e200}\u{e200}cite\u{e202}turn8view0\u{e201}\u{e202}.", "."),
        ] {
            assert_eq!(Marks::without(text).0, seen);
        }
    }

    #[test]
    fn reading_the_same_page_in_every_window_leads_nowhere() {
        let read = || Item::Model(raw(&[opening("https://a.example/", "completed")]));
        let record = || Item::Guidance(format!("{}.", context::RECORD));
        let items = [read(), record(), read(), record(), read()];
        let until = |count: usize| Research::of((1..).zip(&items[..count]));
        let gets_further: Vec<bool> = [1, 3, 5].map(|count| until(count).is_more_than(&until(count - 1))).into();
        assert_eq!(gets_further, [true, true, false]);
    }

    #[test]
    fn a_long_query_does_not_look_as_if_it_were_all() {
        let search = |query: &str| {
            let call =
                json!({"type": "web_search_call", "status": "completed", "action": {"type": "search", "query": query}});
            research(&[call]).queries.remove(0)
        };
        assert_eq!(search(&"a".repeat(3_000)).len(), 3_000);
        assert!(search(&"a".repeat(5_000)).ends_with("a…"));
    }

    /// Everything that a response of OpenAI can say about this, in one.
    fn openai() -> Vec<Value> {
        vec![
            json!({"type": "reasoning", "id": "rs", "summary": [], "encrypted_content": "web_"}),
            json!({"type": "web_search_call", "id": "ws_1", "status": "completed", "action": {"type": "search",
                "query": "one", "queries": ["one", "two"], "sources": [
                    {"type": "url", "url": "https://arxiv.org/abs/2501.01234"},
                    {"type": "url", "url": "https://example.org/unused"},
                    {"type": "api", "name": "oai-weather"}]}}),
            json!({"type": "web_search_call", "id": "ws_2", "status": "completed",
                "action": {"type": "open_page", "url": "https://arxiv.org/pdf/2501.01234v2"}}),
            json!({"type": "web_search_call", "id": "ws_3", "status": "completed",
                "action": {"type": "find_in_page", "url": "https://arxiv.org/pdf/2501.01234v2", "pattern": "Theorem 3"}}),
            json!({"type": "web_search_call", "id": "ws_4", "status": "failed", "action": {"type": "search"}}),
            json!({"type": "web_search_call", "id": "ws_5", "status": "completed"}),
            json!({"type": "message", "content": [{"type": "output_text", "text": "It holds.", "annotations": [
                {"type": "url_citation", "url": "https://arxiv.org/abs/2501.01234?utm_source=openai",
                    "title": "A  paper\n", "start_index": 0, "end_index": 9},
                {"type": "url_citation", "url": "https://arxiv.org/abs/2501.01234", "title": "Another title",
                    "start_index": 0, "end_index": 9},
                {"type": "url_citation", "url": "https://other.example/", "start_index": 9, "end_index": 2},
                {"type": "url_citation", "url": "javascript:alert(1)", "title": "Bad"}]}]}),
        ]
    }

    #[test]
    fn what_was_consulted_opened_and_cited_stays_apart() {
        let Research { sources, queries, counts, unlisted, .. } = research(&openai());
        assert_eq!(unlisted, [7]);
        assert_eq!(queries, ["one", "two"]);
        let expected = Counts { searches: 2, queries: 2, pages: 1, finds: 1, failed: 1, others: 1, paid: None };
        assert_eq!(counts, expected);
        let [paper, unused, other] = &sources[..] else { panic!("{sources:?}") };
        assert_eq!((paper.arxiv.as_deref(), paper.title(), paper.item), (Some("2501.01234"), Some("A paper"), 7));
        // The abstract and the paper are two things to have read.
        let form = |url: &str, opened: bool, cited| {
            let (title, version) = (Some("A paper".to_owned()).filter(|_| cited), Some(2).filter(|_| opened));
            Form { url: url.into(), title, version, age: None, opened, cited }
        };
        let (page, whole) = ("https://arxiv.org/abs/2501.01234", "https://arxiv.org/pdf/2501.01234v2");
        assert_eq!(paper.forms, [form(page, false, true), form(whole, true, false)]);
        assert_eq!(unused.standing(&unused.forms[0]), "found, not opened");
        assert_eq!(other.standing(&other.forms[0]), "cited, not opened");
        // The same place in the text counts once.
        let cited = |url: &str, start, end| [Citation { item: 7, part: 0, url: url.into(), start, end, pages: None }];
        assert_eq!(paper.citations, cited(page, Some(0), Some(9)));
        assert!(!unused.is_opened() && unused.citations.is_empty() && unused.title().is_none());
        // A range that ends before it begins is none, but the page is cited.
        assert_eq!(other.citations, cited("https://other.example/", None, None));
        assert_eq!((other.title(), other.is_opened()), (None, false));
    }

    #[test]
    fn anthropic_says_the_same_in_its_own_way() {
        let Research { sources, queries, counts, .. } = research(&[
            json!({"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {"query": "one"}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": [
                {"type": "web_search_result", "url": "https://example.org/a", "title": "A", "encrypted_content": "x",
                    "page_age": "April 30, 2026"},
                {"type": "web_search_result", "url": "https://example.org/b", "title": "B", "encrypted_content": "y"}]}),
            json!({"type": "server_tool_use", "id": "srvtoolu_2", "name": "web_search", "input": {"query": "two"}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_2",
                "content": {"type": "web_search_tool_result_error", "error_code": "max_uses_exceeded"}}),
            json!({"type": "server_tool_use", "id": "srvtoolu_3", "name": "web_fetch",
                "input": {"url": "https://example.org/a"}}),
            json!({"type": "web_fetch_tool_result", "tool_use_id": "srvtoolu_3",
                "content": {"type": "web_fetch_result", "url": "https://example.org/a",
                    "content": {"type": "document", "title": "A, in full"}}}),
            // This one has not run.
            json!({"type": "server_tool_use", "id": "srvtoolu_4", "name": "web_fetch",
                "input": {"url": "https://example.org/b"}}),
            json!({"type": "server_tool_use", "id": "srvtoolu_5", "name": "code_execution", "input": {}}),
            json!({"type": "code_execution_tool_result", "tool_use_id": "srvtoolu_5", "content": {}}),
            json!({"type": "text", "text": "It holds.", "citations": [{"type": "web_search_result_location",
                "url": "https://example.org/b", "title": "B", "encrypted_index": "z", "cited_text": "it holds"}]}),
        ]);
        // The other one has failed.
        assert_eq!(queries, ["one"]);
        assert_eq!(counts, Counts { searches: 2, queries: 2, pages: 1, failed: 1, ..Counts::default() });
        let [a, b] = &sources[..] else { panic!("{sources:?}") };
        assert!(a.is_opened() && a.citations.is_empty() && !b.is_opened() && b.citations.len() == 1);
        assert_eq!(a.forms[0].age.as_deref(), Some("April 30, 2026"));
    }

    #[test]
    fn a_page_of_a_document_is_found_by_its_number_in_the_request() {
        let ask = |id: &str, url: &str| json!({"type": "server_tool_use", "id": id, "name": "web_fetch", "input": {"url": url}});
        let page = |id: &str, url: &str, title: Value| {
            json!({"type": "web_fetch_tool_result", "tool_use_id": id, "content": {"type": "web_fetch_result",
                "url": url, "content": {"type": "document", "title": title}}})
        };
        let cite = |index: u32, title: Value, first: u32, end: u32| {
            json!({"type": "text", "text": "x", "citations": [{"type": "page_location", "document_index": index,
                "document_title": title, "start_page_number": first, "end_page_number": end, "cited_text": "y"}]})
        };
        let model = |values: &[Value]| Item::Model(raw(values));
        let (a, b) = ("https://arxiv.org/pdf/2501.01234", "https://example.org/b.pdf");
        let items = [
            model(&[ask("1", a), page("1", a, Value::Null), ask("2", b)]),
            // The provider has only opened this one after something else had been answered.
            model(&[page("2", b, json!("B")), cite(1, json!("B"), 12, 14), cite(0, Value::Null, 3, 4)]),
            // Neither of these is about a document that is there.
            model(&[cite(2, Value::Null, 1, 2), cite(1, json!("C"), 1, 2)]),
            Item::Guidance(context::RECORD.into()),
            model(&[cite(1, json!("B"), 1, 2)]),
        ];
        let research = Research::of((1..).zip(&items));
        let [first, second] = &research.sources[..] else { panic!("{:?}", research.sources) };
        let cited = |item, part, url: &str, pages| {
            [Citation { item, part, url: url.into(), start: None, end: None, pages: Some(pages) }]
        };
        assert_eq!(first.citations, cited(2, 1, a, (3, 3)));
        assert_eq!((second.title(), &second.citations[..]), (Some("B"), &cited(2, 0, b, (12, 13))[..]));
        assert_eq!(research.unlisted, [3, 3, 5]);
        assert!(first.is_opened() && second.is_opened());
        assert_eq!(research.counts, Counts { pages: 2, ..Counts::default() });
        // One of these on its own does not know what the numbers mean, so it names nothing.
        let alone = Research::of_part(&items[1]);
        assert!(alone.sources.iter().all(|source| source.citations.is_empty()) && alone.unlisted.len() == 2);
        let same = || Research::of((1..).zip(&items[..2]));
        assert!(!same().is_more_than(&same()));
        // In a new window nothing of the pages is left, so reading them again is worth it. Finding them again is not.
        assert!(same().is_more_than(&research));
        let found = json!({"type": "web_search_tool_result", "tool_use_id": "9", "content": [{"url": a}]});
        assert!(!Research::of([(6, &model(&[found]))]).is_more_than(&research));
    }

    #[test]
    fn a_step_is_told_in_a_few_words_and_never_in_more_than_is_known() {
        let words = |what, stage, queries: &[&str], url: Option<&str>, pattern: Option<&str>, found| {
            let queries = queries.iter().map(|query| (*query).to_owned()).collect();
            Act { what, stage, queries, url: url.map(str::to_owned), pattern: pattern.map(str::to_owned), found }
                .words()
        };
        let url = Some("https://example.org/a");
        for (told, expected) in [
            (
                words(What::Search, Stage::Done, &["one"], None, None, Some(3)),
                "Searched the web for \"one\": 3 sources",
            ),
            (
                words(What::Search, Stage::Done, &["one", "two", "three"], None, None, Some(1)),
                "Searched the web for \"one\", \"two\" and \"three\": 1 source",
            ),
            (words(What::Search, Stage::Done, &[], None, None, None), "Searched the web"),
            (words(What::Search, Stage::Failed, &["one"], None, None, Some(0)), "A web search for \"one\" has failed"),
            (words(What::Open, Stage::Done, &[], url, None, None), "Opened https://example.org/a"),
            (words(What::Open, Stage::Failed, &[], None, None, None), "Could not open a page"),
            (words(What::Find, Stage::Done, &[], url, Some("x"), None), "Looked for \"x\" in https://example.org/a"),
            (words(What::Other, Stage::Done, &[], None, None, None), "Looked something up on the web"),
        ] {
            assert_eq!(told.as_deref(), Some(expected));
        }
        assert_eq!(words(What::Search, Stage::Begun, &["one"], None, None, None), None);
        assert!(
            What::ALL.into_iter().all(|what| What::named(what.word()) == what) && What::named("new") == What::Other
        );
    }

    #[test]
    fn only_something_new_is_new() {
        let search = |query: &str, url: &str| {
            json!({"type": "web_search_call", "status": "completed",
                "action": {"type": "search", "query": query, "sources": [{"type": "url", "url": url}]}})
        };
        let known = research(&[search("one", "https://example.org/a")]);
        let is_new = |query, url| research(&[search(query, url)]).is_more_than(&known);
        assert!(!is_new("one", "https://example.org/a?utm_source=openai"));
        assert!(is_new("one", "https://example.org/b"));
        // The same places once more are nothing new, whatever was asked.
        assert!(!is_new("two", "https://example.org/a"));
        assert!(!Research::default().is_more_than(&known));
        let is_new = |status: &str, action: Value| {
            research(&[json!({"type": "web_search_call", "status": status, "action": action})]).is_more_than(&known)
        };
        let open = json!({"type": "open_page", "url": "https://example.org/a"});
        assert!(is_new("completed", open.clone()) && !is_new("failed", open));
        let find = json!({"type": "find_in_page", "url": "https://example.org/a", "pattern": "x"});
        assert!(is_new("completed", find.clone()) && !is_new("failed", find));
        // Only if nobody says what came back, another question has to do as a sign.
        assert!(is_new("completed", json!({"type": "search", "query": "two"})));
        assert!(!is_new("completed", json!({"type": "search", "query": "two", "sources": []})));
    }

    #[test]
    fn a_history_without_any_of_it_is_not_even_read() {
        let research = research(&[json!({"type": "message", "content": [{"type": "output_text", "text": "Hello."}]})]);
        assert!(research.sources.is_empty() && !research.counts.is_any());
        assert!(!Counts { paid: Some(0), ..Counts::default() }.is_any());
        assert!(!is_about(r#"{"type":"message","content":[]}"#));
    }

    #[test]
    fn every_search_has_a_price_unless_the_provider_says_otherwise() {
        let mut all = Counts { searches: 3, failed: 1, others: 1, pages: 5, ..Counts::default() };
        assert_eq!(all.priced(), 4);
        all.add(&Counts { searches: 2, failed: 2, paid: Some(0), ..Counts::default() });
        assert_eq!((all.searches, all.failed, all.priced()), (5, 3, 4));
        all.add(&Counts { searches: 1, ..Counts::default() });
        assert_eq!((all.searches, all.priced()), (6, 5));
    }

    #[test]
    fn whoever_allows_more_comes_later() {
        assert!(Web::Off < Web::Cached && Web::Cached < Web::Live && !Web::default().is_on());
        assert!(Web::ALL.into_iter().all(|web| Web::named(web.word()) == Some(web)));
        assert_eq!(Web::named("Live"), None);
    }
}
