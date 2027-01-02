//! What it would take to get what a program needs and what is not here, before anybody is asked for it.
//!
//! A plan is made without a word to anybody else: from what Lemma knows about its own tools, from the list of libraries that is
//! here, and from a short table of packages that many use. Somebody agrees to a plan and to nothing else. Once it is known what
//! would really come, that is compared with the plan before any of it is downloaded, see [`Plan::covers`].

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::{Value, json};

/// What may happen if a program needs something that is not on this computer. Each of them allows more than the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Acquire {
    /// Nobody looks it up anywhere.
    #[default]
    No,
    /// Only what somebody has agreed to.
    Ask,
    /// The same, but what is in [`COMMON`] comes by itself, up to a limit.
    Common,
    /// Whatever Lemma can get.
    Yes,
}

impl Acquire {
    /// Whether only hosts that have asked for it know of this.
    pub fn is_planned(self) -> bool {
        matches!(self, Self::Ask | Self::Common)
    }
}

impl Serialize for Acquire {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::No => to.serialize_bool(false),
            Self::Yes => to.serialize_bool(true),
            Self::Ask => to.serialize_str("ask"),
            Self::Common => to.serialize_str("common"),
        }
    }
}

impl<'a> Deserialize<'a> for Acquire {
    fn deserialize<D: Deserializer<'a>>(from: D) -> Result<Self, D::Error> {
        match Value::deserialize(from)? {
            Value::Bool(false) => Ok(Self::No),
            Value::Bool(true) => Ok(Self::Yes),
            Value::String(word) if word == "ask" => Ok(Self::Ask),
            Value::String(word) if word == "common" => Ok(Self::Common),
            _ => Err(de::Error::custom("neither true, false, ask nor common")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Of Python.
    Package,
    /// Of C or C++, built or as source code.
    Library,
    Compiler,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Package => "package",
            Self::Library => "library",
            Self::Compiler => "compiler",
        }
    }
}

/// How large something is, as far as anybody here knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Unknown,
    /// Nobody knows, but Lemma takes no more of it.
    UpTo(u64),
    /// The last time that somebody has looked.
    About(u64),
    Exactly(u64),
}

impl Size {
    fn known(self) -> Option<u64> {
        match self {
            Self::Unknown | Self::UpTo(_) => None,
            Self::About(bytes) | Self::Exactly(bytes) => Some(bytes),
        }
    }

    /// As much as it may be before somebody has to be asked again.
    fn most(self, unknown: u64) -> u64 {
        match self {
            Self::Unknown => unknown,
            Self::About(bytes) => bytes.saturating_mul(2),
            Self::UpTo(bytes) | Self::Exactly(bytes) => bytes,
        }
    }
}

/// One thing that is missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub kind: Kind,
    pub name: String,
    pub version: Option<String>,
    /// How people know the place that it comes from.
    pub from: &'static str,
    /// Many use it, or somebody has looked it up here before.
    pub is_familiar: bool,
    pub download: Size,
    pub disk: Size,
}

/// How much something may be that nobody here knows the size of: to download, and on the disk. Most of them are far smaller, and if
/// one is not, somebody is asked again with the real numbers.
const UNKNOWN: [u64; 2] = [50 << 20, 250 << 20];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub components: Vec<Missing>,
    pub most_download: u64,
    pub most_disk: u64,
}

impl Plan {
    pub fn new(components: Vec<Missing>) -> Self {
        let most = |of: fn(&Missing) -> Size, unknown| {
            components.iter().map(|one| of(one).most(unknown)).fold(0, u64::saturating_add)
        };
        let (most_download, most_disk) = (most(|one| one.download, UNKNOWN[0]), most(|one| one.disk, UNKNOWN[1]));
        Self { components, most_download, most_disk }
    }

    /// Nothing if it is not known of each.
    pub fn download(&self) -> Option<u64> {
        self.components.iter().map(|one| one.download.known()).sum()
    }

    pub fn disk(&self) -> Option<u64> {
        self.components.iter().map(|one| one.disk.known()).sum()
    }

    /// Whether somebody who has agreed to this has agreed to that as well, which is what would really come.
    pub fn covers(&self, real: &[Missing]) -> bool {
        let is_meant = |one: &Missing| {
            let planned = self.components.iter().find(|own| own.kind == one.kind && own.name == one.name);
            match planned {
                Some(own) => own.from == one.from && (own.version.is_none() || own.version == one.version),
                // Others need it, from the same place. Who has made it up to be found here has no name that many use.
                None => one.is_familiar && self.components.iter().any(|own| own.from == one.from),
            }
        };
        let sum = |of: fn(&Missing) -> Size| real.iter().filter_map(|one| of(one).known()).fold(0, u64::saturating_add);
        real.iter().all(is_meant)
            && sum(|one| one.download) <= self.most_download
            && sum(|one| one.disk) <= self.most_disk
    }

    /// Whether these are about the same things, whatever is known about them by now.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<_> =
            self.components.iter().map(|one| format!("{} {} {}", one.kind.word(), one.name, one.from)).collect();
        names.sort();
        names
    }

    /// For a program that shows it in its own words.
    pub fn told(&self) -> Value {
        let one = |one: &Missing| {
            json!({"kind": one.kind.word(), "name": one.name, "version": one.version, "from": one.from,
                "familiar": one.is_familiar})
        };
        json!({"components": self.components.iter().map(one).collect::<Vec<_>>(), "download_bytes": self.download(),
            "disk_bytes": self.disk(), "most_download": self.most_download, "most_disk": self.most_disk})
    }
}

/// On what terms something may be downloaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Whatever it takes.
    Any,
    /// No more bytes than this.
    Most(u64),
    /// Only this, because somebody has agreed to it.
    Plan(Plan),
    /// Only what is in [`COMMON`], for this question.
    Common(String),
}

impl Leave {
    /// Whether what would come has to be looked at first.
    pub fn is_bound(&self) -> bool {
        *self != Self::Any
    }

    /// Whether a name that nobody here knows may be looked up.
    pub fn is_agreed(&self) -> bool {
        matches!(self, Self::Plan(_))
    }
}

/// A package that many use: what it is called, and about how many KB it has to download and on the disk.
pub struct Usual {
    pub name: &'static str,
    pub title: &'static str,
    /// It comes by itself if somebody allows that, see [`Acquire::Common`].
    pub is_common: bool,
    kilobytes: [u64; 2],
    /// What comes with it.
    needs: &'static [&'static str],
}

const fn usual(
    name: &'static str,
    title: &'static str,
    is_common: bool,
    kilobytes: [u64; 2],
    needs: &'static [&'static str],
) -> Usual {
    Usual { name, title, is_common, kilobytes, needs }
}

/// What somebody would look for in a list of packages. All that these need is further below.
pub const WANTED: [&str; 6] = ["numpy", "scipy", "sympy", "mpmath", "matplotlib", "pandas"];

/// Those that come by themselves and all that they need, and some more whose size is good to know.
const USUAL: [Usual; 25] = [
    usual("numpy", "NumPy", true, [13_000, 65_000], &[]),
    usual("scipy", "SciPy", true, [39_000, 150_000], &["numpy"]),
    usual("sympy", "SymPy", true, [6_300, 42_000], &["mpmath"]),
    usual("mpmath", "mpmath", true, [550, 4_500], &[]),
    usual(
        "matplotlib",
        "Matplotlib",
        true,
        [8_300, 33_000],
        &[
            "contourpy",
            "cycler",
            "fonttools",
            "kiwisolver",
            "numpy",
            "packaging",
            "pillow",
            "pyparsing",
            "python-dateutil",
            "six",
        ],
    ),
    usual("pandas", "pandas", true, [11_500, 70_000], &["numpy", "python-dateutil", "six", "tzdata"]),
    usual("contourpy", "ContourPy", true, [240, 1_000], &["numpy"]),
    usual("cycler", "cycler", true, [10, 60], &[]),
    usual("fonttools", "fontTools", true, [2_400, 16_000], &[]),
    usual("kiwisolver", "kiwisolver", true, [80, 250], &[]),
    usual("packaging", "packaging", true, [75, 500], &[]),
    usual("pillow", "Pillow", true, [7_200, 18_000], &[]),
    usual("pyparsing", "pyparsing", true, [125, 1_100], &[]),
    usual("python-dateutil", "dateutil", true, [230, 1_200], &["six"]),
    usual("six", "six", true, [12, 110], &[]),
    usual("tzdata", "tzdata", true, [350, 1_500], &[]),
    usual("networkx", "NetworkX", false, [2_100, 18_000], &[]),
    usual("gmpy2", "gmpy2", false, [1_300, 4_000], &[]),
    usual("scikit-learn", "scikit-learn", false, [8_800, 60_000], &["joblib", "numpy", "scipy", "threadpoolctl"]),
    usual("joblib", "joblib", false, [320, 2_600], &[]),
    usual("threadpoolctl", "threadpoolctl", false, [20, 120], &[]),
    usual("statsmodels", "statsmodels", false, [9_800, 75_000], &["numpy", "packaging", "pandas", "patsy", "scipy"]),
    usual("patsy", "Patsy", false, [240, 1_900], &["numpy"]),
    usual("tqdm", "tqdm", false, [80, 600], &[]),
    usual("python-flint", "python-flint", false, [14_000, 45_000], &[]),
];

/// What is known about a package before anybody is asked.
pub fn usually(name: &str) -> Option<&'static Usual> {
    USUAL.iter().find(|one| one.name == name)
}

pub fn is_common(name: &str) -> bool {
    usually(name).is_some_and(|one| one.is_common)
}

impl Usual {
    /// About how many it has to download.
    pub fn bytes(&self) -> u64 {
        self.kilobytes[0] * 1_000
    }

    pub fn download(&self) -> Size {
        Size::About(self.bytes())
    }

    /// And about how many it takes then.
    pub fn unpacked(&self) -> u64 {
        self.kilobytes[1] * 1_000
    }

    pub fn disk(&self) -> Size {
        Size::About(self.unpacked())
    }
}

/// These and everything that they need as far as somebody here knows, each once.
pub fn with_needs<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut left: Vec<&str> = names.into_iter().collect();
    left.reverse();
    let mut all = Vec::new();
    while let Some(name) = left.pop() {
        if !all.contains(&name) {
            all.push(name);
            left.extend(usually(name).into_iter().flat_map(|one| one.needs.iter().rev()));
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, version: Option<&str>, download: Size) -> Missing {
        Missing {
            kind: Kind::Package,
            name: name.into(),
            version: version.map(str::to_owned),
            from: "pypi.org",
            is_familiar: is_common(name),
            download,
            disk: Size::About(10),
        }
    }

    #[test]
    fn four_words_say_how_far_it_goes() {
        let all = [Acquire::No, Acquire::Ask, Acquire::Common, Acquire::Yes];
        let words = ["false", "\"ask\"", "\"common\"", "true"];
        for (one, word) in all.into_iter().zip(words) {
            assert_eq!(serde_json::to_string(&one).unwrap(), word);
            assert_eq!(serde_json::from_str::<Acquire>(word).unwrap(), one);
        }
        assert!(all.is_sorted());
        for wrong in ["\"yes\"", "1", "null", "\"\"", "[]"] {
            assert!(serde_json::from_str::<Acquire>(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn whatever_comes_by_itself_needs_nothing_else() {
        for one in &USUAL {
            for need in one.needs {
                let need = usually(need).unwrap_or_else(|| panic!("nobody knows {need}"));
                assert!(need.is_common || !one.is_common, "{}", one.name);
            }
        }
        assert!(WANTED.iter().all(|name| is_common(name)));
        assert_eq!(with_needs(["pandas"]), ["pandas", "numpy", "python-dateutil", "six", "tzdata"]);
        assert_eq!(with_needs(["nobody", "sympy"]), ["nobody", "sympy", "mpmath"]);
    }

    /// A yes is for what somebody has seen.
    #[test]
    fn a_plan_is_for_nothing_else() {
        let plan = Plan::new(vec![package("sympy", None, Size::About(100)), package("odd", Some("2"), Size::Unknown)]);
        assert_eq!((plan.most_download, plan.download()), (200 + UNKNOWN[0], None));
        let covers = |real: &[Missing]| plan.covers(real);
        let sympy = |bytes| package("sympy", Some("1.14"), Size::Exactly(bytes));
        assert!(covers(&[sympy(150)]));
        assert!(covers(&[sympy(150), package("odd", Some("2"), Size::Exactly(5))]));
        assert!(
            covers(&[sympy(150), package("mpmath", Some("1"), Size::Exactly(5))]),
            "others need it, and many use it"
        );
        assert!(!covers(&[package("odd", Some("3"), Size::Exactly(5))]), "another version");
        assert!(!covers(&[package("odder", Some("3"), Size::Exactly(5))]), "nobody has seen this name");
        assert!(!covers(&[sympy(201 + UNKNOWN[0])]), "too large");
        assert!(!covers(&[Missing { from: "example.org", ..sympy(1) }]), "from somewhere else");
        assert!(!covers(&[Missing { disk: Size::About(u64::MAX), ..sympy(1) }]), "too large once it is unpacked");
        // Once somebody has seen the real numbers, these count to the byte.
        let plan = Plan::new(vec![sympy(150)]);
        assert!(plan.covers(&[sympy(150)]) && !plan.covers(&[sympy(151)]));
        assert_eq!(plan.told()["components"][0]["version"], "1.14");
    }
}
