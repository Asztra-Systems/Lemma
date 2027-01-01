//! Whether a theorem proves the statement that was given and not another one, as Lemma sees it itself.
//!
//! Lean writes out both as a list of names, levels, terms and declarations, where each names those before it by number. Here each of
//! them gets the SHA-256 of its form all the way down in the place of its number. So two texts can be compared although neither
//! is in memory, and what both have has the same sum in both. Whether the proof is right is for others to say.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use aws_lc_rs::digest::{SHA256, digest};
use serde_json::{Map, Value};

use super::source::written;

/// No line that Lean writes comes near this.
const LINE: u64 = 64 << 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Compared {
    Same,
    /// What is not the same, or missing.
    Other(String),
    /// One of the texts is not what Lean writes.
    Unreadable,
    Stopped,
}

/// Compares what `theorem` says in both texts, with everything that this needs in order to mean something. For another theorem
/// among that, only what it says counts and not how it was proven.
pub fn compare(asked: &Path, given: &Path, theorem: &str, is_stopped: &dyn Fn() -> bool) -> Compared {
    let read = |path| Text::read(path, is_stopped);
    let (asked, given) = match (read(asked), read(given)) {
        (Ok(asked), Ok(given)) => (asked, given),
        (Err(Trouble::Stopped), _) | (_, Err(Trouble::Stopped)) => return Compared::Stopped,
        _ => return Compared::Unreadable,
    };
    let target = sum("str", &[&NOTHING, theorem.as_bytes()]);
    if asked.missing().is_some() || asked.declared.get(&target).is_none_or(|one| one.is_axiom) {
        return Compared::Unreadable;
    }
    // An axiom of this name would be no proof, and whatever is said in other words has another sum. What both have has to be the
    // same, also where the statement does not need it. The first that is not is the one that the others are made of.
    let is_other = |(name, one): &(&Sum, &Declared)| match given.declared.get(*name) {
        Some(other) => other.says != one.says,
        None => **name == target,
    };
    let other = asked.declared.iter().filter(is_other).map(|(_, one)| (one.name, &asked)).min_by_key(|one| one.0);
    // Everything that the same words need is in both, unless it is missing in one of them.
    match other.or_else(|| given.missing().map(|name| (name, &given))) {
        Some((name, text)) => Compared::Other(text.named(name)),
        None => Compared::Same,
    }
}

type Sum = [u8; 32];
/// That of the name with nothing in it, which all others begin with.
const NOTHING: Sum = [0; 32];

fn sum(kind: &str, parts: &[&[u8]]) -> Sum {
    let mut all = Vec::with_capacity(128);
    for part in [kind.as_bytes()].iter().chain(parts) {
        all.extend((part.len() as u64).to_le_bytes());
        all.extend(*part);
    }
    digest(&SHA256, &all).as_ref().try_into().unwrap_or(NOTHING)
}

/// There can be millions of terms, and a list that has to move to grow would need the memory twice. So this one has blocks.
#[derive(Default)]
struct Sums(Vec<Vec<Sum>>);

impl Sums {
    const BLOCK: usize = 1 << 12;

    fn get(&self, at: usize) -> Option<&Sum> {
        self.0.get(at / Self::BLOCK)?.get(at % Self::BLOCK)
    }

    fn len(&self) -> usize {
        self.0.last().map_or(0, |last| (self.0.len() - 1) * Self::BLOCK + last.len())
    }

    fn push(&mut self, one: Sum) {
        match self.0.last_mut() {
            Some(last) if last.len() < Self::BLOCK => last.push(one),
            _ => {
                let mut new = Vec::with_capacity(Self::BLOCK);
                new.push(one);
                self.0.push(new);
            }
        }
    }
}

impl From<Sum> for Sums {
    fn from(first: Sum) -> Self {
        Self(vec![vec![first]])
    }
}

enum Trouble {
    Stopped,
    Format,
}

/// What a declaration says, and where its name is.
struct Declared {
    name: usize,
    is_axiom: bool,
    says: Sum,
}

/// What stays of a text that was read.
#[derive(Default)]
struct Text {
    declared: HashMap<Sum, Declared>,
    /// Every name with the number of the one before it and its last part.
    names: Vec<(usize, String)>,
    /// Those of what something in the text consists of.
    used: HashSet<usize>,
    sums: Sums,
}

/// The sums of what the lines so far have defined, by their numbers.
#[derive(Default)]
struct Numbers {
    levels: Sums,
    terms: Sums,
}

fn number(value: &Value) -> Result<usize, Trouble> {
    value.as_u64().and_then(|number| number.try_into().ok()).ok_or(Trouble::Format)
}

fn look<'a>(all: &'a Sums, value: &Value) -> Result<&'a Sum, Trouble> {
    all.get(number(value)?).ok_or(Trouble::Format)
}

/// They come one after the other.
fn next(all: &mut Sums, own: &Value, found: Sum) -> Result<(), Trouble> {
    if number(own)? != all.len() {
        return Err(Trouble::Format);
    }
    all.push(found);
    Ok(())
}

fn list(value: &Value) -> Result<&Vec<Value>, Trouble> {
    value.as_array().ok_or(Trouble::Format)
}

impl Text {
    fn read(path: &Path, is_stopped: &dyn Fn() -> bool) -> Result<Self, Trouble> {
        let mut lines = BufReader::with_capacity(1 << 20, File::open(path).map_err(|_| Trouble::Format)?);
        let (mut line, mut count) = (Vec::new(), 0_u64);
        let mut text = Self { names: vec![(0, String::new())], sums: NOTHING.into(), ..Self::default() };
        let mut numbers = Numbers { levels: sum("zero", &[]).into(), terms: Sums::default() };
        loop {
            line.clear();
            if (&mut lines).take(LINE).read_until(b'\n', &mut line).map_err(|_| Trouble::Format)? == 0 {
                return Ok(text);
            }
            count += 1;
            if count.is_multiple_of(4_096) && is_stopped() {
                return Err(Trouble::Stopped);
            }
            if line.last() != Some(&b'\n') {
                return Err(Trouble::Format);
            }
            let Ok(Value::Object(said)) = serde_json::from_slice(&line) else { return Err(Trouble::Format) };
            text.take(&said, &mut numbers)?;
        }
    }

    fn take(&mut self, said: &Map<String, Value>, numbers: &mut Numbers) -> Result<(), Trouble> {
        let mut kinds = said.iter().filter(|(key, _)| !["in", "il", "ie"].contains(&key.as_str()));
        let (Some((kind, about)), None) = (kinds.next(), kinds.next()) else { return Err(Trouble::Format) };
        let kind = kind.as_str();
        if let Some(own) = said.get("in") {
            let before = look(&self.sums, &about["pre"])?;
            // A number is not the same as its digits.
            let (part, name) = match (kind, about["str"].as_str(), about["i"].as_u64()) {
                ("str", Some(part), None) => (part.to_owned(), written(part)),
                ("num", None, Some(part)) => (part.to_string(), part.to_string()),
                _ => return Err(Trouble::Format),
            };
            let found = sum(kind, &[before, part.as_bytes()]);
            self.names.push((number(&about["pre"])?, name));
            return next(&mut self.sums, own, found);
        }
        if let Some(own) = said.get("il") {
            let level = |one: &Value| look(&numbers.levels, one);
            let found = match (kind, about.as_array().map(Vec::as_slice)) {
                ("succ", _) => sum(kind, &[level(about)?]),
                ("max" | "imax", Some([one, two])) => sum(kind, &[level(one)?, level(two)?]),
                ("param", _) => sum(kind, &[look(&self.sums, about)?]),
                _ => return Err(Trouble::Format),
            };
            return next(&mut numbers.levels, own, found);
        }
        if let Some(own) = said.get("ie") {
            let term = |key: &str| look(&numbers.terms, &about[key]).map(<[u8; 32]>::as_slice);
            let found = match kind {
                "bvar" => sum(kind, &[&number(about)?.to_le_bytes()]),
                "natVal" | "strVal" => sum(kind, &[about.as_str().ok_or(Trouble::Format)?.as_bytes()]),
                "sort" => sum(kind, &[look(&numbers.levels, about)?]),
                "const" => {
                    self.used.insert(number(&about["name"])?);
                    let mut parts = vec![look(&self.sums, &about["name"])?.as_slice()];
                    for level in list(&about["us"])? {
                        parts.push(look(&numbers.levels, level)?);
                    }
                    sum(kind, &parts)
                }
                "app" => sum(kind, &[term("fn")?, term("arg")?]),
                // What a variable is called, and whether somebody has to write it, changes nothing about what is said.
                "lam" | "forallE" => sum(kind, &[term("type")?, term("body")?]),
                "letE" => sum(kind, &[term("type")?, term("value")?, term("body")?]),
                "proj" => {
                    self.used.insert(number(&about["typeName"])?);
                    let name = look(&self.sums, &about["typeName"])?;
                    sum(kind, &[name, &number(&about["idx"])?.to_le_bytes(), term("struct")?])
                }
                _ => return Err(Trouble::Format),
            };
            return next(&mut numbers.terms, own, found);
        }
        match kind {
            "meta" => {}
            "axiom" | "def" | "thm" | "opaque" | "quot" => self.declare(kind, about, numbers)?,
            "inductive" => {
                for (part, kind) in [("types", "type"), ("ctors", "constructor"), ("recs", "recursor")] {
                    for one in list(&about[part])? {
                        self.declare(kind, one, numbers)?;
                    }
                }
            }
            _ => return Err(Trouble::Format),
        }
        Ok(())
    }

    fn declare(&mut self, kind: &str, about: &Value, numbers: &Numbers) -> Result<(), Trouble> {
        let says = about.as_object().ok_or(Trouble::Format)?;
        if !["name", "type", "levelParams"].iter().all(|key| says.contains_key(*key)) {
            return Err(Trouble::Format);
        }
        let mut parts = Vec::new();
        for (key, value) in says {
            let many = |known: &Sums| -> Result<Vec<u8>, Trouble> {
                let mut all = Vec::new();
                for one in list(value)? {
                    all.extend(look(known, one)?);
                }
                Ok(all)
            };
            let part = match key.as_str() {
                // How far to unfold first is advice for whoever computes, and how something was proven is for others to look at.
                "hints" => continue,
                "value" if kind == "thm" => continue,
                "name" | "induct" => look(&self.sums, value)?.to_vec(),
                "levelParams" | "all" | "ctors" => many(&self.sums)?,
                "type" | "value" => look(&numbers.terms, value)?.to_vec(),
                "rules" => {
                    let mut rules = Vec::new();
                    for rule in list(value)? {
                        rules.extend(look(&self.sums, &rule["ctor"])?);
                        rules.extend((number(&rule["nfields"])? as u64).to_le_bytes());
                        rules.extend(look(&numbers.terms, &rule["rhs"])?);
                    }
                    rules
                }
                _ if value.is_array() || value.is_object() => return Err(Trouble::Format),
                _ => value.to_string().into_bytes(),
            };
            parts.extend([key.clone().into_bytes(), part]);
        }
        let says = sum(kind, &parts.iter().map(Vec::as_slice).collect::<Vec<_>>());
        let name = number(&about["name"])?;
        let one = Declared { name, is_axiom: kind == "axiom", says };
        // Nothing can be two things.
        let before = self.declared.insert(*look(&self.sums, &about["name"])?, one);
        if before.is_some() { Err(Trouble::Format) } else { Ok(()) }
    }

    /// The first name of something that is used here and that the text does not have.
    fn missing(&self) -> Option<usize> {
        let is_declared = |name: &usize| self.sums.get(*name).is_some_and(|name| self.declared.contains_key(name));
        self.used.iter().copied().filter(|name| !is_declared(name)).min()
    }

    fn named(&self, mut name: usize) -> String {
        let mut parts = Vec::new();
        while name != 0 {
            parts.push(&*self.names[name].1);
            // Every name comes after the one that it begins with.
            name = self.names[name].0;
        }
        parts.reverse();
        parts.join(".")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `inductive T | a`, `def Good : T → Prop := fun _ => True'`, `theorem lemma_check : ∀ t, Good t`, as Lean writes such things.
    const NAMES: &str = r#"{"meta":{"format":{"version":"3.1.0"}}}
{"in":1,"str":{"pre":0,"str":"T"}}
{"in":2,"str":{"pre":1,"str":"a"}}
{"in":3,"str":{"pre":0,"str":"Good"}}
{"in":4,"str":{"pre":0,"str":"lemma_check"}}
{"in":5,"str":{"pre":0,"str":"t"}}
{"in":6,"str":{"pre":0,"str":"Yes"}}
{"in":7,"num":{"pre":6,"i":1}}
{"il":1,"succ":0}
{"ie":0,"sort":1}
{"ie":1,"sort":0}
{"const":{"name":1,"us":[]},"ie":2}
{"const":{"name":6,"us":[]},"ie":3}
{"forallE":{"binderInfo":"default","body":1,"name":5,"type":2},"ie":4}
{"ie":5,"lam":{"binderInfo":"default","body":3,"name":5,"type":2}}
{"const":{"name":3,"us":[]},"ie":6}
{"bvar":0,"ie":7}
{"app":{"arg":7,"fn":6},"ie":8}
{"forallE":{"binderInfo":"default","body":8,"name":5,"type":2},"ie":9}
"#;
    const TYPE: &str = r#"{"inductive":{"ctors":[{"cidx":0,"induct":1,"isUnsafe":false,"levelParams":[],"name":2,"numFields":0,"numParams":0,"type":2}],"recs":[],"types":[{"all":[1],"ctors":[2],"isRec":false,"isUnsafe":false,"levelParams":[],"name":1,"numIndices":0,"numParams":0,"type":0}]}}
"#;
    const YES: &str = r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":6,"type":1}}
"#;
    const GOOD: &str = r#"{"def":{"all":[3],"hints":{"regular":1},"levelParams":[],"name":3,"safety":"safe","type":4,"value":5}}
"#;
    const CLAIM: &str = r#"{"thm":{"all":[4],"levelParams":[],"name":4,"type":9,"value":3}}
"#;

    fn said(asked: &str, given: &str) -> String {
        let folder =
            std::env::temp_dir().join(format!("lemma-same-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&folder).unwrap();
        let paths = [folder.join("asked"), folder.join("given")];
        std::fs::write(&paths[0], asked).unwrap();
        std::fs::write(&paths[1], given).unwrap();
        let word = match compare(&paths[0], &paths[1], "lemma_check", &|| false) {
            Compared::Other(name) => name,
            word => format!("{word:?}").to_lowercase(),
        };
        std::fs::remove_dir_all(&folder).unwrap();
        word
    }

    #[test]
    fn a_theorem_proves_a_statement_only_if_every_word_of_it_means_the_same() {
        let asked = [NAMES, TYPE, YES, GOOD, CLAIM].concat();
        assert_eq!(said(&asked, &asked), "same");
        // Another proof, another name of a variable, other advice for whoever computes, and more than the statement needs.
        let given = asked
            .replace(r#""type":9,"value":3"#, r#""type":9,"value":5"#)
            .replace(r#""pre":0,"str":"t""#, r#""pre":0,"str":"x""#)
            .replace(r#""regular":1"#, r#""regular":7"#);
        let more = r#"{"in":8,"str":{"pre":0,"str":"helper"}}
{"const":{"name":8,"us":[]},"ie":10}
{"thm":{"all":[8],"levelParams":[],"name":8,"type":10,"value":10}}
"#;
        assert_eq!(said(&asked, &(given + more)), "same");
        // The numbers are those of each text and mean nothing.
        let turned = asked
            .replace(r#"{"in":1,"str":{"pre":0,"str":"T"}}"#, "")
            .replace(r#"{"meta":{"format":{"version":"3.1.0"}}}"#, r#"{"in":1,"str":{"pre":0,"str":"T"}}"#)
            .replace("\n\n", "\n");
        assert_eq!(said(&asked, &turned), "same");

        // Another statement.
        assert_eq!(said(&asked, &asked.replace(r#""type":9,"value":3"#, r#""type":8,"value":3"#)), "lemma_check");
        // The same statement, and a word in it means something else.
        assert_eq!(said(&asked, &asked.replace(r#""type":4,"value":5"#, r#""type":4,"value":9"#)), "Good");
        assert_eq!(said(&asked, &asked.replace(r#""safety":"safe""#, r#""safety":"unsafe""#)), "Good");
        assert_eq!(said(&asked, &asked.replace(r#""ctors":[2]"#, r#""ctors":[]"#)), "T");
        assert_eq!(said(&asked, &asked.replace(r#""numFields":0"#, r#""numFields":1"#)), "T.a");
        assert_eq!(said(&asked, &asked.replace(r#""name":6,"type":1"#, r#""name":6,"type":3"#)), "Yes");
        // One of these words is not there at all, or has only a similar name.
        assert_eq!(said(&asked, &[NAMES, TYPE, YES, CLAIM].concat()), "Good");
        assert_eq!(
            said(
                &asked,
                &asked.replace(
                    r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":6"#,
                    r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":7"#
                )
            ),
            "Yes"
        );
        // An axiom with this name is no proof of it.
        let axiom = r#"{"axiom":{"isUnsafe":false,"levelParams":[],"name":4,"type":9}}
"#;
        assert_eq!(said(&asked, &[NAMES, TYPE, YES, GOOD, axiom].concat()), "lemma_check");
        assert_eq!(said(&asked, &[NAMES, TYPE, YES, GOOD].concat()), "lemma_check");
    }

    #[test]
    fn a_text_that_is_not_what_lean_writes_says_nothing() {
        let asked = [NAMES, TYPE, YES, GOOD, CLAIM].concat();
        let long = [&*asked, GOOD].concat();
        for wrong in [
            String::new(),
            asked.trim_end().to_owned(),
            long,
            asked.replace(r#"{"ie":1,"sort":0}"#, r#"{"ie":7,"sort":0}"#),
            asked.replace(r#"{"ie":1,"sort":0}"#, r#"{"ie":1,"sort":99}"#),
            asked.replace(r#"{"ie":1,"sort":0}"#, r#"{"ie":1,"sort":0,"bvar":0}"#),
            asked.replace(r#"{"ie":1,"sort":0}"#, r#"{"ie":1,"new":0}"#),
            asked.replace(r#""safety":"safe""#, r#""safety":{}"#),
            asked.replace(r#"{"ie":1,"sort":0}"#, "no"),
        ] {
            assert_eq!(said(&wrong, &asked), "unreadable", "{wrong}");
            let word = said(&asked, &wrong);
            assert!(word == "unreadable" || wrong.is_empty() && word == "lemma_check", "{word}: {wrong}");
        }
        // The statement needs something that its own text does not have.
        assert_eq!(said(&[NAMES, TYPE, YES, CLAIM].concat(), &asked), "unreadable");
    }
}
