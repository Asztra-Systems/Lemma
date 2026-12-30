//! The file that a script gets the last finished attempt in. Whoever reads it at any moment finds one whole attempt, and
//! nothing of anybody else is ever written over.

use std::fs;
#[cfg(windows)]
use std::fs::File;
use std::io::ErrorKind;
#[cfg(windows)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lemma::attempt::AttemptFile;

mod support;
use support::Scratch;

/// Long enough to be written in more than one go.
fn text(number: usize) -> String {
    let letter = char::from(b'a' + (number % 26) as u8);
    format!("{letter}{}{letter}\n", String::from(letter).repeat(300_000 + number % 7 * 10_000))
}

fn is_whole(text: &str) -> bool {
    let body = text.trim_end();
    text.is_empty()
        || text.ends_with('\n') && body.len() > 300_000 && body.bytes().all(|byte| byte == body.as_bytes()[0])
}

/// What is in the folder besides the file itself.
fn others(path: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(path.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path());
    entries.filter(|other| other != path).collect()
}

#[test]
fn an_attempt_takes_the_place_of_the_one_before() {
    let scratch = Scratch::new();
    let path = scratch.path().join("attempt.txt");
    let mut file = AttemptFile::new(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    for next in ["First.\n", "Second, and longer.\n", "3\n", "", "Last.\n"] {
        file.put(next).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), next);
        assert_eq!(others(&path), [] as [PathBuf; 0]);
    }
    drop(file);
    assert_eq!(fs::read_to_string(&path).unwrap(), "Last.\n");
}

#[test]
fn a_file_that_is_there_stays_as_it_is() {
    let scratch = Scratch::new();
    let path = scratch.path().join("mine.txt");
    // An empty one is somebody's as well.
    for mine in ["", "my own work"] {
        fs::write(&path, mine).unwrap();
        assert_eq!(AttemptFile::new(&path).err().map(|error| error.kind()), Some(ErrorKind::AlreadyExists));
        assert_eq!(fs::read_to_string(&path).unwrap(), mine);
    }
    assert!(AttemptFile::new(scratch.path()).is_err() && AttemptFile::new(&scratch.path().join("no/new.txt")).is_err());
    #[cfg(windows)]
    assert!(AttemptFile::new(Path::new("NUL")).is_err());
}

/// This is a second stream of a file, which can be made and written to, but not replaced.
#[cfg(windows)]
#[test]
fn a_place_where_nothing_can_be_replaced_is_no_place_for_it() {
    let scratch = Scratch::new();
    let path = scratch.path().join("run-12");
    fs::write(&path, "my own work").unwrap();
    assert!(AttemptFile::new(&scratch.path().join("run-12:30.txt")).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "my own work");
    assert_eq!(others(&path), [] as [PathBuf; 0]);
    assert!(fs::metadata(scratch.path().join("run-12:30.txt")).is_err());
}

/// A run that never begins leaves nothing behind.
#[test]
fn a_file_can_be_taken_back_before_anything_is_in_it() {
    let scratch = Scratch::new();
    let path = scratch.path().join("attempt.txt");
    AttemptFile::new(&path).unwrap().take_back();
    assert!(!path.exists());
}

#[test]
fn readers_find_one_whole_attempt_at_any_moment() {
    let scratch = Scratch::new();
    let path = scratch.path().join("attempt.txt");
    let mut file = AttemptFile::new(&path).unwrap();
    let is_over = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let read = || {
            let mut count = 0;
            while !is_over.load(Ordering::SeqCst) {
                match fs::read_to_string(&path) {
                    Ok(found) => assert!(is_whole(&found), "{} bytes", found.len()),
                    // Between two attempts there can be none for a moment.
                    Err(error) => assert_eq!(error.kind(), ErrorKind::NotFound),
                }
                count += 1;
            }
            count
        };
        let readers = [scope.spawn(read), scope.spawn(read)];
        let done: Result<(), _> = (0..200).try_for_each(|number| file.put(&text(number)));
        is_over.store(true, Ordering::SeqCst);
        assert!(readers.into_iter().all(|reader| reader.join().unwrap() > 0));
        done.unwrap();
    });
}

/// Another program that puts files of its own in the same place again and again. Whatever it has put there is still there,
/// or was moved aside for a moment and is back.
#[test]
fn a_file_that_somebody_puts_there_in_between_is_never_lost() {
    let scratch = Scratch::new();
    let is_over = AtomicBool::new(false);
    let (mut lost, mut theirs) = (0, 0);
    for round in 0..150 {
        let folder = scratch.path().join(format!("{round}"));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("attempt.txt");
        let mut file = AttemptFile::new(&path).unwrap();
        is_over.store(false, Ordering::SeqCst);
        let is_theirs = std::thread::scope(|scope| {
            let intruder = scope.spawn(|| {
                while !is_over.load(Ordering::SeqCst) {
                    // It takes the first moment in which that is possible.
                    if (fs::remove_file(&path).is_ok() || !path.exists())
                        && fs::write(folder.join("new"), "theirs").is_ok()
                        && fs::hard_link(folder.join("new"), &path).is_ok()
                    {
                        return true;
                    }
                }
                false
            });
            for number in 0..40 {
                if file.put(&format!("Attempt {number}.\n")).is_err() {
                    break;
                }
            }
            is_over.store(true, Ordering::SeqCst);
            intruder.join().unwrap()
        });
        if is_theirs {
            theirs += 1;
            lost += u32::from(fs::read_to_string(&path).ok().as_deref() != Some("theirs"));
        }
    }
    assert_eq!(lost, 0, "of {theirs}");
    println!("somebody else was there {theirs} times");
}

const CHILD: &str = "LEMMA_TEST_ATTEMPT";

/// Not a test. It puts one attempt after another into a file until somebody ends it.
#[test]
#[ignore = "the next test starts this and ends it"]
fn a_process_that_never_stops() {
    let Some(path) = std::env::var_os(CHILD) else { return };
    let mut file = AttemptFile::new(Path::new(&path)).unwrap();
    let mut number = 0;
    loop {
        file.put(&text(number)).unwrap();
        number += 1;
    }
}

#[test]
fn a_process_that_dies_leaves_one_whole_attempt() {
    for round in 0..24_u64 {
        let scratch = Scratch::new();
        let path = scratch.path().join("attempt.txt");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_process_that_never_stops", "--ignored"])
            .env(CHILD, &path)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = Instant::now();
        while fs::metadata(&path).map_or(0, |file| file.len()) == 0 {
            assert!(start.elapsed() < support::PATIENCE);
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(Duration::from_micros(round * 700));
        child.kill().unwrap();
        child.wait().unwrap();
        let left = others(&path);
        let whole = |path: &Path| fs::read_to_string(path).is_ok_and(|found| !found.is_empty() && is_whole(&found));
        let named = |end: &str| left.iter().find(|other| other.extension().is_some_and(|found| found == end));
        // What was still being written has another name, and so has what it was to replace.
        assert_eq!(left.len(), usize::from(named("tmp").is_some()) + usize::from(named("old").is_some()), "{left:?}");
        if path.exists() {
            assert!(whole(&path), "round {round}");
        } else {
            // It has died between two steps, and nothing is lost.
            assert!(whole(named("tmp").unwrap()) && whole(named("old").unwrap()), "round {round}");
        }
    }
}

/// Such as a program that has opened it only for itself and other readers.
#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_replaced_keeps_the_attempt_before() {
    use std::os::windows::fs::OpenOptionsExt;
    let scratch = Scratch::new();
    let path = scratch.path().join("attempt.txt");
    let mut file = AttemptFile::new(&path).unwrap();
    file.put("First.\n").unwrap();
    let open = || File::options().read(true).share_mode(1).open(&path).unwrap();
    let mut reader = open();
    assert!(file.put("Second.\n").is_err());
    let mut found = String::new();
    reader.read_to_string(&mut found).unwrap();
    assert_eq!((found.as_str(), fs::read_to_string(&path).unwrap().as_str()), ("First.\n", "First.\n"));
    // The new one is not lost either, until there is something newer or it is in its place.
    assert!(file.put("Third.\n").is_err());
    let [spare] = &others(&path)[..] else { panic!("one file") };
    assert_eq!((file.spare(), fs::read_to_string(spare).unwrap().as_str()), (Some(spare.as_path()), "Third.\n"));
    drop(reader);
    // The one that is there is the latest again.
    file.put("First.\n").unwrap();
    assert_eq!((file.spare(), others(&path)), (None, vec![]));
    file.put("Second.\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "Second.\n");
    assert_eq!((file.spare(), others(&path)), (None, vec![]));
    // Somebody who only reads for a moment is waited for.
    let reader = open();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(reader);
        });
        file.put("Third.\n").unwrap();
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "Third.\n");
}

#[cfg(windows)]
#[test]
fn nobody_else_can_change_the_file_in_between() {
    let scratch = Scratch::new();
    let (path, theirs) = (scratch.path().join("attempt.txt"), scratch.path().join("theirs.txt"));
    let mut file = AttemptFile::new(&path).unwrap();
    for next in ["", "First.\n"] {
        file.put(next).unwrap();
        fs::write(&theirs, "theirs").unwrap();
        assert!(fs::write(&path, "theirs").is_err());
        assert!(fs::remove_file(&path).is_err());
        assert!(fs::rename(&theirs, &path).is_err());
        assert!(fs::rename(&path, scratch.path().join("moved.txt")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), next);
    }
    drop(file);
    fs::rename(&theirs, &path).unwrap();
}
