//! What a program wants besides Python, and what can become of that before it begins.

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Deserialize;

use super::plan::Plan;
#[cfg(windows)]
use super::sandbox::{Desk, Stop};
#[cfg(windows)]
use crate::cancel::OnTrip;
use crate::cancel::{Cancel, lock};

/// So many packages one program can name. They bring others with them.
const MOST: usize = 16;

/// The name of a public package and which versions of it will do. There is no other way to say what somebody wants: no
/// address, no path, no option and no other index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Requirement {
    /// As the index knows it: `Scikit_Learn` is `scikit-learn`.
    pub name: String,
    /// Such as `>=2` and `<3`.
    rules: Vec<String>,
}

impl Requirement {
    pub fn read(text: &str) -> Option<Self> {
        let end = text.find(['=', '<', '>', '!', '~']).unwrap_or(text.len());
        let (name, rules) = text.split_at(end);
        let name = name.trim();
        let is_edge = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
        let is_name = name.len() <= 64
            && is_edge(name.as_bytes().first())
            && is_edge(name.as_bytes().last())
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte));
        let rule = |rule: &str| {
            let rule = rule.trim();
            let sign = ["==", "!=", "<=", ">=", "~=", "<", ">"].into_iter().find(|sign| rule.starts_with(sign))?;
            let version = rule[sign.len()..].trim();
            // Any version that begins like this.
            let first = version.strip_suffix(".*").filter(|_| matches!(sign, "==" | "!="));
            is_version(first.unwrap_or(version)).then(|| format!("{sign}{version}"))
        };
        let rules = rules.split(',').filter(|_| !rules.is_empty());
        let mut rules = rules.map(rule).collect::<Option<Vec<String>>>()?;
        rules.sort();
        let parts = name.split(['.', '_', '-']).filter(|part| !part.is_empty()).collect::<Vec<_>>();
        (is_name && rules.len() <= 4).then(|| Self { name: parts.join("-").to_ascii_lowercase(), rules })
    }

    /// The name at the beginning of what a package says about another one, such as `numpy<3,>=2; python_version > "3"`.
    pub fn leading(text: &str) -> Option<String> {
        let is_part = |part: char| part.is_ascii_alphanumeric() || "._-".contains(part);
        let end = text.find(|part| !is_part(part)).unwrap_or(text.len());
        Self::read(&text[..end]).map(|own| own.name)
    }

    /// All of these, each once. Nothing if one of them is something else.
    pub fn read_all(texts: &[String]) -> Option<Vec<Self>> {
        let mut all = texts.iter().map(|text| Self::read(text)).collect::<Option<Vec<_>>>()?;
        all.sort();
        all.dedup();
        (texts.len() <= MOST).then_some(all)
    }

    /// The same for libraries, some of which have a plus in their names. Whoever leaves that out writes a `p` for it.
    pub fn read_libraries(texts: &[String]) -> Option<Vec<Self>> {
        let plain = |text: &String| {
            let end = text.find(['=', '<', '>', '!', '~']).unwrap_or(text.len());
            text[..end].replace('+', "p") + &text[end..]
        };
        Self::read_all(&texts.iter().map(plain).collect::<Vec<_>>())
    }

    /// The only version that will do, if there is one.
    pub fn exactly(&self) -> Option<String> {
        let version = self.rules.iter().find_map(|rule| rule.strip_prefix("=="))?;
        (!version.ends_with(".*")).then(|| version.to_owned())
    }

    /// Any version will do.
    pub fn is_any(&self) -> bool {
        self.rules.is_empty()
    }

    /// Whether this version will do for certain. Those with letters have rules of their own, so pip has to say. Nobody gets one
    /// from before a release without having said so.
    pub fn is_met_by(&self, version: &str) -> bool {
        if self.is_any() {
            return words(version).all(|word| matches!(word, "post" | "rev" | "r"));
        }
        self.rules.iter().all(|rule| {
            let (sign, wanted) = rule.split_at(rule.find(|part: char| part.is_ascii_digit()).unwrap_or(0));
            if (sign, wanted) == ("==", version) {
                return true;
            }
            let Some(here) = release(version) else { return false };
            let begins = |first: &[u64]| {
                first.iter().zip(here.iter().chain(std::iter::repeat(&0))).all(|(wanted, found)| wanted == found)
            };
            if let Some(first) = wanted.strip_suffix(".*") {
                return release(first).is_some_and(|first| begins(&first) == (sign == "=="));
            }
            let Some(there) = release(wanted) else { return false };
            // 2 and 2.0 are the same.
            let is_same = begins(&there) && here.iter().skip(there.len()).all(|part| *part == 0);
            match sign {
                "==" => is_same,
                "!=" => !is_same,
                "<=" => is_same || here < there,
                ">=" => is_same || here > there,
                "<" => !is_same && here < there,
                ">" => !is_same && here > there,
                _ => there.len() > 1 && (is_same || here > there) && begins(&there[..there.len() - 1]),
            }
        })
    }
}

fn words(version: &str) -> impl Iterator<Item = &str> {
    version.split(|part: char| !part.is_ascii_alphabetic()).filter(|word| !word.is_empty())
}

/// A version with nothing but numbers.
fn release(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse().ok())?).collect()
}

impl fmt::Display for Requirement {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "{}{}", self.name, self.rules.join(","))
    }
}

pub fn is_version(text: &str) -> bool {
    // With any other word it could be a file for pip, as `1.0.zip` is.
    const WORDS: [&str; 13] = ["", "a", "b", "c", "rc", "alpha", "beta", "pre", "preview", "post", "rev", "r", "dev"];
    let mut words = text.split(|part: char| !part.is_ascii_alphabetic());
    text.len() <= 40
        && text.starts_with(|first: char| first.is_ascii_digit())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b".!".contains(&byte))
        && words.all(|word| WORDS.contains(&&*word.to_ascii_lowercase()))
}

/// So much may one program leave at most, in all.
#[cfg(any(windows, test))]
pub const LARGEST: u64 = 8 << 30;

/// A file that a program will leave for later, and how large it may get.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub name: String,
    pub megabytes: u64,
}

impl Output {
    pub fn bytes(&self) -> u64 {
        self.megabytes.saturating_mul(1 << 20)
    }
}

/// Whether a program may use and leave these: few, with harmless names, each once, and not too much in all.
#[cfg(any(windows, test))]
pub fn is_sound(inputs: &[String], outputs: &[Output]) -> bool {
    const MOST: usize = 16;
    let mut names: Vec<_> = outputs.iter().map(|output| output.name.to_ascii_lowercase()).collect();
    names.sort_unstable();
    inputs.len() <= MOST
        && inputs.iter().all(|id| is_id(id))
        && names.len() <= MOST
        && names.windows(2).all(|two| two[0] != two[1])
        && outputs.iter().all(|output| is_name(&output.name) && (1..=LARGEST >> 20).contains(&output.megabytes))
        && outputs.iter().map(Output::bytes).sum::<u64>() <= LARGEST
}

/// Whether this can be the ID of a kept file. Whoever has to decide about it sees it, so it is nothing else.
#[cfg(any(windows, test))]
pub fn is_id(text: &str) -> bool {
    text.strip_prefix("art-")
        .is_some_and(|rest| rest.len() == 12 && rest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// Whether a model may call a file like this. It ends up in a path here, and later on other computers.
#[cfg(any(windows, test))]
pub fn is_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let is_device = matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL")
        || stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|end: char| end.is_ascii_digit());
    (1..=64).contains(&name.len())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && !is_device
}

/// Ends a piece of work from anywhere: the way to a program, the program, and whatever comes after it.
#[derive(Clone, Default)]
pub struct Halt {
    pub cancel: Cancel,
    latest: Arc<Mutex<Option<Instant>>>,
    /// Nobody allows that anything comes from somewhere else for it.
    is_kept_here: bool,
    /// What runs for it. Whoever has ended by now does not mind.
    #[cfg(windows)]
    running: Arc<Mutex<Vec<Stop>>>,
}

impl Halt {
    /// Over as soon as this is.
    pub fn with(cancel: &Cancel) -> Self {
        Self { cancel: cancel.clone(), ..Self::default() }
    }

    /// The same for something that may get nothing from anywhere else.
    pub fn kept_here(self, is_kept_here: bool) -> Self {
        Self { is_kept_here, ..self }
    }

    /// Asked right before anything is sent to a server that programs, tools or packages come from.
    pub fn may_fetch(&self) -> bool {
        !self.is_kept_here
    }

    /// One that ends with this one, and that can be ended before without this one, as long as the second part of this is there.
    #[cfg(windows)]
    pub fn child(&self) -> (Self, OnTrip) {
        let child = Self { cancel: Cancel::default(), ..self.clone() };
        let cancel = child.cancel.clone();
        (child, self.cancel.on_trip(move || cancel.trip()))
    }

    pub fn stop_at(&self, at: Instant) {
        {
            let mut latest = lock(&self.latest);
            *latest = Some(latest.map_or(at, |earlier| earlier.min(at)));
        }
        #[cfg(windows)]
        lock(&self.running).iter().for_each(|stop| stop.stop_at(at));
    }

    /// Where the next thing is watched from that runs in a sandbox. It ends with this, also if somebody says so later.
    #[cfg(windows)]
    pub fn desk(&self) -> (Desk, OnTrip) {
        let desk = Desk::new();
        let stop = desk.stop();
        // Whoever comes with an earlier end finds it here, or has said so by now.
        lock(&self.running).push(stop.clone());
        if let Some(at) = self.sooner(None) {
            stop.stop_at(at);
        }
        (desk, self.cancel.on_trip(move || stop.stop()))
    }

    pub fn is_over(&self) -> bool {
        self.cancel.tripped() || lock(&self.latest).is_some_and(|at| Instant::now() >= at)
    }

    pub fn check(&self) -> Result<(), Trouble> {
        if self.is_over() { Err(Trouble::new("stopped")) } else { Ok(()) }
    }

    /// The same to read, for as long as this is not over.
    pub fn over<R: Read>(&self, from: R) -> impl Read {
        Over(from, self.clone())
    }

    /// The same to write.
    #[cfg(windows)]
    pub fn under<W: Write>(&self, to: W) -> impl Write {
        Over(to, self.clone())
    }

    /// When it ends in any case, if that comes before this.
    pub fn sooner(&self, other: Option<Instant>) -> Option<Instant> {
        [*lock(&self.latest), other].into_iter().flatten().min()
    }
}

struct Over<R>(R, Halt);

impl<R: Read> Read for Over<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // Nobody takes this for something to try again, as `Interrupted` would be.
        if self.1.is_over() { Err(io::ErrorKind::TimedOut.into()) } else { self.0.read(buffer) }
    }
}

impl<W: Write> Write for Over<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.1.is_over() { Err(io::ErrorKind::TimedOut.into()) } else { self.0.write(bytes) }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// What goes on before a program has ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Versions are chosen that go together. Where they come from.
    Choosing(&'static str),
    Getting {
        /// With its version.
        name: String,
        from: &'static str,
        done: u64,
        all: Option<u64>,
    },
    Unpacking,
    /// So many files of some public source code are compiled, of so many.
    Building {
        name: String,
        done: usize,
        all: usize,
    },
    /// A program in this language is compiled.
    Compiling(&'static str),
    /// A program in this language.
    Running(&'static str),
    /// One of Lemma's own checkers looks at files.
    Checking,
    /// Another session has something running, or is getting something. This one comes after it.
    Waiting,
}

impl Step {
    /// The same for a program that shows it in its own words.
    pub fn about(&self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Choosing(from) => json!({"step": "choosing", "from": from}),
            Self::Getting { name, from, done, all } => {
                json!({"step": "downloading", "name": name, "from": from, "done": done, "all": all})
            }
            Self::Unpacking => json!({"step": "unpacking"}),
            Self::Building { name, done, all } => json!({"step": "building", "name": name, "done": done, "all": all}),
            Self::Compiling(language) => json!({"step": "compiling", "language": language}),
            Self::Running(language) => json!({"step": "running", "language": language}),
            Self::Checking => json!({"step": "checking"}),
            Self::Waiting => json!({"step": "waiting"}),
        }
    }

    /// What to say about it where nobody can see how it goes on.
    pub fn words(&self) -> Option<String> {
        match self {
            Self::Choosing(from) => Some(format!("Looking for packages at {from}. Ctrl+C stops.")),
            Self::Getting { name, from, done: 0, all } => {
                let size = all.map(|bytes| format!(", {}", super::size(bytes))).unwrap_or_default();
                Some(format!("Downloading {name} from {from}{size}."))
            }
            Self::Building { name, done: 0, all } => {
                let files = if *all == 1 { "one file".into() } else { format!("{all} files") };
                Some(format!("Compiling the source code of {name}, {files}. Ctrl+C stops."))
            }
            Self::Getting { .. } | Self::Unpacking | Self::Building { .. } | Self::Waiting => None,
            Self::Compiling(language) => Some(format!("Compiling {language}. Ctrl+C stops.")),
            Self::Running(language) => Some(format!("Running {language}. Ctrl+C stops.")),
            Self::Checking => Some("Checking. Ctrl+C stops.".into()),
        }
    }
}

/// Why something could not begin.
#[derive(Debug)]
pub struct Trouble {
    pub code: &'static str,
    /// What else is known about it.
    pub more: String,
    /// What pip has said about it. That can have words in it of whoever has published a package.
    pub said: String,
    /// What would really come, if that is more than somebody has agreed to.
    pub plan: Option<Box<Plan>>,
}

impl Trouble {
    pub fn new(code: &'static str) -> Self {
        Self { code, more: String::new(), said: String::new(), plan: None }
    }

    /// Nothing of this was downloaded, and somebody has to see it first.
    pub fn beyond(plan: Plan) -> Self {
        Self { plan: Some(Box::new(plan)), ..Self::new("acquire_more") }
    }

    pub fn with(self, more: impl Into<String>) -> Self {
        Self { more: more.into(), ..self }
    }

    pub fn quoting(self, said: impl Into<String>) -> Self {
        Self { said: said.into(), ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_harmless_on_every_computer() {
        for name in ["proof.lrat", "a", "K_3-3.json", "com.txt", "x.tar.gz"] {
            assert!(is_name(name), "{name}");
        }
        for name in
            ["", ".x", "-x", "a/b", r"a\b", "a:b", "nul", "NUL.txt", "com1", "a.", "a b", "ä", "..", &"a".repeat(65)]
        {
            assert!(!is_name(name), "{name}");
        }
    }

    #[test]
    fn what_a_program_wants_to_keep_has_limits() {
        let output = |name: &str, megabytes: u64| Output { name: name.into(), megabytes };
        assert!(is_sound(&[], &[output("a.json", 1), output("b", 8191)]));
        for outputs in [
            vec![output("a", 1), output("A", 1)],
            vec![output("a/b", 1)],
            vec![output("a", 0)],
            vec![output("a", u64::MAX)],
            vec![output("a", 8192), output("b", 1)],
            (0..17).map(|at| output(&format!("f{at}"), 1)).collect(),
        ] {
            assert!(!is_sound(&[], &outputs), "{outputs:?}");
        }
        assert!(!is_sound(&vec![String::new(); 17], &[]));
    }

    #[test]
    fn only_a_name_and_versions_are_a_requirement() {
        for (text, read) in [
            ("numpy", "numpy"),
            (" Scikit_Learn ", "scikit-learn"),
            ("ruamel.yaml", "ruamel-yaml"),
            ("numpy >= 2, < 3", "numpy<3,>=2"),
            ("scipy==1.18.1", "scipy==1.18.1"),
            ("scipy==1.18.*", "scipy==1.18.*"),
            ("x~=1.0rc1", "x~=1.0rc1"),
            ("x==1!2.0.post1.dev3", "x==1!2.0.post1.dev3"),
        ] {
            assert_eq!(Requirement::read(text).unwrap().to_string(), read);
        }
        for text in [
            "",
            "-r",
            "--index-url=https://example.org",
            "numpy --pre",
            "a b==1 --x",
            ".",
            "..",
            "./numpy",
            r"C:\numpy",
            r"\\server\share",
            "numpy.whl/",
            "file:///numpy",
            "https://example.org/numpy-1.0-py3-none-any.whl",
            "numpy @ https://example.org/numpy.whl",
            "git+https://example.org/numpy",
            "numpy[all]",
            "numpy; python_version > '3'",
            "numpy==",
            "numpy==1 2",
            "numpy>=2,",
            "numpy>2.*",
            "numpy=2",
            "numpy==$(x)",
            "numpy==1/../2",
            "numpy==1.0.zip",
            "numpy==1.0.tar.gz",
            "numpy==1.0+x.whl",
            "n\u{fc}mpy",
            "numpy\n--pre",
        ] {
            assert_eq!(Requirement::read(text), None, "{text}");
        }
        assert!(Requirement::read(&"n".repeat(65)).is_none());
        let names = |count: usize| (0..count).map(|at| format!("p{at}")).collect::<Vec<_>>();
        assert!(Requirement::read_all(&names(MOST)).is_some() && Requirement::read_all(&names(MOST + 1)).is_none());
        let twice = ["B", "a", "b"].map(str::to_owned);
        assert_eq!(Requirement::read_all(&twice).unwrap().iter().map(|one| &*one.name).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn what_a_package_needs_begins_with_a_name() {
        for (text, name) in [
            ("numpy", "numpy"),
            ("numpy<3,>=2.3.2", "numpy"),
            ("Jinja2[i18n] >=3; extra == \"all\"", "jinja2"),
            ("backports.zoneinfo; python_version<\"3.9\"", "backports-zoneinfo"),
            ("base @ https://example.org/base.whl", "base"),
        ] {
            assert_eq!(Requirement::leading(text).as_deref(), Some(name));
        }
        assert_eq!(Requirement::leading("; x"), None);
    }

    #[test]
    fn a_version_is_compared_like_pip_does_it() {
        for (text, met, not_met) in [
            ("x", &["2.6.0", "2.9.0.post0"][..], &["1.0rc1", "2.0b2", "1.0.dev3"][..]),
            ("x==2.6", &["2.6", "2.6.0", "2.6.0.0"], &["2.6.1", "2.5", "2", "2.6rc1", "2.6.post1"]),
            ("x==2.6rc1", &["2.6rc1"], &["2.6", "2.6rc2"]),
            ("x!=2.6", &["2.6.1", "2"], &["2.6", "2.6.0", "2.7rc1"]),
            ("x>=2.6", &["2.6", "2.6.0", "2.10", "3"], &["2.5.9", "2", "2.7a1"]),
            ("x>2.6", &["2.6.1", "3"], &["2.6", "2.6.0", "2.6.post1", "2.5"]),
            ("x<=2.6", &["2.6.0", "2.5.99", "1"], &["2.6.1", "2.10", "2.6rc1"]),
            ("x<2.6.0", &["2.5", "2"], &["2.6", "2.6.0", "2.6rc1", "10"]),
            ("x~=2.6", &["2.6", "2.7.1"], &["3.0", "2.5", "2.8rc1"]),
            ("x~=2.6.1", &["2.6.1", "2.6.9"], &["2.7", "2.6", "2.6.0"]),
            ("x~=2", &[], &["2", "2.1"]),
            ("x==2.6.*", &["2.6", "2.6.7"], &["2.7", "2", "2.60"]),
            ("x==2.0.*", &["2", "2.0.1"], &["2.1"]),
            ("x!=2.6.*", &["2.7", "2"], &["2.6", "2.6.1"]),
            ("x>=1.13,<2", &["1.14.0"], &["2.0", "1.12"]),
        ] {
            let one = Requirement::read(text).unwrap();
            assert!(met.iter().all(|version| one.is_met_by(version)), "{text} and {met:?}");
            assert!(not_met.iter().all(|version| !one.is_met_by(version)), "{text} and {not_met:?}");
        }
    }
}
