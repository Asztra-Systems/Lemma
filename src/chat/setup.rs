//! The dialogs that connect a conversation: who pays, signing in, keys, models and efforts.

use std::sync::Arc;

use zeroize::Zeroizing;

use super::{Ask, Chat, Command, Leave};
#[cfg(feature = "chatgpt")]
use crate::chatgpt::{Account, State};
use crate::connect::{self, Auth, CLI_KEY, Services};
use crate::engine::{Conversation, Failure};
use crate::http::is_harmless;
use crate::openai::{EFFORTS, Listed, MODELS, list_models};
use crate::os::{self, Typed};
use crate::screen::{self, Place};
use crate::settings::{self, Choice};
use crate::turn::Reason;
use crate::vault::MOMENT;

#[cfg(feature = "chatgpt")]
const PLAN: &str = "\
Continue with ChatGPT

Lemma CLI answers with the models of your ChatGPT plan. That uses what your plan \
includes, or your credits balance. Lemma itself charges nothing.
Your messages, and what Lemma adds to them, go to OpenAI and nowhere else.
Your email address and sign-in stay on this computer, encrypted for you.
Manage usage: https://chatgpt.com/settings/usage
/logout ends the connection. So does disconnecting Lemma in ChatGPT's settings.";
#[cfg(feature = "chatgpt")]
const AGREE: &str = "Press Enter to open your browser. Ctrl+C goes back.";
#[cfg(feature = "chatgpt")]
const WELCOME: &str = "\
You're using your ChatGPT plan
Questions that you ask in Lemma now use your plan.
Manage usage: https://chatgpt.com/settings/usage";
#[cfg(feature = "chatgpt")]
const UNCONFIRMED: &str = "\
You are signed out on this computer, but OpenAI has not confirmed the end of the \
session. To be sure, disconnect Lemma in ChatGPT's settings.";

const KEY: &str = "\
Use an OpenAI API key

OpenAI bills the owner of the key for every answer. Lemma itself charges nothing.
Your messages, and what Lemma adds to them, go to OpenAI and nowhere else.
The key stays on this computer, encrypted for you. /logout deletes it.
Your keys: https://platform.openai.com/settings/organization/api-keys";
const PASTE: &str = "Paste the key and press Enter. It stays invisible.";
const VISIBLE: &str = "\
This terminal cannot hide what you type, so no key can be entered here. \
Start Lemma in Windows Terminal or PowerShell instead.";
const KEEP: &str = "Press Enter alone to keep the saved key.";
const DELETED: &str = "\
The key is deleted from this computer. It works elsewhere until you delete it at \
https://platform.openai.com/settings/organization/api-keys";

const SEVERAL: &str = "That was more than one line, so none of it was used. Try again.";
const BACK: &str = "Ctrl+C goes back.";
const ASKING: &str = "Asking which models you can use. Ctrl+C cancels.";
const ONLY_A_DEMO: &str = "The demo has no account and no other model.";
/// How many models the menu for a key shows. Others can be typed.
const OFFERED: usize = 4;

/// What a person answered. `None` means that they went back.
type Answer<T> = Result<Option<T>, Leave>;

/// The models that a payer can use. A restricted key may not tell.
type Models = Option<Vec<Listed>>;

enum Payer {
    /// A known account, or a new one.
    #[cfg(feature = "chatgpt")]
    Plan(Option<Account>),
    Key,
}

impl Chat {
    /// Connects with what was chosen last, without asking anybody.
    pub(super) fn resume(&mut self) -> Result<(), Failure> {
        let Some(services) = &self.services else { return Ok(()) };
        let (auth, choice) = connect::chosen(services, None)?;
        let connection = connect::open(services, auth, &choice);
        self.used = Some((auth, choice));
        self.connection = Some(connection?);
        Ok(())
    }

    /// Lets the person choose who pays. Going back without any connection means leaving.
    pub(super) fn account(&mut self) -> Result<(), Leave> {
        let Some(services) = self.services.clone() else {
            self.note(ONLY_A_DEMO);
            return Ok(());
        };
        while let Some(payer) = self.choose_payer(&services)? {
            let is_done = match payer {
                #[cfg(feature = "chatgpt")]
                Payer::Plan(account) => self.use_plan(&services, account)?,
                Payer::Key => self.use_key(&services)?,
            };
            // With only one way to pay there was no menu to go back to.
            if is_done || cfg!(not(feature = "chatgpt")) {
                break;
            }
        }
        if self.connection.is_some() { Ok(()) } else { Err(Leave) }
    }

    /// Lets the person choose another model for the same payer.
    pub(super) fn model(&mut self) -> Result<(), Leave> {
        let Some((services, auth, used)) = self.current() else { return Ok(()) };
        let account = used.account;
        self.note(ASKING);
        let answer = self.keyboard.attend(|cancel| connect::models(&services, auth, account.as_deref(), cancel));
        if let Some(models) = self.understand(auth, answer, Place::Conversation)
            && let Some(choice) = self.choose_model(auth, account, models)?
        {
            self.adopt(&services, auth, choice);
        }
        Ok(())
    }

    pub(super) fn effort(&mut self) -> Result<(), Leave> {
        let Some((services, auth, choice)) = self.current() else { return Ok(()) };
        let Some(current) = EFFORTS.iter().position(|(effort, _)| choice.effort.as_deref() == Some(effort)) else {
            self.note("Lemma does not know which efforts this model offers, so the model decides.");
            return Ok(());
        };
        let names = EFFORTS.iter().enumerate().map(|(index, (_, name))| marked(name, index == current));
        let names: Vec<_> = names.collect();
        if let Some(index) = self.choose("How much should the model think?", &names, current, BACK)? {
            self.adopt(&services, auth, Choice { effort: Some(EFFORTS[index].0.into()), ..choice });
        }
        Ok(())
    }

    /// Ends the connection at once. What was said stays, in case the same account comes back.
    pub(super) fn logout(&mut self) -> Result<(), Leave> {
        let Some((services, auth, used)) = self.current() else { return Ok(()) };
        match (auth, used.account.unwrap_or_default()) {
            #[cfg(feature = "chatgpt")]
            (Auth::ChatGpt, account) => {
                self.note("Signing out.");
                if !self.sign_out(&services, &account, Place::Conversation) {
                    return Ok(());
                }
            }
            (Auth::ApiKey, _) => {
                let is_deleted = services.vault.lock(CLI_KEY, MOMENT).and_then(|key| services.vault.remove(&key));
                if is_deleted.is_err() {
                    self.explain(&storage_unavailable(), Place::Conversation);
                    return Ok(());
                }
                self.paper.say(DELETED);
                // Nobody can tell whether the next key belongs to the same payer.
                self.used = None;
            }
        }
        self.connection = None;
        Ok(())
    }

    /// Returns whether the account is signed out afterwards, at least on this computer.
    #[cfg(feature = "chatgpt")]
    fn sign_out(&self, services: &Services, account: &str, place: Place) -> bool {
        let answer = self.keyboard.attend(|cancel| services.chatgpt.sign_out(account, cancel));
        match &answer {
            Ok(true) => self.paper.say("Signed out of ChatGPT."),
            Ok(false) => self.paper.say(UNCONFIRMED),
            Err(failure) => self.explain(failure, place),
        }
        answer.is_ok()
    }

    #[cfg(not(feature = "chatgpt"))]
    fn choose_payer(&mut self, _: &Services) -> Answer<Payer> {
        Ok(Some(Payer::Key))
    }

    #[cfg(feature = "chatgpt")]
    fn choose_payer(&mut self, services: &Services) -> Answer<Payer> {
        // If the storage cannot be used, whatever is chosen will say so.
        let accounts = || services.chatgpt.accounts().unwrap_or_default();
        for account in accounts().iter().filter(|account| account.state == State::Leaving) {
            // Lemma ended in the middle of this, or had something more urgent to do.
            self.hint(&format!("Finishing the sign-out of {}.", account.label));
            self.sign_out(services, &account.id, Place::Menu);
        }
        let accounts = accounts();
        let has_key = services.vault.list("cli").is_ok_and(|names| names.iter().any(|name| name == CLI_KEY));
        let title = if accounts.is_empty() && !has_key {
            "Connect a model to begin."
        } else if self.conversation.items.is_empty() {
            "Choose who pays."
        } else {
            "Choose who pays. Another choice starts a new conversation."
        };
        let is_connected = self.connection.is_some();
        let (mut names, mut payers, mut default) = (Vec::new(), Vec::new(), 0);
        for account in accounts {
            let is_used = self.last(Auth::ChatGpt, Some(&account.id)).is_some();
            if is_used {
                default = names.len();
            }
            let state = match account.state {
                State::Ready if is_used && is_connected => " · in use",
                State::Ready => "",
                State::PlanOff => " · plan use is off",
                State::Leaving | State::SignedOut => " · signed out",
            };
            names.push(format!("ChatGPT plan · {}{state}", account.label));
            payers.push(Payer::Plan(Some(account)));
        }
        let new = if names.is_empty() { "Continue with ChatGPT · uses your plan" } else { "Another ChatGPT account" };
        names.push(new.into());
        payers.push(Payer::Plan(None));
        let is_used = self.last(Auth::ApiKey, None).is_some();
        if is_used {
            default = names.len();
        }
        let key = match (has_key, is_used && is_connected) {
            (true, true) => "OpenAI API key · in use",
            (true, false) => "OpenAI API key · saved",
            (false, _) => "Use an OpenAI API key · billed to its owner",
        };
        names.push(key.into());
        payers.push(Payer::Key);
        let exit = self.exit();
        Ok(self.choose(title, &names, default, exit)?.map(|index| payers.swap_remove(index)))
    }

    /// Returns whether the plan is in use afterwards.
    #[cfg(feature = "chatgpt")]
    fn use_plan(&mut self, services: &Services, account: Option<Account>) -> Result<bool, Leave> {
        let account = match account {
            Some(account) if account.state == State::Ready => account,
            known => match self.sign_in(services, known.as_ref())? {
                Some(account) => account,
                None => return Ok(false),
            },
        };
        let account = Some(account.id);
        let choice = match self.remembered(services, Auth::ChatGpt, account.as_deref()) {
            None => self.ask_for_model(services, Auth::ChatGpt, account)?,
            choice => choice,
        };
        let is_used = choice.is_some_and(|choice| self.adopt(services, Auth::ChatGpt, choice));
        if is_used && !settings::load(&services.home).welcomed {
            self.present(WELCOME);
            // If this cannot be saved, the worst that follows is another welcome.
            let _ = settings::update(&services.home, |settings| settings.welcomed = true);
        }
        Ok(is_used)
    }

    #[cfg(feature = "chatgpt")]
    fn sign_in(&mut self, services: &Services, known: Option<&Account>) -> Answer<Account> {
        if services.vault.check().is_err() {
            self.explain(&storage_unavailable(), Place::Menu);
            return Ok(None);
        }
        self.present(PLAN);
        self.hint(AGREE);
        loop {
            match self.answer(Ask::Answer)? {
                None => return Ok(None),
                Some(line) if line.trim().is_empty() => break,
                Some(_) => self.note(AGREE),
            }
        }
        self.note("Waiting for you in the browser. Press Ctrl+C to cancel.");
        let (paper, known) = (self.paper, known.map(|account| account.id.as_str()));
        let mut show = |address: &str| {
            paper.say(&format!("No browser opened. Open this address in a browser on this computer:\n{address}"))
        };
        let account = match self.keyboard.attend(|cancel| services.chatgpt.sign_in(known, cancel, &mut show)) {
            Ok(account) => account,
            Err(failure) => {
                self.explain(&failure, Place::Menu);
                return Ok(None);
            }
        };
        self.paper.aside("\n");
        self.paper.say(&format!("Signed in as {}.", account.label));
        if account.state != State::Ready {
            self.explain(&Failure::new(Reason::Paused, "plan_off"), Place::Menu);
            return Ok(None);
        }
        Ok(Some(account))
    }

    /// Returns whether a key is in use afterwards. A new one is saved once it has worked and a model is chosen.
    fn use_key(&mut self, services: &Services) -> Result<bool, Leave> {
        if services.vault.check().is_err() {
            self.explain(&storage_unavailable(), Place::Menu);
            return Ok(false);
        }
        if !os::is_console() {
            self.paper.say(VISIBLE);
            return Ok(false);
        }
        // One that cannot be read any more can still be replaced.
        let has_saved = services.vault.read(CLI_KEY).is_ok_and(|key| key.is_some());
        // With only one way to pay there is no menu to go back to.
        let exit = if cfg!(feature = "chatgpt") { BACK } else { self.exit() };
        let paste = format!("{PASTE} {exit}");
        let again = format!("To try again, paste a key and press Enter. {exit}");
        self.present(KEY);
        self.hint(&paste);
        if has_saved {
            self.note(KEEP);
        }
        let (key, models) = loop {
            let Some(typed) = self.answer(Ask::Secret)? else { return Ok(false) };
            let key = Zeroizing::new(typed.trim().to_owned());
            if key.is_empty() && has_saved {
                break (None, None);
            }
            if key.is_empty() {
                self.note(&paste);
                continue;
            }
            if !(8..=512).contains(&key.len()) || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
                self.note(&format!("That does not look like an API key.\n{again}"));
                continue;
            }
            self.note("Checking the key.");
            let ask = |cancel: &_| list_models(&services.client, &services.api, &mut key.clone(), cancel);
            if let Some(models) = self.understand(Auth::ApiKey, self.keyboard.attend(ask), Place::Menu) {
                break (Some(key), Some(models));
            }
            self.note(&again);
        };
        let remembered = self.remembered(services, Auth::ApiKey, None);
        let choice = match (remembered, models) {
            (Some(choice), models) if models.as_ref().is_none_or(|models| has(models, &choice.model)) => Some(choice),
            (_, Some(models)) => self.choose_model(Auth::ApiKey, None, models)?,
            (_, None) => self.ask_for_model(services, Auth::ApiKey, None)?,
        };
        let Some(choice) = choice else { return Ok(false) };
        // This is held until the connection is open. Otherwise the key of another window could take its place and pay.
        let record = services.vault.lock(CLI_KEY, MOMENT);
        let is_saved = record
            .as_ref()
            .is_ok_and(|record| key.is_none_or(|key| services.vault.write(record, key.as_bytes()).is_ok()));
        if !is_saved {
            self.explain(&storage_unavailable(), Place::Menu);
            return Ok(false);
        }
        Ok(self.adopt(services, Auth::ApiKey, choice))
    }

    fn ask_for_model(&mut self, services: &Services, auth: Auth, account: Option<String>) -> Answer<Choice> {
        self.note(ASKING);
        let answer = self.keyboard.attend(|cancel| connect::models(services, auth, account.as_deref(), cancel));
        match self.understand(auth, answer, Place::Menu) {
            Some(models) => self.choose_model(auth, account, models),
            None => Ok(None),
        }
    }

    /// Explains why nobody said which models there are. Only a restricted key can be used all the same.
    fn understand(&self, auth: Auth, answer: Result<Vec<Listed>, Failure>, place: Place) -> Option<Models> {
        let is_restricted = |code: &str| {
            matches!(code, "http_403" | "missing_scope" | "insufficient_permissions") && auth == Auth::ApiKey
        };
        match answer {
            Ok(models) => Some(Some(models)),
            Err(failure) if is_restricted(&failure.code) => {
                self.note("This key does not say which models it can use.");
                Some(None)
            }
            Err(failure) => {
                self.explain(&failure, place);
                None
            }
        }
    }

    fn choose_model(&mut self, auth: Auth, account: Option<String>, models: Models) -> Answer<Choice> {
        let current = self.last(auth, account.as_deref()).cloned();
        let is_current = |model: &str| current.as_ref().is_some_and(|choice| choice.model == model);
        // A key can use more than fits into a menu, so other IDs may be typed.
        let is_open = auth == Auth::ApiKey;
        let mut offered: Vec<(String, String)> = if is_open {
            let known = MODELS.iter().filter(|(id, _)| has(&models, id)).take(OFFERED);
            known.map(|(id, name)| ((*id).into(), (*name).into())).collect()
        } else {
            models.iter().flatten().map(|model| (model.id.clone(), name_of(model))).collect()
        };
        if let Some(choice) = &current
            && is_open
            && has(&models, &choice.model)
            && !offered.iter().any(|(id, _)| is_current(id))
        {
            offered.insert(0, (choice.model.clone(), choice.name.clone()));
        }
        if offered.is_empty() && !is_open {
            self.note("This account has no models for Lemma right now.");
            return Ok(None);
        }
        let default = offered.iter().position(|(id, _)| is_current(id)).unwrap_or(0);
        let names: Vec<_> = offered.iter().map(|(id, name)| marked(name, is_current(id))).collect();
        let hint = match (offered.is_empty(), is_open) {
            (true, _) => format!("Type the ID of a model that this key can use. {BACK}"),
            (_, true) => format!("Press Enter for {}, or type a number or another model ID. {BACK}", default + 1),
            (_, false) => format!("Press Enter for {} or type a number. {BACK}", default + 1),
        };
        let title = if self.conversation.items.is_empty() {
            "Which model should answer?"
        } else {
            "Which model should answer? Another one starts a new conversation."
        };
        self.offer(title, &names, &hint);
        let (model, name) = loop {
            let Some(line) = self.answer(Ask::Answer)? else { return Ok(None) };
            let typed = line.trim();
            if let Some(index) = picked(typed, &names, default) {
                break offered.swap_remove(index);
            }
            if typed.starts_with("sk-") {
                self.note("That looks like an API key, not like a model.");
                continue;
            }
            if is_open && is_harmless(typed) && has(&models, typed) {
                break (typed.to_owned(), name_of(&Listed { id: typed.to_owned(), name: None }));
            }
            self.note(&if is_open && !typed.is_empty() {
                format!("This key cannot use \"{typed}\".")
            } else {
                hint.clone()
            });
        };
        let is_known = MODELS.iter().any(|(id, _)| *id == model);
        let effort = is_known.then(|| current.and_then(|choice| choice.effort).unwrap_or_else(|| "medium".into()));
        Ok(Some(Choice { account, model, name, effort }))
    }

    /// Uses this from now on, here and at the next start. Returns whether that worked.
    fn adopt(&mut self, services: &Services, auth: Auth, choice: Choice) -> bool {
        let connection = match connect::open(services, auth, &choice) {
            Ok(connection) => connection,
            Err(failure) => {
                self.explain(&failure, Place::Menu);
                return false;
            }
        };
        let has_same_key = self.connection.as_ref().is_none_or(|used| used.key == connection.key);
        let last = self.last(auth, choice.account.as_deref());
        let is_same = has_same_key && last.is_some_and(|last| last.model == choice.model);
        if !is_same && !self.conversation.items.is_empty() {
            self.conversation = Conversation::default();
            self.note("This is a new conversation. Nothing from the earlier one is sent.");
        }
        let saved = settings::update(&services.home, |settings| {
            settings.auth = Some(auth.word().into());
            *settings.choice(auth) = Some(choice.clone());
        });
        if saved.is_err() {
            self.note("This choice could not be saved, so it only applies until you leave.");
        }
        self.connection = Some(connection);
        self.used = Some((auth, choice));
        true
    }

    /// What can be changed. The demo has nothing of that kind and says so.
    fn current(&self) -> Option<(Arc<Services>, Auth, Choice)> {
        let current = self.services.clone().zip(self.used.clone());
        if current.is_none() {
            self.note(ONLY_A_DEMO);
        }
        current.map(|(services, (auth, choice))| (services, auth, choice))
    }

    /// What this conversation was last connected with, if that was this payer.
    fn last(&self, auth: Auth, account: Option<&str>) -> Option<&Choice> {
        let (used, choice) = self.used.as_ref()?;
        (*used == auth && choice.account.as_deref() == account).then_some(choice)
    }

    /// The model that this payer had last, here or in an earlier conversation.
    fn remembered(&self, services: &Services, auth: Auth, account: Option<&str>) -> Option<Choice> {
        let saved = || settings::load(&services.home).choice(auth).take();
        let choice = self.last(auth, account).cloned().or_else(saved);
        choice.filter(|choice| choice.account.as_deref() == account)
    }

    /// What Ctrl+C does where a dialog begins. Without a connection there is nothing to go back to.
    fn exit(&self) -> &'static str {
        if self.connection.is_some() { BACK } else { "Ctrl+C leaves." }
    }

    /// Shows numbered choices and returns the index of the one that was picked.
    fn choose(&mut self, title: &str, names: &[String], default: usize, exit: &str) -> Answer<usize> {
        let hint = format!("Press Enter for {} or type a number. {exit}", default + 1);
        self.offer(title, names, &hint);
        loop {
            let Some(line) = self.answer(Ask::Answer)? else { return Ok(None) };
            match picked(line.trim(), names, default) {
                None => self.note(&hint),
                index => return Ok(index),
            }
        }
    }

    fn offer(&self, title: &str, names: &[String], hint: &str) {
        let own = |name: &String| self.paper.look.own(name);
        let numbered: Vec<_> = names.iter().zip(1..).map(|(name, number)| format!("{number}  {}", own(name))).collect();
        self.present(&format!("{title}\n\n{}", numbered.join("\n")));
        self.hint(hint);
    }

    /// Starts a new paragraph. Its first line is the heading.
    fn present(&self, text: &str) {
        let (heading, rest) = text.split_once('\n').unwrap_or((text, ""));
        self.paper.aside("\n");
        self.paper.lines(heading, |line| self.paper.look.bold(line));
        self.paper.say(rest);
    }

    fn hint(&self, text: &str) {
        self.paper.aside("\n");
        self.note(text);
    }

    /// Reads one line, which can be a secret.
    fn answer(&mut self, ask: Ask) -> Answer<Zeroizing<String>> {
        loop {
            let typed = self.keyboard.read(ask);
            if ask == Ask::Secret || typed == Typed::Interrupted {
                self.paper.aside("\n");
            }
            let line = match typed {
                Typed::Line(line) => Zeroizing::new(line),
                Typed::Interrupted => return Ok(None),
                Typed::End => return Err(Leave),
            };
            if Command::of(&line) == Some(Command::Quit) {
                return Err(Leave);
            }
            if !line.contains('\n') {
                return Ok(Some(line));
            }
            self.note(SEVERAL);
        }
    }
}

fn storage_unavailable() -> Failure {
    Failure::new(Reason::Paused, "storage_unavailable")
}

fn marked(name: &str, is_used: bool) -> String {
    if is_used { format!("{name} · in use") } else { name.to_owned() }
}

/// The index of the choice that was typed, by its number or its name. An empty answer takes the default.
fn picked(typed: &str, names: &[String], default: usize) -> Option<usize> {
    let is_typed = |name: &String| name.split(" · ").next().is_some_and(|name| name.eq_ignore_ascii_case(typed));
    let index = match typed.parse::<usize>() {
        _ if typed.is_empty() => default,
        Ok(number) => number.checked_sub(1)?,
        Err(_) => names.iter().position(is_typed)?,
    };
    (index < names.len()).then_some(index)
}

/// Whether a payer can use a model, as far as anybody has said.
fn has(models: &Models, id: &str) -> bool {
    models.as_ref().is_none_or(|models| models.iter().any(|model| model.id == id))
}

/// A name that a terminal would not show as it is gives way to the ID.
fn name_of(model: &Listed) -> String {
    let known = MODELS.iter().find(|(id, _)| *id == model.id).map(|(_, name)| (*name).to_owned());
    model.name.clone().filter(|name| screen::is_label(name)).or(known).unwrap_or_else(|| model.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_a_number_or_a_name_from_the_menu() {
        let names = ["Low", "Medium · in use", "Extra High"].map(str::to_owned);
        let picked = |typed| picked(typed, &names, 1);
        assert_eq!(["", "1", "3"].map(picked), [Some(1), Some(0), Some(2)]);
        assert_eq!(["low", "Medium", "extra high"].map(picked), [Some(0), Some(1), Some(2)]);
        for typed in ["0", "4", "-1", "1.", "x", "in use", "99999999999999999999999"] {
            assert_eq!(picked(typed), None, "{typed}");
        }
        assert_eq!(super::picked("", &[], 0), None);
    }

    #[test]
    fn a_model_is_called_by_its_name_or_its_id() {
        let name = |id: &str, name: Option<&str>| name_of(&Listed { id: id.into(), name: name.map(str::to_owned) });
        assert_eq!(name("gpt-6.2-sol", None), "GPT-6.2 Sol");
        assert_eq!(name("gpt-6.2-sol", Some("Sol")), "Sol");
        assert_eq!(name("gpt-7-nova", Some("a\nb")), "gpt-7-nova");
    }
}
