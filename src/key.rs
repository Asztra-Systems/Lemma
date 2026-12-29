//! The keys of host programs: saving one, looking whether there is one, and deleting it. Nothing here shows a key or
//! sends it anywhere, so nobody finds out here whether it works.

use std::io::{self, IsTerminal, Read, Write};

use zeroize::Zeroizing;

use crate::connect::{self, Host, SavedKey, Services};
use crate::once::note;
use crate::os::{self, Typed};
use crate::provider::Vendor;
use crate::vault::Vault;

/// A key is much shorter.
const MOST: u64 = 4 * 1024;

#[derive(Debug, PartialEq)]
pub enum Act {
    /// From standard input, or else typed where nobody can see it.
    Set {
        is_piped: bool,
        workspace: Option<String>,
    },
    Status,
    Remove,
}

/// Whether this can be a key.
pub fn is_key(key: &str) -> bool {
    (8..=512).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_graphic())
}

/// Returns the status of the process. 1 means that there is no key.
pub fn run(services: &Services, profile: &str, vendor: Vendor, act: Act) -> i32 {
    let provider = vendor.facts().word;
    let result = match act {
        Act::Set { is_piped, workspace } => {
            if services.vault.check().is_err() {
                Err("storage_unavailable")
            } else {
                enter(is_piped).and_then(|key| {
                    SavedKey::save_for(profile, services, vendor, &key, workspace.as_deref())
                        .map_err(|_| "storage_unavailable")
                        .map(|()| ("Saved the key", 0))
                })
            }
        }
        Act::Status => {
            let host = Host { profile: Some(profile), vendor };
            let is_damaged = |vault: &dyn Vault| {
                let name = SavedKey::name_for(profile, vendor);
                vault.read(&name).is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
            };
            let found = connect::host_key(|| Some(services), host).map(|_| ("There is a key", 0));
            found.map_err(|code| if is_damaged(&*services.vault) { "connection_changed" } else { code })
        }
        Act::Remove => SavedKey::remove_for(profile, services, vendor).map(|()| ("Deleted the key", 0)),
    };
    let (words, status) = match result {
        Ok(done) => done,
        Err("api_key_required") => ("There is no key", 1),
        Err(code) => {
            note(match code {
                "no_console" => "A key can only be typed in a console that can hide it. Otherwise use --stdin.",
                "not_a_key" => "That does not look like an API key. Nothing was saved.",
                "interrupted" => "Nothing was saved.",
                "connection_changed" => {
                    "What is saved there is no key that Lemma can read. Save it again or remove it."
                }
                _ => "The protected storage of this system is not available. Nothing was changed.",
            });
            return 2;
        }
    };
    // It is done, whoever reads that.
    let _ = writeln!(io::stdout(), "{words} for {provider} in the profile {profile}.");
    status
}

fn enter(is_piped: bool) -> Result<Zeroizing<String>, &'static str> {
    let mut typed = Zeroizing::new(String::new());
    if is_piped {
        if io::stdin().is_terminal() {
            // It would be visible.
            return Err("no_console");
        }
        // With all this room the text never moves, so there is only one copy to clear.
        typed.reserve_exact(MOST as usize + 1);
        io::stdin().take(MOST).read_to_string(&mut typed).map_err(|_| "not_a_key")?;
    } else {
        if !os::is_console() {
            return Err("no_console");
        }
        note("Paste the key and press Enter. It stays invisible.");
        // Otherwise Ctrl+C would leave a console behind that shows nothing of what is typed.
        os::on_interrupt(Some(Box::new(os::end_line)));
        let line = os::read_line(false);
        os::on_interrupt(None);
        match line {
            Typed::Line(line) => typed = line,
            Typed::Interrupted | Typed::Back | Typed::Said { .. } | Typed::End => return Err("interrupted"),
        }
    }
    let key = Zeroizing::new(typed.trim().to_owned());
    if is_key(&key) { Ok(key) } else { Err("not_a_key") }
}
