//! What a program wants besides Python, and what can become of that before it begins.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Instant;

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

/// Ends the way to a program, from anywhere.
#[derive(Clone, Default)]
pub struct Halt {
    pub cancel: Cancel,
    latest: Arc<Mutex<Option<Instant>>>,
}

impl Halt {
    pub fn stop_at(&self, at: Instant) {
        let mut latest = lock(&self.latest);
        *latest = Some(latest.map_or(at, |earlier| earlier.min(at)));
    }

    pub fn is_over(&self) -> bool {
        self.cancel.tripped() || lock(&self.latest).is_some_and(|at| Instant::now() >= at)
    }

    pub fn check(&self) -> Result<(), Trouble> {
        if self.is_over() { Err(Trouble::new("stopped")) } else { Ok(()) }
    }

    /// When it ends in any case, if that comes before this.
    pub fn sooner(&self, other: Option<Instant>) -> Option<Instant> {
        [*lock(&self.latest), other].into_iter().flatten().min()
    }
}

/// What goes on before a program has ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// pip chooses versions.
    Choosing,
    Getting {
        name: String,
        version: String,
        done: u64,
        all: Option<u64>,
    },
    Unpacking,
    Running,
}

impl Step {
    /// What to say about it where nobody can see how it goes on.
    pub fn words(&self) -> Option<String> {
        match self {
            Self::Choosing => Some("Looking for packages at pypi.org. Ctrl+C stops.".into()),
            Self::Getting { name, version, done: 0, all } => {
                let size = all.map(|bytes| format!(", {}", super::size(bytes))).unwrap_or_default();
                Some(format!("Downloading {name} {version} from pypi.org{size}."))
            }
            Self::Getting { .. } | Self::Unpacking => None,
            Self::Running => Some("Running Python. Ctrl+C stops.".into()),
        }
    }
}

/// Why packages are not here.
#[derive(Debug)]
pub struct Trouble {
    pub code: &'static str,
    /// What else is known about it.
    pub more: String,
    /// What pip has said about it. That can have words in it of whoever has published a package.
    pub said: String,
}

impl Trouble {
    pub fn new(code: &'static str) -> Self {
        Self { code, more: String::new(), said: String::new() }
    }

    pub fn with(self, more: impl Into<String>) -> Self {
        Self { more: more.into(), ..self }
    }

    pub fn quoting(self, said: impl Into<String>) -> Self {
        Self { said: said.into(), ..self }
    }

    /// The same can work if somebody tries again at once.
    pub fn is_passing(&self) -> bool {
        matches!(self.code, "packages_offline" | "packages_damaged")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
