//! Builds one sandbox for the Lemma that has started it, runs one program in it and ends.

// MXC's event library leaves this one to the application.
#[link(name = "advapi32")]
unsafe extern "system" {}

fn main() {
    let mut arguments = std::env::args().skip(1);
    if (arguments.next().as_deref(), arguments.next()) != (Some("--for-lemma"), None) {
        eprintln!("This program belongs to Lemma and does nothing on its own.");
        std::process::exit(2);
    }
    std::process::exit(lemma_exec::help::help());
}
