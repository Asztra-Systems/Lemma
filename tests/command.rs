//! The executable's command surface, driven from outside.

mod support;

use support::{Scratch, finish, lemma};

fn plain(text: &str) {
    assert!(!text.contains('\u{1b}') && !text.contains('▀') && !text.contains("[ ^ ^ ]"), "decorated: {text:?}");
}

#[test]
fn help_and_version_are_plain_and_leave_nothing_behind() {
    for (argument, expected) in [("--help", "Usage:"), ("-h", "Usage:"), ("--version", "lemma "), ("-V", "lemma ")] {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).arg(argument), b"");
        assert_eq!((done.code(), done.stderr.as_str()), (0, ""), "{argument}");
        assert!(done.stdout.contains(expected), "{argument}: {}", done.stdout);
        plain(&done.stdout);
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0, "{argument} created files");
    }
    let scratch = Scratch::new();
    let version = finish(lemma(&scratch).arg("--version"), b"").stdout;
    assert_eq!(version, format!("lemma {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn unsupported_commands_explain_themselves_and_exit_2() {
    for arguments in [
        &["frobnicate"][..],
        &["--frobnicate"],
        &["run"],
        &["run", "one", "two"],
        &["run", "--time", "soon", "hello"],
        &["run", "--time", "0s", "hello"],
        &["run", "--max-requests", "0", "hello"],
        &["run", "--max-requests"],
        &["run", ""],
        &["serve"],
        &["serve", "--stdio", "extra"],
        &["serve", "--stdio", "--persist"],
    ] {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.starts_with("lemma: ") && done.stderr.len() > 20, "{arguments:?}: {}", done.stderr);
        plain(&done.stderr);
    }
}

/// Nobody can promise what this costs at most, so no executable does it, and it does not even look for a key.
#[test]
fn the_executable_does_not_let_openai_work_by_itself() {
    let scratch = Scratch::new();
    let done = finish(lemma(&scratch).args(["run", "--native-persist", "hello"]), b"");
    assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
    assert!(done.stderr.contains("nobody can say yet what one request with it costs at most"), "{}", done.stderr);
    assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0, "it has left something behind");
}

/// Somebody has copied it from another computer, or the disk has lost a part of it.
#[cfg(windows)]
#[test]
fn a_key_that_nobody_can_open_can_be_deleted() {
    let scratch = Scratch::new();
    let key =
        |act: &str| finish(lemma(&scratch).args(["key", act, "--profile", "studio", "--provider", "openai"]), b"");
    let folder = scratch.path().join("home/host-studio");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("openai.secret"), b"this was never sealed").unwrap();
    let status = key("status");
    assert!(status.code() == 2 && status.stderr.contains("Save it again or remove it"), "{}", status.stderr);
    assert_eq!((key("remove").code(), key("status").code(), key("remove").code()), (0, 1, 1));
}

#[test]
fn a_limit_that_is_no_amount_is_refused_before_anything_is_sent() {
    for amount in ["0", "-2", "2,00", "a lot"] {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(["run", "--max-cost", amount, "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""));
        assert!(done.stderr.contains("an amount of dollars such as 0.50"), "{}", done.stderr);
    }
}

#[test]
fn without_a_connection_nothing_is_answered() {
    for arguments in [&["run", "hello"][..], &["run", "-"], &[]] {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(arguments), b"hello");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.contains("Start `lemma` in a terminal"), "{}", done.stderr);
        plain(&done.stderr);
    }
}

#[cfg(not(feature = "demo"))]
#[test]
fn a_normal_build_has_no_demo() {
    for arguments in [&["--demo"][..], &["run", "--demo", "hello"], &["serve", "--stdio", "--demo"]] {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(arguments), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{arguments:?}");
        assert!(done.stderr.contains("demo"), "{}", done.stderr);
    }
}

#[cfg(feature = "demo")]
mod demo {
    use super::*;
    use std::io::Read;
    use std::process::Stdio;

    const QUESTION: &str = "Find a nonzero element whose square is zero in ℚ[x]/(x²), and check it.";
    const FAILED: &str = "I tried 1, but its square is 1. That attempt failed, so I have no witness yet.\n";
    const FOUND: &str = "x works. It is nonzero, and its square is 0 in ℚ[x]/(x²). Evidence: qx2-square-zero(0,1)\n";

    #[test]
    fn standard_output_holds_only_the_answer() {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(["run", "--demo", "hello"]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (0, "Hello!\n"));
        assert!(done.stderr.contains("scripted"), "{}", done.stderr);
        plain(&done.stderr);
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 0);
    }

    #[test]
    fn persist_decides_whether_the_same_question_goes_on() {
        let scratch = Scratch::new();
        let off = finish(lemma(&scratch).args(["run", "--demo", QUESTION]), b"");
        assert_eq!((off.code(), off.stdout.as_str()), (0, FAILED));
        assert!(off.stderr.contains("2 requests, 1 check, 1 attempt"), "{}", off.stderr);

        let on = finish(lemma(&scratch).args(["run", "--demo", "--persist", QUESTION]), b"");
        assert_eq!((on.code(), on.stdout.as_str()), (0, FOUND));
        assert!(on.stderr.contains("4 requests, 2 checks, 2 attempts"), "{}", on.stderr);
        // The failed attempt stays visible, but never as the answer.
        assert!(on.stderr.contains(FAILED.trim_end()), "{}", on.stderr);
        plain(&on.stderr);
    }

    #[test]
    fn a_piped_prompt_is_complete_data() {
        let prompt = "/quit\n/persist\nZażółć gęślą jaźń — ℚ[x]/(x²) 🦀\r\n\tlast line";
        for arguments in [&["run", "--demo", "-"][..], &["--demo"]] {
            let scratch = Scratch::new();
            let done = finish(lemma(&scratch).args(arguments), prompt.as_bytes());
            assert_eq!(done.code(), 0, "{}", done.stderr);
            assert!(done.stdout.contains(&prompt.replace("\r\n", "\n")), "{arguments:?}: {}", done.stdout);
            plain(&done.stdout);
        }
    }

    #[test]
    fn a_piped_prompt_must_be_readable_text() {
        for input in [&b""[..], b"  \n", b"\xff\xfe\x00"] {
            let scratch = Scratch::new();
            let done = finish(lemma(&scratch).args(["run", "--demo", "-"]), input);
            assert_eq!((done.code(), done.stdout.as_str()), (2, ""), "{input:?}");
        }
    }

    #[test]
    fn a_request_limit_ends_persist_before_the_next_attempt() {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(["run", "--demo", "--persist", "--max-requests", "2", QUESTION]), b"");
        assert_eq!((done.code(), done.stdout.as_str()), (1, FAILED));
        assert!(done.stderr.contains("limit") && done.stderr.contains("2 requests, 1 check"), "{}", done.stderr);
    }

    #[test]
    fn a_time_limit_ends_a_reply_that_never_comes() {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(["run", "--demo", "--time", "1s", "wait"]), b"");
        assert_eq!(done.code(), 1);
        assert!(done.stderr.contains("Time limit"), "{}", done.stderr);
    }

    #[test]
    fn control_characters_in_a_reply_are_made_visible() {
        let scratch = Scratch::new();
        let done = finish(lemma(&scratch).args(["run", "--demo", "-"]), b"a\x1b[31mb\x07c");
        assert!(done.stdout.contains(r"a\x1b[31mb\x07c"), "{}", done.stdout);
        plain(&done.stdout);
    }

    #[test]
    fn a_closed_reader_ends_a_long_reply() {
        let scratch = Scratch::new();
        let mut child = lemma(&scratch)
            .args(["run", "--demo", "count"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut first = [0; 2];
        stdout.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"1\n");
        drop(stdout);
        assert_eq!(support::wait(&mut child).code(), Some(1));
    }
}
