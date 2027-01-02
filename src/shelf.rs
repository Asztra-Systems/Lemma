//! `lemma packages`: the public packages that programs can use, for whoever wants to see, prepare or remove them.

#[cfg(windows)]
use std::sync::Arc;

use crate::compute::Requirement;
#[cfg(windows)]
use crate::compute::{Halt, Leave, Shelf, Step, size, unavailable};
use crate::connect::Services;
use crate::once::note;
#[cfg(windows)]
use crate::os;

#[derive(Debug, PartialEq, Eq)]
pub enum Act {
    Show,
    /// So that they are here when somebody needs them, with or without a network.
    Add(Vec<Requirement>),
    /// Everything if there is no name.
    Remove(Option<Vec<Requirement>>),
}

fn nothing() -> i32 {
    note("This Lemma came without the parts that run programs, so it keeps no packages.");
    2
}

#[cfg(not(windows))]
pub fn run(_: &Services, _: &Act) -> i32 {
    nothing()
}

#[cfg(windows)]
pub fn run(services: &Services, act: &Act) -> i32 {
    let Some(install) = &services.compute else { return nothing() };
    let shelf = Shelf::new(Arc::clone(install), &services.home);
    match act {
        Act::Show => show(&shelf),
        Act::Add(wanted) => add(&shelf, wanted),
        Act::Remove(names) => match shelf.remove(names.as_deref()) {
            Ok(Some(true)) => show(&shelf),
            Ok(Some(false)) => {
                note("There is no such package here.");
                1
            }
            Ok(None) => {
                note("Another Lemma is using packages or getting some, so nothing was removed. Try again later.");
                1
            }
            Err(_) => {
                note("Not everything could be removed. Try again once no other program uses these files.");
                1
            }
        },
    }
}

#[cfg(windows)]
fn show(shelf: &Shelf) -> i32 {
    let kept = shelf.kept();
    let mut text: String =
        kept.iter().map(|one| format!("{:>8}  {} {}\n", size(one.bytes), one.name, one.version)).collect();
    match kept.iter().map(|one| one.bytes).sum::<u64>() {
        0 => text += "There are no packages. A program that needs some gets them from pypi.org.\n",
        all => text += &format!("{:>8}  in {}\n", size(all), shelf.folder().display()),
    }
    crate::cli::print(&text)
}

#[cfg(windows)]
fn add(shelf: &Shelf, wanted: &[Requirement]) -> i32 {
    let halt = Halt::default();
    let cancel = halt.cancel.clone();
    os::on_interrupt(Some(Box::new(move || cancel.trip())));
    let tell = |step: Step| step.words().iter().for_each(|words| note(words));
    let ready = shelf.prepare(wanted, &Leave::Any, &halt, &tell);
    os::on_interrupt(None);
    match ready {
        Ok(ready) => {
            let names = ready.wheels.iter().map(|wheel| format!("{} {}\n", wheel.name, wheel.version));
            crate::cli::print(&names.collect::<String>())
        }
        Err(trouble) if trouble.code == "stopped" => {
            note("Stopped. What was complete by then stays here.");
            130
        }
        Err(trouble) => {
            note(format!("{} {}", unavailable(trouble.code).trim_start_matches("Not run. "), trouble.more).trim_end());
            if !trouble.said.is_empty() {
                note(&format!("pip says: {}", trouble.said));
            }
            1
        }
    }
}
