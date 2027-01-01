//! How long one program may run and how much memory it may have at most. The user says so, and a model can only ask for less.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::settings;

/// What counts for the programs of a model, in Python and in C++. Compilers, solvers, proofs and Lemma's own checkers have
/// limits of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Ceiling {
    pub seconds: u64,
    /// In GiB. Missing if each language has what is usual for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_gb: Option<u64>,
}

/// The times that somebody can pick without typing one.
pub const TIMES: [u64; 4] = [300, 900, 1_800, 3_600];
/// Less than this helps nobody, and more than a day is not possible.
pub const SECONDS: std::ops::RangeInclusive<u64> = 60..=86_400;
pub const MEMORIES: [u64; 4] = [1, 2, 4, 8];

impl Default for Ceiling {
    fn default() -> Self {
        Self { seconds: TIMES[0], memory_gb: None }
    }
}

/// A file can say anything. Whatever makes no sense is as it usually is.
impl<'de> Deserialize<'de> for Ceiling {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let said = Value::deserialize(deserializer)?;
        let usual = Self::default();
        let seconds = said["seconds"].as_u64().filter(|seconds| SECONDS.contains(seconds)).unwrap_or(usual.seconds);
        let memory_gb = said["memory_gb"].as_u64().filter(|memory| MEMORIES.contains(memory));
        Ok(Self { seconds, memory_gb })
    }
}

impl Ceiling {
    /// What a program in Python may have. It cannot ask for a part of it.
    pub fn python_gb(&self) -> u64 {
        self.memory_gb.unwrap_or(1)
    }

    /// The most that a program in C++ can ask for.
    pub fn cpp_gb(&self) -> u64 {
        self.memory_gb.unwrap_or(4)
    }

    /// Changes what these words name, such as `30m 4gb`. Without a single mistake in them, or not at all.
    pub fn changed(mut self, words: &str) -> Option<Self> {
        for word in words.to_ascii_lowercase().split_whitespace() {
            let memory = ["gib", "gb", "g"].iter().find_map(|unit| word.strip_suffix(unit));
            match (word, memory) {
                ("default", _) => self = Self::default(),
                ("auto" | "automatic", _) => self.memory_gb = None,
                (_, Some(number)) => {
                    self.memory_gb = Some(number.parse().ok().filter(|memory| MEMORIES.contains(memory))?);
                }
                (word, None) => {
                    let seconds = settings::duration(word)?.as_secs();
                    self.seconds = Some(seconds).filter(|seconds| SECONDS.contains(seconds))?;
                }
            }
        }
        Some(self)
    }

    /// For the model, whose descriptions of the tools say what is usual.
    pub(super) fn note(&self) -> String {
        let Self { seconds, .. } = self;
        let long = match *seconds > TIMES[0] {
            true => {
                " Ask for no more than a program needs. One that runs long should print what it has so far now and then and flush \
                    that, because what it has not said when it ends is lost."
            }
            false => "",
        };
        format!(
            "{NOTE} at most {seconds} seconds now, whatever else you have read about that. `run_python` has up to {} GiB of memory, and \
                `memory_gb` of `run_cpp` is at most {}.{long}",
            self.python_gb(),
            self.cpp_gb()
        )
    }
}

/// Every note about this begins so, and the last one counts.
pub(super) const NOTE: &str = "Lemma note: A program of `run_python` or `run_cpp` can have";

#[cfg(test)]
mod tests {
    use super::*;

    const fn ceiling(seconds: u64, memory_gb: Option<u64>) -> Ceiling {
        Ceiling { seconds, memory_gb }
    }

    #[test]
    fn somebody_changes_what_they_name_and_nothing_else() {
        let usual = Ceiling::default();
        assert_eq!((usual, usual.python_gb(), usual.cpp_gb()), (ceiling(300, None), 1, 4));
        for (words, changed) in [
            ("", usual),
            ("15m", ceiling(900, None)),
            ("8gb", ceiling(300, Some(8))),
            (" 1h  4GiB ", ceiling(3_600, Some(4))),
            ("24h 2g", ceiling(86_400, Some(2))),
            ("60s", ceiling(60, None)),
            ("2h 8gb auto", ceiling(7_200, None)),
            ("2h 8gb default", usual),
        ] {
            assert_eq!(usual.changed(words), Some(changed), "{words}");
        }
        for words in ["59s", "25h", "86401s", "0m", "3gb", "16gb", "0gb", "gb", "-1gb", "4", "30", "30m 4", "forever"] {
            assert_eq!(usual.changed(words), None, "{words}");
        }
        assert_eq!(ceiling(3_600, Some(8)).changed("30m"), Some(ceiling(1_800, Some(8))));
    }

    /// An odd file must not take a limit away, and not the whole settings with it either.
    #[test]
    fn what_makes_no_sense_in_a_file_is_as_usual() {
        let read = |text: &str| serde_json::from_str::<Ceiling>(text).unwrap();
        assert_eq!(read(r#"{"seconds":86400,"memory_gb":8}"#), ceiling(86_400, Some(8)));
        for text in [
            "null",
            "7",
            "[]",
            "{}",
            r#""1h""#,
            r#"{"seconds":0}"#,
            r#"{"seconds":-1}"#,
            r#"{"seconds":1e9}"#,
            r#"{"seconds":86401,"memory_gb":64}"#,
            r#"{"seconds":"3600","memory_gb":"8"}"#,
            r#"{"seconds":18446744073709551616,"memory_gb":3}"#,
        ] {
            assert_eq!(read(text), Ceiling::default(), "{text}");
        }
        for one in [Ceiling::default(), ceiling(5_400, Some(8))] {
            assert_eq!(read(&serde_json::to_string(&one).unwrap()), one);
        }
    }
}
