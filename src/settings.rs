//! What a person chose last: who pays and which model answers. Nothing in here is secret.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::compute::Ceiling;
use crate::connect::Auth;
use crate::engine::Limits;
use crate::helper::Delegation;
use crate::price;
use crate::provider::{Traits, Vendor};
use crate::store::{Count, More};
use crate::vault;
use crate::web::Web;
use crate::workspace::Permission;

/// The content of `cli/settings.json`. Every build keeps what only another one can use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Who pays for new conversations, as [`Auth::setting`] calls it.
    pub auth: Option<String>,
    pub chatgpt: Option<Choice>,
    /// A key for OpenAI.
    pub api_key: Option<Choice>,
    pub anthropic_api_key: Option<Choice>,
    /// The person has seen what using a plan means.
    pub welcomed: bool,
    pub persist: Preset,
    /// How far a model may look around in public, as [`Web::word`] calls it. Missing as long as nobody has said so.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "word")]
    pub web: Option<String>,
    /// What a model may do by itself in the terminal, see [`Settings::permission`]. Missing as long as nobody has said so.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "allowed")]
    pub permission: Option<String>,
    /// Whether a model can use Lean in the terminal, see [`Settings::lean`].
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "word")]
    pub lean: Option<String>,
    /// How far a model may have others help it in the terminal, see [`Settings::delegation`].
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "word")]
    pub delegation: Option<String>,
    /// The most that one program of a model can have. Missing as long as nobody has said so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compute: Option<Ceiling>,
}

/// The words for what a model may do by itself, from the most to the least.
pub const PERMISSIONS: [(&str, Permission); 3] =
    [("auto", Permission::Auto), ("ask", Permission::Ask), ("read-only", Permission::ReadOnly)];

pub fn permission_word(permission: Permission) -> &'static str {
    PERMISSIONS.iter().find(|(_, one)| *one == permission).map_or("read-only", |(word, _)| word)
}

/// Whatever is no word at all is one that nobody knows.
fn word<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Null => None,
        Value::String(word) => Some(word),
        _ => Some(Web::Off.word().into()),
    })
}

/// The same, and nothing is no word that anybody has chosen either.
fn allowed<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Some(word(deserializer)?.unwrap_or_default()))
}

/// What Persist may use for one question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub seconds: u64,
    pub requests: u32,
    /// Such as `2.00`. Missing if there is no limit. A plan has none in any case.
    pub dollars: Option<String>,
}

impl Default for Preset {
    fn default() -> Self {
        let Limits { requests, time, .. } = Limits::standard(true);
        let requests = requests.unwrap_or_default();
        Self { seconds: time.unwrap_or_default().as_secs(), requests, dollars: Some("2.00".into()) }
    }
}

impl Preset {
    /// A file can say anything. Whatever makes no sense is as it usually is.
    pub fn limits(&self) -> Limits {
        let usual = Self::default();
        let seconds = Some(self.seconds).filter(|seconds| (1..=DAY).contains(seconds)).unwrap_or(usual.seconds);
        let cost = |dollars: &Option<String>| dollars.as_deref().map(str::trim).and_then(price::amount);
        Limits {
            requests: Some(if self.requests > 0 { self.requests } else { usual.requests }),
            time: Some(Duration::from_secs(seconds)),
            cost: if self.dollars.is_some() { cost(&self.dollars).or_else(|| cost(&usual.dollars)) } else { None },
        }
    }

    /// Changes what these words name, such as `30m 40 $5`. Without a single mistake in them, or not at all.
    pub fn changed(&self, words: &str) -> Option<Self> {
        let mut preset = self.clone();
        for word in words.split_whitespace() {
            match word {
                "default" => preset = Self::default(),
                "$off" => preset.dollars = None,
                word if word.starts_with('$') => {
                    preset.dollars = Some(price::dollars(price::amount(word)?, false).split_off(1));
                }
                word => match duration(word) {
                    Some(time) => preset.seconds = time.as_secs(),
                    None => preset.requests = word.parse().ok().filter(|requests| *requests > 0)?,
                },
            }
        }
        Some(preset)
    }
}

/// Reads how much more a question may use, such as `15m 10 $2`. Without a single mistake, or not at all.
pub fn more(words: &str) -> Option<More> {
    let mut more = More::default();
    for word in words.split_whitespace() {
        if word.starts_with('$') {
            more.cost = Some(price::amount(word)?);
        } else if let Some(time) = duration(word) {
            more.time = Some(time);
        } else {
            more.requests = Some(Count::Of(word.parse().ok().filter(|requests| *requests > 0)?));
        }
    }
    Some(more)
}

const DAY: u64 = 86_400;

/// Whole seconds, minutes or hours, up to a day.
pub fn duration(text: &str) -> Option<Duration> {
    let unit = match text.chars().next_back()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    };
    let seconds = text[..text.len() - 1].parse::<u64>().ok()?.checked_mul(unit)?;
    (1..=DAY).contains(&seconds).then(|| Duration::from_secs(seconds))
}

impl Settings {
    /// How far a model may look around in public in a conversation. A word that nobody knows allows nothing.
    pub fn web(&self) -> Web {
        self.web.as_deref().map_or(Web::Live, |word| Web::named(word).unwrap_or_default())
    }

    /// What a model may do by itself in the terminal. A word that nobody knows allows nothing.
    pub fn permission(&self) -> Permission {
        let known = |word: &str| PERMISSIONS.iter().find(|(known, _)| *known == word).map(|(_, one)| *one);
        self.permission.as_deref().map_or(Permission::Auto, |word| known(word).unwrap_or(Permission::ReadOnly))
    }

    /// Whether a model can use Lean if that is here. Only somebody who has said so gets that.
    pub fn lean(&self) -> bool {
        self.lean.as_deref() == Some("on")
    }

    /// How far a model may have others help it. Only somebody who has said so gets that, in a word that is known here.
    pub fn delegation(&self) -> Delegation {
        self.delegation.as_deref().and_then(Delegation::named).unwrap_or_default()
    }

    /// What was chosen for this way to pay.
    pub fn choice(&mut self, auth: Auth) -> &mut Option<Choice> {
        match auth {
            #[cfg(feature = "chatgpt")]
            Auth::ChatGpt => &mut self.chatgpt,
            Auth::ApiKey(Vendor::OpenAi) => &mut self.api_key,
            Auth::ApiKey(Vendor::Anthropic) => &mut self.anthropic_api_key,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// The ChatGPT account. A key has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub model: String,
    /// The model's name for people.
    pub name: String,
    pub effort: Option<String>,
    /// What the provider said about the model when it was chosen, if it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traits: Option<Traits>,
}

impl Choice {
    /// The same payer with another model or effort. Whoever names a model that nobody has chosen here gets what Lemma
    /// knows about it, which can be nothing.
    pub fn with(self, vendor: Vendor, model: Option<&str>, effort: Option<&str>) -> Self {
        let choice = match model {
            Some(model) if model != self.model => {
                let known = vendor.facts().models.iter().find(|(id, _)| *id == model);
                let name = known.map_or(model, |(_, name)| name).to_owned();
                Self { model: model.into(), name, traits: None, ..self }
            }
            _ => self,
        };
        let effort = effort.map(str::to_owned).or(choice.effort);
        Self { effort, ..choice }
    }

    /// What the model can do, as far as anybody knows. What was saved before Lemma asked how much a model can take says
    /// nothing about that.
    pub fn traits(&self, vendor: Vendor) -> Traits {
        let known = (vendor.facts().traits)(&self.model);
        match self.traits.clone() {
            Some(said) => {
                let (context, output) = (said.context.or(known.context), said.output.or(known.output));
                Traits { context, output, images: said.images.or(known.images), ..said }
            }
            None => known,
        }
    }
}

/// Settings that are missing count as no choice at all. Those that nobody can read count as that as well, but they can have
/// said that the web is off or that nothing may run.
pub fn load(home: &Path) -> Settings {
    let unreadable = || Settings {
        web: Some(Web::Off.word().into()),
        permission: Some(permission_word(Permission::ReadOnly).into()),
        ..Settings::default()
    };
    match vault::read(&path(home)) {
        Ok(content) => serde_json::from_slice(&content).unwrap_or_else(|_| unreadable()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Settings::default(),
        Err(_) => unreadable(),
    }
}

/// Changes what was saved last, which may be the work of another process.
pub fn update(home: &Path, change: impl FnOnce(&mut Settings)) -> io::Result<()> {
    let path = path(home);
    let _lock = vault::lock(&path, vault::MOMENT)?;
    let mut settings = load(home);
    change(&mut settings);
    vault::replace(&path, &serde_json::to_vec_pretty(&settings)?)
}

fn path(home: &Path) -> PathBuf {
    home.join("cli/settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn changes_from_two_windows_are_both_kept() {
        let home = std::env::temp_dir().join(format!("lemma-settings-{}-both", std::process::id()));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for number in 0..100 {
                    let auth = Some(number.to_string());
                    update(&home, |settings| settings.auth = auth.clone()).unwrap();
                    assert_eq!(load(&home).auth, auth);
                }
            });
            scope.spawn(|| {
                for number in 0..100 {
                    let welcomed = number % 2 == 0;
                    update(&home, |settings| settings.welcomed = welcomed).unwrap();
                    assert_eq!(load(&home).welcomed, welcomed);
                }
            });
        });
        fs::remove_dir_all(&home).unwrap();
    }

    /// Lemma has not always asked how much a model can take.
    #[test]
    fn an_older_choice_knows_how_long_a_request_can_be() {
        let model = "claude-sonnet-5-6";
        let saved = |traits| Choice {
            account: None,
            model: model.into(),
            name: model.into(),
            effort: None,
            traits: Some(serde_json::from_value(traits).unwrap()),
        };
        let known = (Vendor::Anthropic.facts().traits)(model);
        assert!(known.context.is_some() && known.output.is_some());
        let old = saved(serde_json::json!({"efforts": ["low"], "tools": true})).traits(Vendor::Anthropic);
        assert_eq!((old.context, old.output, old.efforts.len()), (known.context, known.output, 1));
        let own = saved(serde_json::json!({"context": 50_000, "output": 8_000})).traits(Vendor::Anthropic);
        assert_eq!((own.context, own.output), (Some(50_000), Some(8_000)));
    }

    #[test]
    fn only_a_known_word_allows_something() {
        let of = |text: &str| serde_json::from_str::<Settings>(text).unwrap().permission();
        assert_eq!(of("{}"), Permission::Auto);
        for (word, permission) in PERMISSIONS {
            assert_eq!(of(&format!(r#"{{"permission":"{word}"}}"#)), permission);
            assert_eq!(permission_word(permission), word);
        }
        for text in
            [r#"{"permission":"Auto"}"#, r#"{"permission":""}"#, r#"{"permission":1}"#, r#"{"permission":null}"#]
        {
            assert_eq!(of(text), Permission::ReadOnly, "{text}");
        }
        let home = std::env::temp_dir().join(format!("lemma-settings-{}-permission", std::process::id()));
        assert_eq!(load(&home).permission(), Permission::Auto);
        fs::create_dir_all(home.join("cli")).unwrap();
        fs::write(path(&home), "{").unwrap();
        assert_eq!(load(&home).permission(), Permission::ReadOnly, "nobody can tell what this has said");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn lean_is_off_unless_somebody_has_said_so() {
        let of = |text: &str| serde_json::from_str::<Settings>(text).unwrap_or_default().lean();
        assert!(of(r#"{"lean": "on"}"#));
        for text in ["{}", r#"{"lean": "off"}"#, r#"{"lean": "On"}"#, r#"{"lean": true}"#, r#"{"lean": null}"#] {
            assert!(!of(text), "{text}");
        }
    }

    #[test]
    fn durations_have_a_unit_and_a_ceiling() {
        for (text, seconds) in [("1s", Some(1)), ("15m", Some(900)), ("24h", Some(86_400))] {
            assert_eq!(duration(text), seconds.map(Duration::from_secs), "{text}");
        }
        for text in ["", "m", "15", "0s", "25h", "1.5h", "-1m", "15 m", "99999999999999999999h", "1é"] {
            assert_eq!(duration(text), None, "{text}");
        }
    }

    #[test]
    fn whoever_adds_something_says_exactly_what() {
        let minutes = |minutes: u64| Some(Duration::from_secs(minutes * 60));
        let all = More { requests: Some(Count::Of(10)), time: minutes(15), cost: Some(2 * price::DOLLAR) };
        assert_eq!((more("15m 10 $2"), more(" $2  10 15m")), (Some(all), Some(all)));
        assert_eq!(more("5"), Some(More { requests: Some(Count::Of(5)), ..More::default() }));
        assert_eq!(more(""), Some(More::default()));
        for words in ["0", "-1", "$0", "$off", "default", "25h", "10 more", "2$"] {
            assert_eq!(more(words), None, "{words}");
        }
    }

    #[test]
    fn what_persist_may_use_is_changed_word_by_word() {
        let usual = Preset::default();
        let limits = |requests, minutes: u64, dollars: Option<i64>| Limits {
            requests: Some(requests),
            time: Some(Duration::from_secs(minutes * 60)),
            cost: dollars.map(|dollars| dollars * price::DOLLAR),
        };
        assert_eq!(usual.limits(), limits(24, 15, Some(2)));
        let changed = |words: &str| usual.changed(words).map(|preset| preset.limits());
        assert_eq!(changed("30m 40 $5"), Some(limits(40, 30, Some(5))));
        assert_eq!(changed("$off"), Some(limits(24, 15, None)));
        assert_eq!(changed("  2h "), Some(limits(24, 120, Some(2))));
        assert_eq!(usual.changed("$off 3").unwrap().changed("default"), Some(usual.clone()));
        for words in ["0", "-1", "$0", "$", "$x", "25h", "40 requests", "30m 40 $5 or so", "5$"] {
            assert_eq!(changed(words), None, "{words}");
        }
        // An odd file must not take a limit away.
        let odd = Preset { seconds: 0, requests: 0, dollars: Some("much".into()) };
        assert_eq!(odd.limits(), usual.limits());
        let read = |text: &str| serde_json::from_str::<Settings>(text).unwrap().persist.limits();
        assert_eq!(read("{}"), usual.limits());
        assert_eq!(read(r#"{"persist":{"dollars":" 0.25 "}}"#).cost, Some(price::DOLLAR / 4));
        assert_eq!(read(r#"{"persist":{"dollars":null}}"#).cost, None);
    }

    #[test]
    fn whoever_has_not_said_no_can_look_around() {
        let read = |text: &str| serde_json::from_str::<Settings>(text).unwrap().web();
        assert_eq!(
            (read("{}"), read(r#"{"web":"cached"}"#), read(r#"{"web":"off"}"#)),
            (Web::Live, Web::Cached, Web::Off)
        );
        for odd in [r#""everything""#, "false", r#"{"mode":"off"}"#, "1"] {
            assert_eq!(read(&format!(r#"{{"web":{odd}}}"#)), Web::Off, "{odd}");
        }
        assert_eq!(read(r#"{"web":null}"#), Web::Live);
        // And nothing else is lost over it.
        let odd: Settings = serde_json::from_str(r#"{"auth":"api_key","web":false}"#).unwrap();
        assert_eq!(odd.auth.as_deref(), Some("api_key"));
        // Nothing about it is written down before somebody chooses.
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("web"));
    }

    #[test]
    fn a_change_leaves_everything_else_alone() {
        let home = std::env::temp_dir().join(format!("lemma-settings-{}", std::process::id()));
        let choice =
            |model: &str| Choice { account: None, model: model.into(), name: model.into(), effort: None, traits: None };
        assert_eq!(load(&home), Settings::default());
        update(&home, |settings| settings.chatgpt = Some(Choice { account: Some("a".into()), ..choice("m1") }))
            .unwrap();
        update(&home, |settings| settings.api_key = Some(choice("m2"))).unwrap();
        let saved = load(&home);
        assert_eq!(saved.chatgpt.unwrap().account.as_deref(), Some("a"));
        assert_eq!(saved.api_key, Some(choice("m2")));

        // Nobody has to repair a broken file by hand.
        let file = home.join("cli/settings.json");
        for broken in ["", "{", "[7]", r#"{"api_key":{"model":7}}"#] {
            fs::write(&file, broken).unwrap();
            // It can have said that the web is off, and that nothing may run.
            let (web, permission) = (Some("off".into()), Some("read-only".into()));
            let unreadable = Settings { web, permission, ..Settings::default() };
            assert_eq!(load(&home), unreadable, "{broken}");
        }
        update(&home, |settings| settings.auth = Some("api_key".into())).unwrap();
        assert_eq!(load(&home).auth.as_deref(), Some("api_key"));
        fs::remove_dir_all(&home).unwrap();
    }
}
