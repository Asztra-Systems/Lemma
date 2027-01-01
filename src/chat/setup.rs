//! The dialogs that connect a conversation: who pays, signing in, keys, models and efforts.

use std::sync::Arc;

use zeroize::Zeroizing;

use super::{Ask, Chat, Command, Leave, NATIVE_OFF};
use crate::anthropic::is_workspace;
#[cfg(feature = "chatgpt")]
use crate::chatgpt::{Account, State};
use crate::compute::Ceiling;
use crate::connect::{self, Auth, Connection, Payer, Removal, SavedKey, Services, Wish};
use crate::engine::{Conversation, Failure, Mode};
use crate::http::{has_key, is_harmless};
use crate::key::is_key;
use crate::os::{self, Typed};
use crate::provider::{EFFORTS, Listed, Vendor};
use crate::screen::{self, Place};
use crate::settings::{self, Choice};
use crate::turn::Reason;
use crate::vault::Locked;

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

const PASTE: &str = "Paste the key and press Enter. It stays invisible.";
const VISIBLE: &str = "\
This terminal cannot hide what you type, so no key can be entered here. \
Start Lemma in Windows Terminal or PowerShell instead.";
const KEEP: &str = "Press Enter alone to keep the saved key.";
const TAKE: &str = "Press Enter alone to use the saved key. It is not the one that this window has used.";
const REPLACED: &str = "\
Another window has replaced the key of this one, so this one no longer uses any. The new key stays on this computer.";
const NOT_DELETED: &str = "Nothing was deleted, and this window still uses the key.";

const WORKSPACE: &str = "\
Which workspace pays?

This key is for a whole organization, so somebody has to say which of its workspaces \
it works in. The ID is in the Claude Console, and it begins with wrkspc_.
https://platform.claude.com/settings/workspaces";

const SEVERAL: &str = "That was more than one line, so none of it was used. Try again.";
pub(super) const BACK: &str = "Ctrl+C goes back.";
const ASKING: &str = "Asking which models you can use. Ctrl+C cancels.";
const ONLY_A_DEMO: &str = "The demo has no account and no other model.";
/// How many models the menu for a key shows. Others can be typed.
const OFFERED: usize = 4;

/// What a person answered. `None` means that they went back.
type Answer<T> = Result<Option<T>, Leave>;

/// The models that a payer can use. A restricted key may not tell.
type Models = Option<Vec<Listed>>;

/// A line in the menu of payers.
enum Way {
    /// A known account, or a new one.
    #[cfg(feature = "chatgpt")]
    Plan(Option<Account>),
    /// The key that was saved when the menu appeared. One that cannot be read any more can still be replaced.
    Key(Vendor, Option<Payer>),
}

/// What somebody should know before they enter a key.
fn about_key(vendor: Vendor) -> String {
    let (name, keys) = (vendor.facts().name, vendor.facts().keys);
    format!(
        "\
Use an {name} API key

{name} bills the owner of the key for every answer. Lemma itself charges nothing.
Your messages, and what Lemma adds to them, go to {name} and nowhere else.
The key stays on this computer, encrypted for you. /logout deletes it.
Your keys: {keys}"
    )
}

impl Chat {
    /// Connects with what was chosen last, without asking anybody.
    pub(super) fn resume(&mut self) -> Result<(), Failure> {
        let Some(services) = &self.services else { return Ok(()) };
        let (auth, choice) = connect::chosen(services, Wish::default())?;
        let connection = connect::open(services, auth, &choice);
        self.used = Some((auth, choice));
        self.connection = Some(connection?);
        Ok(())
    }

    /// Shows something that has to be decided before the conversation goes on. Where the place to write stays, that is a
    /// panel, and the conversation is there again as soon as it closes.
    pub(super) fn in_panel<T>(&mut self, show: impl FnOnce(&mut Self) -> T) -> T {
        let Some(live) = self.paper.live else { return show(self) };
        live.open();
        self.keyboard.call_back();
        let result = show(self);
        // What was on its way when the panel came was not meant for whatever has been chosen there.
        self.keyboard.call_back();
        live.close_panel();
        result
    }

    /// Lets the person choose who pays. Where there is nothing else to do, going back without any connection means
    /// leaving.
    pub(super) fn account(&mut self) -> Result<(), Leave> {
        self.in_panel(Self::choose_account)?;
        if self.connection.is_some() || self.paper.live.is_some() { Ok(()) } else { Err(Leave) }
    }

    fn choose_account(&mut self) -> Result<(), Leave> {
        let Some(services) = self.services.clone() else {
            self.note(ONLY_A_DEMO);
            return Ok(());
        };
        while let Some(way) = self.choose_payer(&services)? {
            let is_done = match way {
                #[cfg(feature = "chatgpt")]
                Way::Plan(account) => self.use_plan(&services, account)?,
                Way::Key(vendor, saved) => self.use_key(&services, vendor, saved)?,
            };
            if is_done {
                break;
            }
        }
        Ok(())
    }

    /// Lets the person choose another model for the same payer.
    pub(super) fn model(&mut self) -> Result<(), Leave> {
        self.in_panel(Self::change_model)
    }

    fn change_model(&mut self) -> Result<(), Leave> {
        let Some((services, payer, used)) = self.current() else { return Ok(()) };
        if let Some(choice) = self.ask_for_model(&services, &payer, used.account, Place::Conversation)? {
            self.switch(&services, payer, choice, Place::Conversation);
        }
        Ok(())
    }

    pub(super) fn effort(&mut self) -> Result<(), Leave> {
        self.in_panel(Self::change_effort)
    }

    /// Asks what Persist may use, and explains that.
    pub(super) fn ask_for_limits(&mut self) {
        let limits = screen::either(&screen::limits(&self.limits()));
        self.present(&format!(
            "What may Persist use for one question?\n\nNow: up to {limits}.{}\nType what should change, such as 30m 40 $5. \
            $off drops the limit in dollars, and default brings everything back.",
            self.why_no_dollars()
        ));
        while let Ok(Some(line)) = self.answer(Ask::Text) {
            if line.trim().is_empty() {
                return;
            }
            if self.preset.changed(line.trim()).is_some() {
                return self.set_limits(line.trim());
            }
            self.note("Give a time, a number of requests or an amount, such as 30m 40 $5.");
        }
    }

    /// A time for one program, typed.
    pub(super) fn ask_for_time(&mut self, now: Ceiling) -> Answer<u64> {
        self.present("How long may one program run?\n\nType a time from 1m to 24h, such as 90m or 6h.");
        while let Some(line) = self.answer(Ask::Text)? {
            let words = line.trim();
            if words.is_empty() {
                return Ok(None);
            }
            // Only a time, and nothing else that this could be.
            if let Some(changed) = now.changed(words).filter(|_| settings::duration(words).is_some()) {
                return Ok(Some(changed.seconds));
            }
            self.note("Type a time from 1m to 24h, such as 90m or 6h.");
        }
        Ok(None)
    }

    fn change_effort(&mut self) -> Result<(), Leave> {
        let Some((services, payer, choice)) = self.current() else { return Ok(()) };
        if let Err(failure) = payer.check() {
            self.refuse(&payer, &failure, Place::Conversation);
            return Ok(());
        }
        let traits = choice.traits(payer.auth().vendor());
        let offered: Vec<_> = EFFORTS.iter().filter(|(effort, _)| traits.accepts(effort)).collect();
        if offered.is_empty() {
            self.note("Lemma does not know which efforts this model offers, so the model decides.");
            return Ok(());
        }
        // Leaving it to the model is a choice as well.
        let current = offered.iter().position(|(effort, _)| choice.effort.as_deref() == Some(effort));
        let current = current.unwrap_or(offered.len());
        let names = offered.iter().map(|(_, name)| *name).chain(["Model default"]);
        let names: Vec<_> = names.enumerate().map(|(index, name)| marked(name, index == current)).collect();
        if let Some(index) = self.choose("How much should the model think?", &names, current, BACK)? {
            let effort = offered.get(index).map(|(effort, _)| (*effort).to_owned());
            self.switch(&services, payer, Choice { effort, ..choice }, Place::Conversation);
            if self.mode == Mode::Native {
                self.note("OpenAI manages the effort of your next question. This choice counts after that.");
            }
        }
        Ok(())
    }

    /// Says so if the model does not accept the effort that was chosen for it before. The model decides then, until
    /// somebody chooses again.
    pub(super) fn correct(&mut self) {
        let Some(effort) = self.connection.as_mut().and_then(|connection| connection.rejected_effort.take()) else {
            return;
        };
        let Some((auth, choice)) = &mut self.used else { return };
        let auth = *auth;
        choice.effort = None;
        if let Some(services) = &self.services {
            // Once somebody has been told, nothing else has to stumble over it. If this fails, they are told again.
            let _ = settings::update(&services.home, |settings| {
                if let Some(saved) = settings.choice(auth)
                    && (&saved.account, &saved.model, &saved.effort)
                        == (&choice.account, &choice.model, &Some(effort.clone()))
                {
                    saved.effort = None;
                }
            });
        }
        let name = EFFORTS.iter().find(|(known, _)| *known == effort).map_or("The saved", |(_, name)| name);
        let note = format!(
            "{name} effort is not available for {}, so the model decides. Type /effort to choose another one.",
            choice.name
        );
        self.paper.aside("\n");
        self.note(&note);
    }

    /// Ends the connection at once. What was said stays, in case the same account comes back.
    pub(super) fn logout(&mut self) -> Result<(), Leave> {
        let Some((services, payer, ..)) = self.current() else { return Ok(()) };
        #[cfg(not(feature = "chatgpt"))]
        let _ = services;
        self.relax();
        match payer {
            #[cfg(feature = "chatgpt")]
            Payer::Plan(plan) => {
                self.note("Signing out.");
                if !self.sign_out(&services, plan.id(), Place::Conversation) {
                    return Ok(());
                }
            }
            Payer::Key(ref key) => {
                let keys = payer.auth().vendor().facts().keys;
                self.paper.say(&match key.remove() {
                    Ok(Removal::Deleted) => format!(
                        "The key is deleted from this computer. It works elsewhere until you delete it at {keys}"
                    ),
                    Ok(Removal::Missing) => format!(
                        "There was no key left to delete on this computer. The one that this window has used works \
                            elsewhere until you delete it at {keys}"
                    ),
                    Ok(Removal::Replaced) => REPLACED.to_owned(),
                    Err(_) => {
                        self.explain(&storage_unavailable(), Place::Conversation);
                        self.paper.say(NOT_DELETED);
                        return Ok(());
                    }
                });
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

    fn choose_payer(&mut self, services: &Services) -> Answer<Way> {
        // Another window can have replaced or deleted what this one uses.
        let is_connected = self.payer().is_some_and(|payer| payer.check().is_ok());
        let (mut names, mut ways, mut default) = (Vec::new(), Vec::new(), 0);
        #[cfg(feature = "chatgpt")]
        for account in self.accounts(services) {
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
            ways.push(Way::Plan(Some(account)));
        }
        let mut is_new = names.is_empty();
        #[cfg(feature = "chatgpt")]
        {
            let new = if is_new {
                "Continue with ChatGPT · Use your ChatGPT subscription."
            } else {
                "Another ChatGPT account · Use its subscription."
            };
            names.push(new.into());
            ways.push(Way::Plan(None));
        }
        let saved = services.vault.list("cli").unwrap_or_default();
        for vendor in Vendor::ALL {
            let (word, name) = (vendor.facts().word, vendor.facts().name);
            let has_key = saved.iter().any(|saved| saved.strip_prefix("cli/") == Some(word));
            let is_used = self.last(Auth::ApiKey(vendor), None).is_some();
            if is_used {
                default = names.len();
            }
            is_new &= !has_key;
            names.push(match (has_key, is_used && is_connected) {
                (true, true) => format!("{name} API key · in use"),
                (true, false) => format!("{name} API key · saved"),
                (false, _) => format!("{name} API key · Pay for usage through your {name} API account."),
            });
            ways.push(Way::Key(vendor, saved_key(services, vendor)));
        }
        let title = if is_new {
            "How should Lemma get its answers?"
        } else if self.conversation.items.is_empty() {
            "Choose who pays."
        } else {
            "Choose who pays. Another choice starts a new conversation."
        };
        let exit = self.exit();
        Ok(self.choose(title, &names, default, exit)?.map(|index| ways.swap_remove(index)))
    }

    /// The accounts that there are. If the storage cannot be used, whatever is chosen will say so.
    #[cfg(feature = "chatgpt")]
    fn accounts(&self, services: &Services) -> Vec<Account> {
        let accounts = || services.chatgpt.accounts().unwrap_or_default();
        for account in accounts().iter().filter(|account| account.state == State::Leaving) {
            // Lemma ended in the middle of this, or had something more urgent to do.
            self.busy(&format!("Finishing the sign-out of {}.", account.label));
            self.sign_out(services, &account.id, Place::Menu);
        }
        accounts()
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
        let payer = match Payer::open(services, Auth::ChatGpt, account.as_deref()) {
            Ok(payer) => payer,
            Err(failure) => {
                self.explain(&failure, Place::Menu);
                return Ok(false);
            }
        };
        let choice = match self.remembered(services, Auth::ChatGpt, account.as_deref()) {
            None => self.ask_for_model(services, &payer, account, Place::Menu)?,
            choice => choice,
        };
        let is_used = choice.is_some_and(|choice| self.switch(services, payer, choice, Place::Menu));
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
        self.hint(AGREE, "Enter open your browser · Esc back");
        loop {
            match self.answer(Ask::Answer)? {
                None => return Ok(None),
                Some(line) if line.trim().is_empty() => break,
                Some(_) => self.note(AGREE),
            }
        }
        self.busy("Waiting for you in the browser. Press Ctrl+C to cancel.");
        let (paper, known) = (self.paper, known.map(|account| account.id.as_str()));
        let mut show = |address: &str| {
            let text = "No browser opened. Open this address in a browser on this computer:";
            match paper.live {
                // It has to stay on the screen, and in one piece.
                Some(live) => live.keep(&format!("  {text}\n{address}\n")),
                None => paper.say(&format!("{text}\n{address}")),
            }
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

    /// Returns whether a key is in use afterwards. A new one is saved once it has worked and a model is chosen. Pressing
    /// Enter alone means `saved`, whatever has taken its place since.
    fn use_key(&mut self, services: &Services, vendor: Vendor, saved: Option<Payer>) -> Result<bool, Leave> {
        let auth = Auth::ApiKey(vendor);
        if services.vault.check().is_err() {
            self.explain(&storage_unavailable(), Place::Menu);
            return Ok(false);
        }
        if !os::is_console() {
            self.paper.say(VISIBLE);
            return Ok(false);
        }
        let paste = if self.paper.live.is_some() {
            "Paste the key and press Enter. Only dots show how long it is.".to_owned()
        } else {
            format!("{PASTE} {BACK}")
        };
        let again = format!("To try again, paste a key and press Enter. {BACK}");
        self.present(&about_key(vendor));
        self.hint(&paste, "Paste the key · Enter confirm · Esc back");
        if saved.is_some() {
            let is_other = self.payer().is_some_and(|used| used.auth() == auth && Some(used) != saved.as_ref());
            self.note(if is_other { TAKE } else { KEEP });
        }
        let (key, models) = loop {
            let Some(typed) = self.answer(Ask::Secret)? else { return Ok(false) };
            let key = Zeroizing::new(typed.trim().to_owned());
            if key.is_empty() && saved.is_some() {
                break (None, None);
            }
            if key.is_empty() {
                self.note(&paste);
                continue;
            }
            if !is_key(&key) {
                self.note(&format!("That does not look like an API key.\n{again}"));
                continue;
            }
            self.busy("Checking the key.");
            let ask = |chat: &Self, workspace: Option<&str>| {
                let ask = |cancel: &_| services.models(vendor, workspace, &mut key.clone(), cancel);
                chat.keyboard.attend(ask)
            };
            let (mut answer, mut workspace) = (ask(self, None), None);
            if matches!(&answer, Err(failure) if failure.code == "workspace_required") {
                let Some(typed) = self.ask_for_workspace()? else { return Ok(false) };
                answer = ask(self, Some(&typed));
                workspace = Some(typed);
            }
            if let Some(models) = self.understand(auth, answer, Place::Menu) {
                break (Some((key, workspace)), Some(models));
            }
            self.note(&again);
        };
        let remembered = self.remembered(services, auth, None);
        let choice = match (remembered, models, &saved) {
            (Some(choice), models, _) if models.as_ref().is_none_or(|models| has(models, &choice.model)) => {
                Some(described(choice, models.as_ref().unwrap_or(&None)))
            }
            (_, None, Some(saved)) => self.ask_for_model(services, saved, None, Place::Menu)?,
            (_, models, _) => self.choose_model(auth, None, models.flatten())?,
        };
        let Some(choice) = choice else { return Ok(false) };
        if let Some((key, workspace)) = key {
            let saved = SavedKey::save(services, vendor, &key, workspace.as_deref());
            return Ok(match saved {
                Ok((key, lock)) => {
                    self.adopt(services, Payer::Key(key), choice, Some(lock), Place::Menu);
                    true
                }
                Err(_) => {
                    self.explain(&storage_unavailable(), Place::Menu);
                    false
                }
            });
        }
        if saved.is_some_and(|saved| self.switch(services, saved, choice, Place::Menu)) {
            return Ok(true);
        }
        // Somebody has to agree to another key.
        self.use_key(services, vendor, saved_key(services, vendor))
    }

    /// Nobody but the person can know this, and nothing is tried out.
    fn ask_for_workspace(&mut self) -> Answer<String> {
        let hint = format!("Paste the ID of the workspace and press Enter. {BACK}");
        self.present(WORKSPACE);
        self.hint(&hint, "Paste the ID · Enter confirm · Esc back");
        loop {
            let Some(line) = self.answer(Ask::Text)? else { return Ok(None) };
            if is_workspace(line.trim()) {
                self.busy("Checking the key.");
                return Ok(Some(line.trim().to_owned()));
            }
            self.note(&hint);
        }
    }

    fn ask_for_model(
        &mut self,
        services: &Services,
        payer: &Payer,
        account: Option<String>,
        place: Place,
    ) -> Answer<Choice> {
        self.busy(ASKING);
        match self.keyboard.attend(|cancel| connect::models(services, payer, cancel)) {
            Err(failure) if is_lost(&failure) => self.refuse(payer, &failure, place),
            answer => {
                if let Some(models) = self.understand(payer.auth(), answer, place) {
                    return self.choose_model(payer.auth(), account, models);
                }
            }
        }
        Ok(None)
    }

    /// Explains why nobody said which models there are. Only a restricted key can be used all the same.
    fn understand(&self, auth: Auth, answer: Result<Vec<Listed>, Failure>, place: Place) -> Option<Models> {
        let is_restricted = |code: &str| {
            matches!(code, "http_403" | "missing_scope" | "insufficient_permissions" | "permission_error")
                && matches!(auth, Auth::ApiKey(_))
        };
        match answer {
            Ok(models) => Some(Some(models)),
            Err(failure) if is_restricted(&failure.code) => {
                self.note("This key does not say which models it can use.");
                Some(None)
            }
            Err(failure) => {
                self.explain_for(Some(auth.vendor()), &failure, place);
                None
            }
        }
    }

    fn choose_model(&mut self, auth: Auth, account: Option<String>, models: Models) -> Answer<Choice> {
        let current = self.last(auth, account.as_deref()).cloned();
        let is_current = |model: &str| current.as_ref().is_some_and(|choice| choice.model == model);
        // A key can use more than fits into a menu, so other IDs may be typed.
        let is_open = matches!(auth, Auth::ApiKey(_));
        let facts = auth.vendor().facts();
        let listed = || models.iter().flatten().map(|model| (model.id.clone(), name_of(auth.vendor(), model)));
        let mut offered: Vec<(String, String)> = if is_open {
            let known = facts.models.iter().filter(|(id, _)| has(&models, id)).take(OFFERED);
            known.map(|(id, name)| ((*id).into(), (*name).into())).collect()
        } else {
            listed().collect()
        };
        // A list that describes its models has none that could not answer, and the newest ones come first.
        if offered.is_empty() && models.iter().flatten().all(|model| model.traits.is_some()) {
            offered.extend(listed().take(OFFERED));
        }
        if let Some(choice) = &current
            && is_open
            && has(&models, &choice.model)
            && !offered.iter().any(|(id, _)| is_current(id))
        {
            offered.insert(0, (choice.model.clone(), choice.name.clone()));
        }
        if offered.is_empty() && (!is_open || models.as_ref().is_some_and(Vec::is_empty)) {
            let who = if is_open { "key" } else { "account" };
            self.note(&format!("This {who} has no models for Lemma right now."));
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
        self.offer(title, &names, default, &hint);
        if let Some(live) = self.paper.live.filter(|_| is_open) {
            live.set_keys(if offered.is_empty() {
                "Type the ID of a model · Enter confirm · Esc back"
            } else {
                "Choose or type the ID of another model · Enter confirm · Esc back"
            });
        }
        let ask = if is_open { Ask::Text } else { Ask::Answer };
        let (model, name) = loop {
            let Some(line) = self.answer(ask)? else { return Ok(None) };
            let typed = line.trim();
            if let Some(index) = picked(typed, &names, default) {
                break offered.swap_remove(index);
            }
            if has_key(typed) {
                self.note("That looks like an API key, not like a model.");
                continue;
            }
            if is_open && is_harmless(typed) && has(&models, typed) {
                let listed = listed().find(|(id, _)| id == typed);
                break listed.unwrap_or_else(|| {
                    let unknown = Listed { id: typed.to_owned(), name: None, traits: None };
                    (typed.to_owned(), name_of(auth.vendor(), &unknown))
                });
            }
            self.note(&if is_open && !typed.is_empty() {
                format!("This key cannot use \"{typed}\".")
            } else {
                hint.clone()
            });
        };
        let choice = described(Choice { account, model, name, effort: None, traits: None }, &models);
        let traits = choice.traits(auth.vendor());
        // Somebody who had a choice before can have left it to the model.
        let had_choice = |last: &Choice| last.effort.is_some() || !last.traits(auth.vendor()).efforts.is_empty();
        let last = current.filter(had_choice);
        let is_first = last.is_none();
        let effort = last.map_or_else(|| facts.effort.map(str::to_owned), |choice| choice.effort);
        let is_gone = effort.as_ref().is_some_and(|effort| !traits.accepts(effort));
        if is_gone && !is_first {
            self.note("This model does not offer the effort that you have used, so it decides by itself. /effort changes that.");
        }
        Ok(Some(Choice { effort: effort.filter(|_| !is_gone), ..choice }))
    }

    /// Uses this payer and choice from now on, unless something else has taken the payer's place while somebody chose.
    /// Then nothing changes, neither here nor in the settings. Returns whether that worked.
    fn switch(&mut self, services: &Services, payer: Payer, choice: Choice, place: Place) -> bool {
        match payer.hold() {
            Ok(lock) => {
                self.adopt(services, payer, choice, lock, place);
                true
            }
            Err(failure) => {
                self.refuse(&payer, &failure, place);
                false
            }
        }
    }

    /// Explains why this payer cannot be used. If it was the one of this conversation, Persist must not wait for another.
    fn refuse(&mut self, payer: &Payer, failure: &Failure, place: Place) {
        if is_lost(failure) && self.payer() == Some(payer) {
            self.relax();
        }
        self.explain_for(Some(payer.auth().vendor()), failure, place);
    }

    /// Uses this from now on. Another payer never gets to see the earlier conversation. Whoever comes from the menu of
    /// payers has also said who pays at the next start. Within a conversation it is only about the model. The lock ends
    /// before anything is printed, because a terminal can take as long as it likes.
    fn adopt(&mut self, services: &Services, payer: Payer, choice: Choice, lock: Option<Locked>, place: Place) {
        let auth = payer.auth();
        let last = self.last(auth, choice.account.as_deref());
        let is_same_payer = last.is_some() && self.payer().is_none_or(|used| *used == payer);
        let is_same = is_same_payer && last.is_some_and(|last| last.model == choice.model);
        let was_native = self.mode == Mode::Native;
        if !is_same_payer {
            self.mode = Mode::Usual;
        }
        let is_new = !is_same && (!self.conversation.items.is_empty() || self.aside.is_some());
        let left = self.reconsider(is_new, is_same);
        if is_new {
            self.conversation = Conversation::default();
            // It stays saved, and other windows can open it from now on. What was taken back there should be gone by then.
            let _ = self.runs();
            self.withdrawn.clear();
            self.unclear.clear();
            (self.open, self.is_stale) = (None, false);
        }
        let saved = settings::update(&services.home, |settings| {
            if place == Place::Menu {
                settings.auth = Some(auth.setting().into());
            }
            let known = settings.choice(auth);
            if place == Place::Menu || known.as_ref().is_none_or(|known| known.account == choice.account) {
                *known = Some(choice.clone());
            }
        });
        let connection = connect::connect(services, payer, &choice);
        let is_able = match self.mode {
            Mode::Usual => true,
            Mode::Persist => connection.traits.tools,
            Mode::Native => connection.native.is_ok(),
        };
        if !is_able {
            self.mode = Mode::Usual;
        }
        self.connection = Some(connection);
        self.used = Some((auth, choice));
        drop(lock);
        if let Some(live) = self.paper.live {
            // Whatever there is to say now belongs to the conversation.
            self.head();
            self.keyboard.call_back();
            live.close_panel();
            live.gap();
            let now = self.connection.as_ref().map(Connection::title).unwrap_or_default();
            self.note(&format!("Connected to {now}."));
        }
        if is_new {
            self.note("This is a new conversation. Nothing from the earlier one is sent.");
        }
        left.iter().for_each(|left| self.note(left));
        if saved.is_err() {
            self.note("This choice could not be saved, so it only applies until you leave.");
        }
        if was_native && self.mode != Mode::Native {
            self.note(NATIVE_OFF);
        }
        let why = self.why_no_dollars();
        if self.mode == Mode::Persist && !why.is_empty() {
            self.note(why.trim_start());
        }
    }

    fn payer(&self) -> Option<&Payer> {
        self.connection.as_ref()?.payer.as_ref()
    }

    /// What can be changed. The demo has nothing of that kind and says so.
    fn current(&self) -> Option<(Arc<Services>, Payer, Choice)> {
        let current = || Some((self.services.clone()?, self.payer()?.clone(), self.used.clone()?.1));
        let current = current();
        if current.is_none() {
            self.note(ONLY_A_DEMO);
        }
        current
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
    pub(super) fn choose(&mut self, title: &str, names: &[String], default: usize, exit: &str) -> Answer<usize> {
        let hint = format!("Press Enter for {} or type a number. {exit}", default + 1);
        self.offer(title, names, default, &hint);
        loop {
            let Some(line) = self.answer(Ask::Answer)? else { return Ok(None) };
            match picked(line.trim(), names, default) {
                None => self.note(&hint),
                index => return Ok(index),
            }
        }
    }

    fn offer(&self, title: &str, names: &[String], default: usize, hint: &str) {
        if let Some(live) = self.paper.live {
            live.present(title);
            return live.offer(names, default);
        }
        let own = |name: &String| self.paper.look.own(name);
        let numbered: Vec<_> = names.iter().zip(1..).map(|(name, number)| format!("{number}  {}", own(name))).collect();
        self.present(&format!("{title}\n\n{}", numbered.join("\n")));
        self.hint(hint, "");
    }

    /// Starts a new paragraph, or another page of the panel. Its first line is the heading.
    fn present(&self, text: &str) {
        if let Some(live) = self.paper.live.filter(|live| live.has_panel()) {
            return live.present(text);
        }
        let (heading, rest) = text.split_once('\n').unwrap_or((text, ""));
        self.paper.aside("\n");
        self.paper.lines(heading, |line| self.paper.look.bold(line));
        self.paper.say(rest);
    }

    /// Says what to do, in a sentence or as the keys of a panel.
    fn hint(&self, text: &str, keys: &str) {
        match self.paper.live {
            Some(live) => live.set_keys(keys),
            None => {
                self.paper.aside("\n");
                self.note(text);
            }
        }
    }

    /// Says what is going on until there is something else to say.
    fn busy(&self, text: &str) {
        match self.paper.live.filter(|live| live.has_panel()) {
            // The panel says by itself how to cancel that.
            Some(live) => live.set_busy(text.split_inclusive('.').next().unwrap_or_default()),
            None => self.note(text),
        }
    }

    /// Reads one line, which can be a secret.
    fn answer(&mut self, ask: Ask) -> Answer<Zeroizing<String>> {
        loop {
            let typed = self.keyboard.read(ask);
            if ask == Ask::Secret || typed == Typed::Interrupted {
                self.paper.aside("\n");
            }
            let line = match typed {
                Typed::Line(line) => line,
                Typed::Interrupted | Typed::Back | Typed::Said { .. } => return Ok(None),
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

/// Whether an account or key is gone for good, as far as a conversation is concerned.
fn is_lost(failure: &Failure) -> bool {
    matches!(
        &*failure.code,
        "api_key_required" | "clock_wrong" | "connection_changed" | "plan_off" | "registration_gone" | "signed_out"
    )
}

fn saved_key(services: &Services, vendor: Vendor) -> Option<Payer> {
    Payer::open(services, Auth::ApiKey(vendor), None).ok()
}

/// Notes what a list says about the model that was chosen from it.
fn described(choice: Choice, models: &Models) -> Choice {
    let listed = models.iter().flatten().find(|model| model.id == choice.model);
    match listed.and_then(|model| model.traits.clone()) {
        Some(traits) => Choice { traits: Some(traits), ..choice },
        None => choice,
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
fn name_of(vendor: Vendor, model: &Listed) -> String {
    let known = vendor.facts().models.iter().find(|(id, _)| *id == model.id).map(|(_, name)| (*name).to_owned());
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
        let name = |id: &str, name: Option<&str>| {
            let listed = Listed { id: id.into(), name: name.map(str::to_owned), traits: None };
            name_of(Vendor::OpenAi, &listed)
        };
        assert_eq!(name("gpt-6.2-sol", None), "GPT-6.2 Sol");
        assert_eq!(name("gpt-6.2-sol", Some("Sol")), "Sol");
        assert_eq!(name("gpt-7-nova", Some("a\nb")), "gpt-7-nova");
    }
}
