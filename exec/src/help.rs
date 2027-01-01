//! The helper's whole life: one plan, one sandbox, one end.

use std::io;
use std::sync::Mutex;
use std::sync::mpsc::sync_channel;
use std::thread;

use crate::contain::{Out, contain};
use crate::key::is_user_closed;
use crate::wire::{self, Stream};
use crate::{Event, Why};

/// Does what the Lemma at the other end of the standard streams asks for.
pub fn help() -> i32 {
    let output = Mutex::new(io::stdout());
    let mut input = io::stdin();
    if output.lock().map_or(true, |mut to| wire::greet(&mut *to).is_err()) {
        return 1;
    }
    let refuse = |why| {
        let _ = output.lock().map(|mut to| wire::tell(&mut *to, &Event::Refused { why }));
        1
    };
    let Ok(asked) = wire::asked(&mut input) else { return refuse(Why::Malformed) };
    // The limits are Lemma's part. Without them this would start anything for anybody.
    if !crate::job::is_limited() {
        return refuse(Why::Failed);
    }
    // The end of the input is the end of Lemma. The job ends this process then anyway; this is the second way.
    let (sees, seen) = sync_channel(1);
    let watch = thread::Builder::new().spawn(move || {
        while wire::is_seen(&mut input) {
            let _ = sees.try_send(());
        }
        std::process::exit(2);
    });
    if watch.is_err() {
        return refuse(Why::Failed);
    }
    let seen = Mutex::new(seen);
    // Every other thread but this one has the token that the program will get.
    if !thread::spawn(is_user_closed).join().unwrap_or(false) {
        return refuse(Why::Exposed);
    }
    contain(&asked, &|out| {
        let Ok(mut to) = output.lock() else { return false };
        let is_shown = matches!(out, Out::Event(Event::Started { .. } | Event::Exited { .. }));
        let is_told = match out {
            Out::Event(event) => wire::tell(&mut *to, &event),
            Out::Text { is_error, bytes } => {
                wire::pass(&mut *to, if is_error { Stream::Error } else { Stream::Output }, bytes)
            }
        }
        .is_ok();
        drop(to);
        // The program and what it leaves stay in hand until Lemma has looked. If Lemma does not like it, it ends this process.
        is_told && (!is_shown || seen.lock().is_ok_and(|seen| seen.recv().is_ok()))
    });
    0
}
