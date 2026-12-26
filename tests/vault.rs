//! The protected store, on real files in a scratch directory.
#![cfg(windows)]

mod support;

use std::fs;
use std::io::ErrorKind;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lemma::vault::{Protected, Vault};
use support::Scratch;
use support::vault::{forget, save};

const SECRET: &[u8] = b"synthetic-secret-not-a-real-credential";

fn files(directory: &std::path::Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).into_iter().flatten() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else if path.extension().is_some_and(|extension| extension == "lock") {
            // Locks stay, and there is nothing in them.
            assert_eq!(fs::metadata(path).unwrap().len(), 0);
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_record_survives_and_can_be_replaced_and_removed() {
    let scratch = Scratch::new();
    let vault = Protected::at(scratch.path());
    vault.check().unwrap();
    assert!(vault.read("cli/openai").unwrap().is_none());
    assert!(vault.list("cli").unwrap().is_empty());
    forget(&vault, "cli/openai");

    save(&vault, "cli/openai", SECRET);
    save(&vault, "cli/chatgpt-1", b"");
    // Another process would open the store anew.
    let reopened = Protected::at(scratch.path());
    assert_eq!(reopened.read("cli/openai").unwrap().unwrap().as_slice(), SECRET);
    assert_eq!(reopened.read("cli/chatgpt-1").unwrap().unwrap().as_slice(), b"");
    save(&reopened, "cli/openai", b"second");
    assert_eq!(vault.read("cli/openai").unwrap().unwrap().as_slice(), b"second");
    let mut names = vault.list("cli").unwrap();
    names.sort();
    assert_eq!(names, ["cli/chatgpt-1", "cli/openai"]);
    assert_eq!(files(scratch.path()).len(), 2, "something was left behind: {:?}", files(scratch.path()));

    forget(&vault, "cli/openai");
    assert!(vault.read("cli/openai").unwrap().is_none());
}

#[test]
fn nothing_readable_reaches_the_disk() {
    let scratch = Scratch::new();
    save(&Protected::at(scratch.path()), "cli/openai", SECRET);
    for path in files(scratch.path()) {
        let content = fs::read(&path).unwrap();
        assert!(!content.windows(9).any(|part| part == &SECRET[..9]), "{path:?} contains the secret");
    }
}

#[test]
fn a_record_cannot_change_its_owner_or_its_content() {
    let scratch = Scratch::new();
    let vault = Protected::at(scratch.path());
    save(&vault, "cli/openai", SECRET);
    let file = files(scratch.path()).remove(0);

    // Copying the CLI's key into a host profile does not give it to the host.
    fs::create_dir_all(scratch.path().join("host")).unwrap();
    let copy = scratch.path().join("host").join("openai-native").with_extension(file.extension().unwrap());
    fs::copy(&file, &copy).unwrap();
    assert_eq!(vault.list("host").unwrap(), ["host/openai-native"]);
    assert_eq!(vault.read("host/openai-native").unwrap_err().kind(), ErrorKind::InvalidData);

    let mut content = fs::read(&file).unwrap();
    let last = content.len() - 1;
    content[last] ^= 1;
    fs::write(&file, &content).unwrap();
    assert_eq!(vault.read("cli/openai").unwrap_err().kind(), ErrorKind::InvalidData);
}

#[test]
fn a_name_cannot_leave_the_store() {
    let scratch = Scratch::new();
    let vault = Protected::at(&scratch.path().join("store"));
    for name in
        ["", "openai", "cli/", "/openai", "../x", "cli/../x", "cli/a/b", "cli\\x", "CLI/x", "c:/x", "cli/x.y", "cli/é"]
    {
        assert_eq!(vault.read(name).unwrap_err().kind(), ErrorKind::InvalidInput, "{name:?}");
        // Without a lock there is no way to change anything.
        assert_eq!(vault.lock(name, Duration::ZERO).err().map(|error| error.kind()), Some(ErrorKind::InvalidInput));
    }
    assert!(files(scratch.path()).is_empty());
}

#[test]
fn another_program_may_look_at_a_record_for_a_moment() {
    let scratch = Scratch::new();
    let vault = Protected::at(scratch.path());
    save(&vault, "cli/openai", SECRET);
    let file = files(scratch.path()).remove(0);
    // Virus scanners and backups do this. They let others read it, or not even that.
    let hold = |file: &std::path::Path, sharing: u32| {
        let held = fs::File::options().read(true).share_mode(sharing).open(file).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(held);
        })
    };
    for sharing in [1, 0] {
        let holder = hold(&file, sharing);
        save(&vault, "cli/openai", b"second");
        holder.join().unwrap();
        assert_eq!(vault.read("cli/openai").unwrap().unwrap().as_slice(), b"second");
    }
    let holder = hold(&file, 0);
    assert_eq!(vault.read("cli/openai").unwrap().unwrap().as_slice(), b"second");
    holder.join().unwrap();
    let holder = hold(&file, 1);
    forget(&vault, "cli/openai");
    holder.join().unwrap();
    assert!(files(scratch.path()).is_empty());

    drop(vault.lock("cli/openai", Duration::ZERO).unwrap());
    let holder = hold(&scratch.path().join("cli/openai.lock"), 0);
    drop(vault.lock("cli/openai", Duration::ZERO).unwrap());
    holder.join().unwrap();
}

/// If somebody reads a file while Windows replaces it, the old one can be gone a moment before the new one is there.
#[test]
fn a_record_that_is_being_replaced_is_not_missing() {
    let scratch = Scratch::new();
    let vault = Protected::at(scratch.path());
    save(&vault, "cli/openai", SECRET);
    let record = scratch.path().join("cli/openai.secret");
    let unfinished = record.with_extension("tmp");
    let held = vault.lock("cli/openai", Duration::ZERO).unwrap();
    fs::rename(&record, &unfinished).unwrap();
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| vault.read("cli/openai").unwrap());
        std::thread::sleep(Duration::from_millis(100));
        fs::rename(&unfinished, &record).unwrap();
        drop(held);
        assert_eq!(reader.join().unwrap().as_deref().map(Vec::as_slice), Some(SECRET));
    });
    // A crash can leave the same behind. Then there is nobody to wait for.
    fs::rename(&record, &unfinished).unwrap();
    let start = Instant::now();
    assert_eq!(vault.read("cli/openai").unwrap(), None);
    assert!(start.elapsed() < Duration::from_secs(1), "it waited for nobody");
}

#[test]
fn what_a_crash_leaves_behind_does_not_outlive_the_record() {
    let scratch = Scratch::new();
    let vault = Protected::at(scratch.path());
    save(&vault, "cli/openai", SECRET);
    let record = scratch.path().join("cli/openai.secret");
    // As long as somebody reads the old record, the new one waits beside it. A crash would leave it there.
    let reader = fs::File::options().read(true).share_mode(1).open(&record).unwrap();
    let copy = std::thread::scope(|scope| {
        scope.spawn(|| save(&vault, "cli/openai", b"second"));
        let start = std::time::Instant::now();
        let copy = loop {
            let is_copy = |path: &PathBuf| *path != record && fs::read(path).is_ok_and(|content| content.len() > 100);
            if let Some(path) = files(scratch.path()).into_iter().find(is_copy) {
                break (path.clone(), fs::read(path).unwrap());
            }
            assert!(start.elapsed() < support::PATIENCE);
        };
        drop(reader);
        copy
    });
    for is_kept in [true, false] {
        fs::write(&copy.0, &copy.1).unwrap();
        if is_kept {
            save(&vault, "cli/openai", b"third")
        } else {
            forget(&vault, "cli/openai")
        }
        assert!(!copy.0.exists(), "{:?}", files(scratch.path()));
    }
}

#[test]
fn a_locked_record_waits_for_its_holder() {
    let scratch = Scratch::new();
    let (first, second) = (Protected::at(scratch.path()), Protected::at(scratch.path()));
    let held = first.lock("cli/chatgpt-1", Duration::ZERO).unwrap();
    let refused = second.lock("cli/chatgpt-1", Duration::from_millis(60));
    assert_eq!(refused.err().map(|error| error.kind()), Some(ErrorKind::TimedOut));
    // Another record is not affected, and the record itself stays readable.
    drop(second.lock("cli/chatgpt-2", Duration::ZERO).unwrap());
    first.write(&held, SECRET).unwrap();
    assert_eq!(second.read("cli/chatgpt-1").unwrap().unwrap().as_slice(), SECRET);
    let waiting = std::thread::spawn(move || second.lock("cli/chatgpt-1", support::PATIENCE).map(drop));
    drop(held);
    waiting.join().unwrap().unwrap();
    assert_eq!(first.list("cli").unwrap(), ["cli/chatgpt-1"], "a lock is listed as a record");
}
