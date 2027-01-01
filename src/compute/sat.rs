//! A SAT solver, and how somebody who does not trust it can tell whether it is right.
//!
//! `dimacs` and `lrat` read formulas and proofs. They run nothing. `programs` are the solver and the second checker, which run in
//! the sandbox. `refutation` lets both checkers look at a proof.
//!
//! A formula is in the memory as a whole while Lemma works with it, and a proof never is. With the limits below, that is at most
//! 128 MiB for the formula and 192 MiB for what its own checker knows about the proof, and most need a small part of it.
//! A larger formula or a proof that needs more gets no answer, and Lemma says why.

#[path = "sat/dimacs.rs"]
pub mod dimacs;
#[path = "sat/lrat.rs"]
pub mod lrat;
#[path = "sat/programs.rs"]
pub mod programs;
#[path = "sat/refutation.rs"]
pub mod refutation;

use std::fs::File;

use dimacs::{Dropped, Fault, Formula, Most};

use super::{Halt, Trouble};

/// How large a formula may be. Its numbers take 4 bytes each, and the list of them grows by doubling.
pub const MOST: Most = Most { variables: 2_000_000, numbers: 1 << 24 };
/// So long can the text of such a formula be that Lemma writes: a number has at most 8 characters and a space after it.
pub const TEXT: u64 = 9 * MOST.numbers as u64 + 64;
/// Somebody else can have written more spaces, and comments.
pub const FILE: u64 = 256 << 20;

/// Reads a formula from its beginning, unless somebody ends this.
pub fn read(file: &File, halt: &Halt) -> Result<(Formula, Dropped), Trouble> {
    let bytes = file.metadata().map_err(|_| Trouble::new("storage"))?.len();
    let odd = |why: String| Trouble::new("formula_unfit").with(why);
    if bytes > FILE {
        return Err(odd(format!("It is longer than {} MiB.", FILE >> 20)));
    }
    match Formula::read(halt.over(file), MOST) {
        Ok(read) => Ok(read),
        Err(_) if halt.is_over() => Err(Trouble::new("stopped")),
        Err(Fault::Storage) => Err(Trouble::new("storage")),
        Err(Fault::Form(why)) => Err(odd(why)),
    }
}
