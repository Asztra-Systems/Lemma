//! Checks an LRAT proof that a formula has no solution, line by line. It knows no solver and trusts none.
//!
//! What holds after every line: if the formula has a solution, then the clauses that are there now have one together. A
//! line that removes clauses cannot change that. A line that adds a clause names others, which have to show it in one
//! of two ways:
//!
//! - RUP: suppose that all literals of the new clause are false. In each clause that the line names all but one are
//!   false by then, so that one is true, until there is a clause where all are false. That cannot be. So every solution
//!   satisfies the new clause.
//! - RAT: suppose the same, and take the clauses with `-x`, where `x` is the first literal of the new one. For each of
//!   them suppose that its other literals are false too, and get to a contradiction as before. So if a solution does
//!   not satisfy the new clause, each of these has a true literal besides `-x`. Let `x` be true instead, and everything
//!   is satisfied. Solvers need this for new variables.
//!
//! Nothing satisfies the empty clause. Once it is there, the formula has no solution.

use std::fmt::{self, Display, Formatter};
use std::io::{ErrorKind, Read};

use super::dimacs::{Formula, index, number, places};

/// So many bytes of a proof are read at once.
const PIECE: usize = 1 << 16;
/// After so many literals somebody is asked whether this shall go on. That takes a millisecond, or 30 if the processor
/// has to wait for the memory each time.
const STRETCH: usize = 1 << 18;
/// For so many added clauses, and for as many literals, there is a place from the first one on.
const LEAST: usize = 1_024;
/// What each literal of the variables takes: whether it is false, its place among those that are, and how many clauses
/// have it.
const LITERAL: u64 = 1 + 4 + 4;

/// What was in a proof that is right from its beginning to its end.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub added: u64,
    pub removed: u64,
    /// How many of the added clauses were accepted by the second rule (RAT). They need not follow from the others.
    pub rat: u64,
    /// How many literals the longest of them has.
    pub longest: u32,
    pub bytes: u64,
}

/// Why a proof shows nothing. The formula may still have no solution.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This is no LRAT proof. Where and why, in words for a person.
    Form(String),
    /// A line does what it may not do.
    Step(String),
    /// Every line is right, and none has the empty clause.
    Unfinished,
    /// It takes more memory than it may.
    Memory,
    /// Somebody has ended this.
    Stopped,
    /// Nobody could read the proof to its end.
    Storage,
}

impl Display for Refusal {
    fn fmt(&self, to: &mut Formatter<'_>) -> fmt::Result {
        to.write_str(match self {
            Self::Form(what) | Self::Step(what) => what,
            Self::Unfinished => "Every line of the proof is right, but it never gets to the empty clause.",
            Self::Memory => "Checking the proof takes more memory than it may.",
            Self::Stopped => "Somebody has ended the check.",
            Self::Storage => "The proof could not be read.",
        })
    }
}

/// Checks a proof in the text or the binary form. It is read to its end even if the empty clause comes earlier: what is
/// kept as a proof is the whole file. `memory` is for everything but the formula and the piece of the proof that is being
/// read, in bytes.
pub fn check(formula: &Formula, proof: impl Read, memory: u64, is_over: &dyn Fn() -> bool) -> Result<Report, Refusal> {
    let mut proof = Proof { from: proof, piece: vec![0; PIECE], at: 0, end: 0, before: 0, is_text: false, is_over };
    proof.is_text = !matches!(proof.peek()?, None | Some(b'a' | b'd'));
    let mut checker = Checker::new(formula, memory, Pace { done: 0, is_over })?;
    let mut last = formula.count() as u64;
    loop {
        match proof.line()? {
            Line::End => break,
            Line::Remove => loop {
                match proof.clause_number(0)? {
                    0 => break,
                    id => checker.remove(id)?,
                }
            },
            Line::Add(id) if id > last => {
                checker.add(id, &mut proof)?;
                last = id;
            }
            Line::Add(id) => return Err(step(id, "its number has to be larger than all before it")),
        }
    }
    let bytes = proof.before + proof.at as u64;
    if checker.is_refuted { Ok(Report { bytes, ..checker.report }) } else { Err(Refusal::Unfinished) }
}

fn step(id: u64, what: impl Display) -> Refusal {
    Refusal::Step(format!("In the line for clause {id}, {what}."))
}

fn missing(id: u64, other: u64) -> Refusal {
    step(id, format!("clause {other} is named, which is not there"))
}

/// Asks now and then whether this shall go on.
struct Pace<'a> {
    done: usize,
    is_over: &'a dyn Fn() -> bool,
}

impl Pace<'_> {
    fn work(&mut self, literals: usize) -> Result<(), Refusal> {
        self.done += literals;
        if self.done >= STRETCH {
            self.done = 0;
            if (self.is_over)() {
                return Err(Refusal::Stopped);
            }
        }
        Ok(())
    }
}

/// A clause that the proof has added.
struct Added {
    id: u64,
    /// Where its literals begin.
    start: usize,
    length: u32,
    /// Whether nobody has removed it.
    is_there: bool,
}

/// The clauses that are there.
struct Clauses<'a> {
    formula: &'a Formula,
    /// For each number of a clause of the formula whether nobody has removed it. There is none with the number 0.
    is_there: Vec<bool>,
    /// In the order of their numbers. Removed ones stay until somebody needs their room. With a piece of memory for
    /// each clause, a proof could make holes that nobody counts, and to give a million pieces back takes too long.
    added: Vec<Added>,
    /// Those of the added clauses, one clause after the other.
    literals: Vec<i32>,
}

impl Clauses<'_> {
    /// Its number if the formula has this clause, or once had it.
    fn original(&self, id: u64) -> Option<usize> {
        usize::try_from(id).ok().filter(|id| *id < self.is_there.len())
    }

    fn get(&self, id: u64) -> Option<&[i32]> {
        match self.original(id) {
            Some(id) => self.is_there[id].then(|| self.formula.clause(id)),
            None => {
                let one = self.place(id).map(|at| &self.added[at])?;
                Some(&self.literals[one.start..one.start + one.length as usize])
            }
        }
    }

    /// Where among the added clauses this one is.
    fn place(&self, id: u64) -> Option<usize> {
        self.added.binary_search_by_key(&id, |one| one.id).ok().filter(|at| self.added[*at].is_there)
    }
}

/// The literals that are false if the clause of the present line is.
struct Supposed {
    is_false: Vec<bool>,
    /// The same literals, in the order in which that was found out.
    order: Vec<i32>,
}

impl Supposed {
    fn has(&self, literal: i32) -> bool {
        self.is_false[index(literal)]
    }

    fn add(&mut self, literal: i32) {
        if !std::mem::replace(&mut self.is_false[index(literal)], true) {
            self.order.push(literal);
        }
    }
}

/// Notes for each literal of this clause that one more clause has it.
fn count(having: &mut [u32], pace: &mut Pace<'_>, clause: &[i32]) -> Result<(), Refusal> {
    pace.work(1)?;
    for part in clause.chunks(STRETCH) {
        pace.work(part.len())?;
        for &literal in part {
            let having = &mut having[index(literal)];
            *having = having.checked_add(1).ok_or(Refusal::Memory)?;
        }
    }
    Ok(())
}

/// A place for so many. A few bytes of a proof can ask for more than this computer has, and that must not end Lemma.
fn room<T>(length: usize) -> Result<Vec<T>, Refusal> {
    let mut new = Vec::new();
    new.try_reserve_exact(length).map_err(|_| Refusal::Memory)?;
    Ok(new)
}

/// The same table with zeros at its end. It is written in parts because nobody should wait for all of it.
fn longer<T: Copy + Default>(table: &[T], length: usize, pace: &mut Pace<'_>) -> Result<Vec<T>, Refusal> {
    let mut new = room(length)?;
    for part in table.chunks(STRETCH) {
        pace.work(part.len())?;
        new.extend_from_slice(part);
    }
    while new.len() < length {
        let more = STRETCH.min(length - new.len());
        pace.work(more)?;
        new.resize(new.len() + more, T::default());
    }
    Ok(new)
}

struct Checker<'a> {
    clauses: Clauses<'a>,
    supposed: Supposed,
    /// For each literal how many of the clauses that are there have it.
    having: Vec<u32>,
    pace: Pace<'a>,
    used: u64,
    memory: u64,
    is_refuted: bool,
    report: Report,
}

impl<'a> Checker<'a> {
    fn new(formula: &'a Formula, memory: u64, pace: Pace<'a>) -> Result<Self, Refusal> {
        let mut own = Self {
            clauses: Clauses { formula, is_there: Vec::new(), added: Vec::new(), literals: Vec::new() },
            supposed: Supposed { is_false: Vec::new(), order: Vec::new() },
            having: Vec::new(),
            pace,
            used: 0,
            memory,
            is_refuted: false,
            report: Report::default(),
        };
        own.take(formula.count() as u64 + 1)?;
        own.clauses.is_there = room(formula.count() + 1)?;
        own.clauses.is_there.resize(formula.count() + 1, true);
        own.clauses.is_there[0] = false;
        own.reach(formula.variables())?;
        for clause in formula.clauses() {
            count(&mut own.having, &mut own.pace, clause)?;
            own.is_refuted |= clause.is_empty();
        }
        Ok(own)
    }

    fn take(&mut self, bytes: u64) -> Result<(), Refusal> {
        self.used += bytes;
        if self.used > self.memory { Err(Refusal::Memory) } else { Ok(()) }
    }

    /// Makes room for this variable, and for as many again as there are. A proof can bring one new variable after the
    /// other.
    fn reach(&mut self, variable: u32) -> Result<(), Refusal> {
        let before = self.having.len();
        if places(variable) > before {
            let after = places(variable).max(2 * before);
            // While they are copied, the old ones are there as well.
            self.take(LITERAL * after as u64)?;
            self.supposed.is_false = longer(&self.supposed.is_false, after, &mut self.pace)?;
            self.having = longer(&self.having, after, &mut self.pace)?;
            let known = self.supposed.order.len();
            self.supposed.order = longer(&self.supposed.order, after, &mut self.pace)?;
            self.supposed.order.truncate(known);
            self.used -= LITERAL * before as u64;
        }
        Ok(())
    }

    fn remove(&mut self, id: u64) -> Result<(), Refusal> {
        let gone = || Refusal::Step(format!("The proof removes clause {id}, which is not there."));
        for part in self.clauses.get(id).ok_or_else(gone)?.chunks(STRETCH) {
            self.pace.work(part.len())?;
            part.iter().for_each(|&literal| self.having[index(literal)] -= 1);
        }
        match self.clauses.original(id) {
            Some(id) => self.clauses.is_there[id] = false,
            None => self.clauses.place(id).into_iter().for_each(|at| self.clauses.added[at].is_there = false),
        }
        self.report.removed += 1;
        Ok(())
    }

    /// Makes room for one more clause with so many literals. If there is none, the clauses move to where they have
    /// twice the room that they need, and the removed ones stay behind. Where few are there at a time this happens often, and
    /// a long one among them is copied each time. So there are never fewer than [`LEAST`] places.
    fn make_room(&mut self, more: usize) -> Result<(), Refusal> {
        let Clauses { added, literals, .. } = &self.clauses;
        if added.len() < added.capacity() && literals.capacity() - literals.len() >= more {
            return Ok(());
        }
        let size =
            |clauses: usize, literals: usize| (size_of::<Added>() * clauses + size_of::<i32>() * literals) as u64;
        let before = size(added.capacity(), literals.capacity());
        let (mut clauses, mut length) = (2, 2 * more);
        for part in added.chunks(STRETCH) {
            self.pace.work(part.len())?;
            for one in part.iter().filter(|one| one.is_there) {
                (clauses, length) = (clauses + 2, length + 2 * one.length as usize);
            }
        }
        (clauses, length) = (clauses.max(LEAST), length.max(LEAST));
        self.take(size(clauses, length))?;
        let Clauses { added, literals, .. } = &self.clauses;
        let (mut new_added, mut new_literals) = (room(clauses)?, room(length)?);
        for one in added.iter() {
            self.pace.work(1)?;
            if one.is_there {
                new_added.push(Added { start: new_literals.len(), ..*one });
                for part in literals[one.start..][..one.length as usize].chunks(STRETCH) {
                    self.pace.work(part.len())?;
                    new_literals.extend_from_slice(part);
                }
            }
        }
        (self.clauses.added, self.clauses.literals) = (new_added, new_literals);
        self.used -= before;
        Ok(())
    }

    /// Reads the rest of a line and adds its clause if that is right.
    fn add<R: Read>(&mut self, id: u64, proof: &mut Proof<'_, R>) -> Result<(), Refusal> {
        loop {
            let number = proof.number()?;
            if number == 0 {
                break;
            }
            let literal = i32::try_from(number).ok().filter(|literal| *literal != i32::MIN);
            let literal = literal.ok_or_else(|| proof.wrong("a literal is too large"))?;
            self.reach(literal.unsigned_abs())?;
            self.supposed.add(literal);
        }
        // These are its literals, each once. More will follow.
        let length = self.supposed.order.len();
        self.follow(id, proof)?;
        self.forget(length)?;
        self.make_room(length)?;
        let Clauses { added, literals, .. } = &mut self.clauses;
        let start = literals.len();
        literals.extend_from_slice(&self.supposed.order);
        added.push(Added { id, start, length: length as u32, is_there: true });
        count(&mut self.having, &mut self.pace, &self.supposed.order)?;
        self.is_refuted |= length == 0;
        self.report.added += 1;
        self.report.longest = self.report.longest.max(length as u32);
        self.forget(0)
    }

    /// Reads the hints of a line and looks whether they show that its clause may be added. All its literals are
    /// supposed to be false.
    fn follow<R: Read>(&mut self, id: u64, proof: &mut Proof<'_, R>) -> Result<(), Refusal> {
        let first = self.supposed.order.first().copied();
        let mut hint = proof.number()?;
        while hint > 0 {
            if self.force(id, hint.unsigned_abs())? {
                // Nothing that a line says after this can make it wrong.
                while proof.number()? != 0 {}
                return Ok(());
            }
            hint = proof.number()?;
        }
        let no_contradiction = || step(id, "the named clauses lead to no contradiction");
        // The empty clause has no literal that could become true instead.
        let first = first.ok_or_else(no_contradiction)?;
        let known = self.supposed.order.len();
        // Each number has to be larger or smaller than all before it, so none counts twice. Solvers write them in one order or
        // the other.
        let (mut seen, mut least, mut most) = (0, u64::MAX, 0);
        while hint < 0 {
            let other = hint.unsigned_abs();
            if (least..=most).contains(&other) {
                return Err(step(id, format!("clause {other} with the opposite is named out of order")));
            }
            self.forget(known)?;
            let mut is_closed = self.oppose(id, other, -first)?;
            hint = proof.number()?;
            while hint > 0 {
                is_closed = is_closed || self.force(id, hint.unsigned_abs())?;
                hint = proof.number()?;
            }
            if !is_closed {
                return Err(step(id, format!("the clauses named for clause {other} lead to no contradiction")));
            }
            (seen, least, most) = (seen + 1, least.min(other), most.max(other));
        }
        match self.having[index(-first)] {
            all if all == seen => {
                self.report.rat += 1;
                Ok(())
            }
            _ if seen == 0 => Err(no_contradiction()),
            all => Err(step(id, format!("only {seen} of the {all} clauses with {} are named", -first))),
        }
    }

    /// Takes the only literal of this clause that is not false for true. If there is none, that is a contradiction.
    fn force(&mut self, id: u64, other: u64) -> Result<bool, Refusal> {
        let mut left = None;
        for part in self.clauses.get(other).ok_or_else(|| missing(id, other))?.chunks(STRETCH) {
            self.pace.work(part.len())?;
            for &literal in part {
                if !self.supposed.has(literal) && left.replace(literal).is_some() {
                    return Err(step(id, format!("clause {other} is named, which has two literals that can be true")));
                }
            }
        }
        left.into_iter().for_each(|literal| self.supposed.add(-literal));
        Ok(left.is_none())
    }

    /// Supposes that no literal of this clause is true besides `opposite`. If one of them has to be, that is a
    /// contradiction.
    fn oppose(&mut self, id: u64, other: u64, opposite: i32) -> Result<bool, Refusal> {
        let (mut has_opposite, mut is_closed) = (false, false);
        for part in self.clauses.get(other).ok_or_else(|| missing(id, other))?.chunks(STRETCH) {
            self.pace.work(part.len())?;
            for &literal in part {
                if literal == opposite {
                    has_opposite = true;
                } else {
                    is_closed |= self.supposed.has(-literal);
                    self.supposed.add(literal);
                }
            }
        }
        if has_opposite {
            Ok(is_closed)
        } else {
            Err(step(id, format!("clause {other} is named, which has no {opposite}")))
        }
    }

    /// Takes back what was supposed, except for the first `length` literals.
    fn forget(&mut self, length: usize) -> Result<(), Refusal> {
        while self.supposed.order.len() > length {
            let from = self.supposed.order.len().saturating_sub(STRETCH).max(length);
            self.pace.work(self.supposed.order.len() - from)?;
            for literal in self.supposed.order.drain(from..) {
                self.supposed.is_false[index(literal)] = false;
            }
        }
        Ok(())
    }
}

enum Line {
    Add(u64),
    Remove,
    End,
}

/// The numbers of a proof. It is never in the memory as a whole.
struct Proof<'a, R> {
    from: R,
    piece: Vec<u8>,
    at: usize,
    end: usize,
    /// How many bytes were before this piece.
    before: u64,
    is_text: bool,
    is_over: &'a dyn Fn() -> bool,
}

impl<R: Read> Proof<'_, R> {
    fn wrong(&self, what: &str) -> Refusal {
        Refusal::Form(format!("After {} bytes of the proof, {what}.", self.before + self.at as u64))
    }

    /// The next byte, which stays the next one. Nothing at the end.
    #[inline]
    fn peek(&mut self) -> Result<Option<u8>, Refusal> {
        if self.at == self.end {
            self.turn()?;
        }
        Ok(self.piece[..self.end].get(self.at).copied())
    }

    fn turn(&mut self) -> Result<(), Refusal> {
        if (self.is_over)() {
            return Err(Refusal::Stopped);
        }
        self.before += self.end as u64;
        (self.at, self.end) = (0, 0);
        self.end = loop {
            match self.from.read(&mut self.piece) {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                read => break read.map_err(|_| Refusal::Storage)?,
            }
        };
        Ok(())
    }

    #[inline]
    fn byte(&mut self) -> Result<u8, Refusal> {
        let byte = self.peek()?.ok_or_else(|| self.wrong("it ends within a line"))?;
        self.at += 1;
        Ok(byte)
    }

    fn skip_space(&mut self) -> Result<(), Refusal> {
        while self.peek()?.is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.at += 1;
        }
        Ok(())
    }

    /// The beginning of the next line. What follows are the literals and hints of an addition, or the numbers of what
    /// goes.
    fn line(&mut self) -> Result<Line, Refusal> {
        if self.is_text {
            self.skip_space()?;
        }
        let Some(first) = self.peek()? else { return Ok(Line::End) };
        if self.is_text {
            let id = self.clause_number(1)?;
            self.skip_space()?;
            let is_removal = self.peek()? == Some(b'd');
            self.at += usize::from(is_removal);
            return Ok(if is_removal { Line::Remove } else { Line::Add(id) });
        }
        self.at += 1;
        match first {
            b'a' => Ok(Line::Add(self.clause_number(1)?)),
            b'd' => Ok(Line::Remove),
            _ => Err(self.wrong("there is something else than a line that begins with a or d")),
        }
    }

    /// The number of a clause, or at least a number that is not smaller than this.
    fn clause_number(&mut self, least: u64) -> Result<u64, Refusal> {
        let number = u64::try_from(self.number()?).ok().filter(|number| *number >= least);
        number.ok_or_else(|| self.wrong("there is a number that no clause has"))
    }

    #[inline]
    fn number(&mut self) -> Result<i64, Refusal> {
        if self.is_text {
            return self.word();
        }
        // Seven bits at a time, the lowest first. The last bit of all is the sign.
        let (mut value, mut shift) = (0_u64, 0);
        loop {
            let byte = self.byte()?;
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                // There are other ways to write a number, and no solver has a reason for them.
                if byte == 0 && shift > 0 || value == 1 {
                    return Err(self.wrong("a number is written in an odd way"));
                }
                let size = (value >> 1) as i64;
                return Ok(if value & 1 == 0 { size } else { -size });
            }
            shift += 7;
            if shift == 63 {
                return Err(self.wrong("a number is too large"));
            }
        }
    }

    fn word(&mut self) -> Result<i64, Refusal> {
        self.skip_space()?;
        // No number has more than 20 characters.
        let (mut word, mut length) = ([0; 21], 0);
        while let Some(byte) = self.peek()?.filter(|byte| !byte.is_ascii_whitespace() && length < word.len()) {
            word[length] = byte;
            length += 1;
            self.at += 1;
        }
        if length == 0 {
            self.byte()?;
        }
        number(&word[..length]).ok_or_else(|| self.wrong("there is something else than a number"))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;

    use super::super::dimacs::Most;
    use super::*;

    /// Two colors for the three corners of a triangle.
    const K3: &str = "p cnf 3 6\n1 2 0\n-1 -2 0\n2 3 0\n-2 -3 0\n3 1 0\n-3 -1 0\n";
    const RIGHT: &str = "7 1 0 1 5 4 0\n8 0 7 2 6 3 0\n";
    const MOST: Most = Most { variables: 1_000_000, numbers: 1_000_000 };

    fn formula(text: &str) -> Formula {
        Formula::read(text.as_bytes(), MOST).unwrap().0
    }

    fn run(text: &str, proof: &[u8]) -> Result<Report, Refusal> {
        check(&formula(text), proof, 1 << 20, &|| false)
    }

    /// How many lines of each kind there were: those that add, those of them that are RAT, and clauses that were
    /// removed.
    fn counts(said: Result<Report, Refusal>) -> Result<[u64; 3], String> {
        said.map(|report| [report.added, report.rat, report.removed]).map_err(|refusal| refusal.to_string())
    }

    fn packed(numbers: &[i64]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for number in numbers {
            let mut value = 2 * number.unsigned_abs() + u64::from(*number < 0);
            while value > 127 {
                bytes.push(value as u8 | 128);
                value >>= 7;
            }
            bytes.push(value as u8);
        }
        bytes
    }

    /// The binary form of a proof in the text form.
    fn binary(text: &str) -> Vec<u8> {
        let line = |line: &str| {
            let (kind, from) = if line.contains('d') { (b"d", 2) } else { (b"a", 0) };
            let numbers = line.split(' ').skip(from).map(|word| word.parse().unwrap()).collect::<Vec<_>>();
            [&kind[..], &packed(&numbers)].concat()
        };
        text.lines().flat_map(line).collect()
    }

    /// The files with which other checkers were compared, and what those say about them.
    #[test]
    fn the_proofs_about_the_triangle_are_told_apart() {
        let extra = K3.replace("3 6", "6 6");
        let valid = b"a\x0e\x02\0\x02\n\x08\0a\x10\0\x0e\x04\x0c\x06\0";
        // It has the byte that ends a text for some programs on Windows.
        let ctrl_z =
            b"a\x0e\x02\0\x02\n\x08\0a\x10\x02\0\x02\n\x08\0d\x0e\0a\x12\x02\0\x02\n\x08\0d\x10\0a\x14\x02\0\x02\n\
            \x08\0d\x12\0a\x16\x02\0\x02\n\x08\0d\x14\0a\x18\x02\0\x02\n\x08\0d\x16\0a\x1a\0\x18\x04\x0c\x06\0";
        for (formula, proof, expected) in [
            (K3, RIGHT.as_bytes(), [2, 0, 0]),
            (K3, valid, [2, 0, 0]),
            (K3, ctrl_z, [7, 0, 5]),
            (&extra, b"a\x0e\x02\r\n\0\x02\n\x08\0a\x10\x02\0\x02\n\x08\0a\x12\0\x10\x04\x0c\x06\0", [3, 0, 0]),
            // Without the byte that Windows takes from the one before, it is still a proof.
            (&extra, b"a\x0e\x02\n\0\x02\n\x08\0a\x10\x02\0\x02\n\x08\0a\x12\0\x10\x04\x0c\x06\0", [3, 0, 0]),
            (K3, b"a\x0e\x02\0\n\x02\x08\0a\x10\0\x0e\x04\x0c\x06\0", [2, 0, 0]),
        ] {
            let report = run(formula, proof).unwrap();
            assert_eq!(report.bytes, proof.len() as u64);
            assert_eq!(counts(Ok(report)), Ok(expected));
        }
        let why = |formula: &str, proof: &[u8]| run(formula, proof).unwrap_err().to_string();
        let changed = K3.replace("3 1 0", "3 2 0");
        let two = "In the line for clause 7, clause 5 is named, which has two literals that can be true.";
        let none = "In the line for clause 8, the named clauses lead to no contradiction.";
        assert_eq!(why(&changed, valid), two);
        assert_eq!(why(K3, b"7 1 0 1 5 4 0\n8 0 7 2 6 5 0\n"), none);
        for (proof, bytes) in [(&ctrl_z[..], 64), (valid, 15), (valid, 13)] {
            let ends = format!("After {bytes} bytes of the proof, it ends within a line.");
            assert_eq!(why(K3, &proof[..bytes]), ends);
        }
        assert_eq!(run(K3, b"7 1 0 1 5 4 0\n"), Err(Refusal::Unfinished));
        assert_eq!(run(K3, b""), Err(Refusal::Unfinished));
    }

    #[test]
    fn every_line_has_to_be_right_in_both_forms() {
        let wrong = |id: u64, what: &str| Err(format!("In the line for clause {id}, {what}."));
        let missing = |id, other: u64| wrong(id, &format!("clause {other} is named, which is not there"));
        let two =
            |id, other: u64| wrong(id, &format!("clause {other} is named, which has two literals that can be true"));
        let none = |id| wrong(id, "the named clauses lead to no contradiction");
        let open =
            |id, other: u64| wrong(id, &format!("the clauses named for clause {other} lead to no contradiction"));
        let out = |id, other: u64| wrong(id, &format!("clause {other} with the opposite is named out of order"));
        let late = |id| wrong(id, "its number has to be larger than all before it");
        let gone = |id: u64| Err(format!("The proof removes clause {id}, which is not there."));
        let unfinished = || Err(Refusal::Unfinished.to_string());
        // These two and a third one give a new variable its meaning: 1 and 2 are both true.
        let both = |line: &str| format!("7 -4 1 0 0\n8 -4 2 0 0\n{line}\n");
        // If 5 is false, 4 is true. Without that, nothing here rules a clause with -1 out.
        let shared = "p cnf 5 5\n-1 2 0\n-1 3 0\n5 4 0\n2 -4 0\n3 -4 0\n";
        for (formula, proof, expected) in [
            // What a line says after its contradiction does not matter. What comes after the empty clause does.
            (K3, "7 1 0 1 5 4 6 99 -3 0\n8 0 7 2 6 3 0\n", Ok([2, 0, 0])),
            (K3, "7 1 0 1 5 4 0\n8 0 7 2 6 3 0\n8 d 8 1 0\n9 1 0 7 0\n", Ok([3, 0, 2])),
            (K3, "7 1 0 1 5 4 0\n8 0 7 2 6 3 0\n9 -1 0 7 0\n", none(9)),
            (K3, "7 1 0 1 5 4 0\n8 0 7 2 6 3 0\n9 2 0 40 0\n", missing(9, 40)),
            // Whoever says something twice says nothing new.
            (K3, "7 1 1 0 1 1 5 1 5 4 0\n9 0 7 7 2 6 3 0\n", Ok([2, 0, 0])),
            (K3, "7 1 0 2 1 5 4 0\n", two(7, 2)),
            (K3, "7 0 7 0\n", missing(7, 7)),
            (K3, "7 0 8 0\n8 0 7 2 6 3 0\n", missing(7, 8)),
            (K3, "7 0 -1 -2 0\n", none(7)),
            (K3, "7 1 0 1 5 4 0\n7 0 7 2 6 3 0\n", late(7)),
            (K3, "6 1 0 1 5 4 0\n", late(6)),
            ("p cnf 3 0\n", "5 -1 -2 0 1 0\n", missing(5, 1)),
            (K3, "7 1 0 1 5 4 0\n7 d 0\n8 0 7 2 6 3 0\n8 d 7 2 0\n", Ok([2, 0, 2])),
            (K3, "7 1 0 1 5 4 0\n7 d 2 0\n8 0 7 2 6 3 0\n", missing(8, 2)),
            (K3, "7 1 0 1 5 4 0\n7 d 1 1 0\n", gone(1)),
            (K3, "7 1 0 1 5 4 0\n7 d 7 7 0\n", gone(7)),
            (K3, "7 d 1000000000 0\n", gone(1_000_000_000)),
            // A clause that is always true needs its hints as every other one.
            (K3, "7 2 -2 0 0\n", none(7)),
            (K3, "7 2 -2 0 2 1 0\n8 1 0 1 5 4 0\n9 0 8 2 6 3 0\n", Ok([3, 0, 0])),
            (K3, "7 4 -4 0 0\n8 4 -4 0 -7 0\n", unfinished()),
            (K3, "7 4 -4 0 0\n8 4 0 -7 0\n", open(8, 7)),
            (K3, &(both("9 4 -1 -2 0 -7 -8 0") + "10 1 0 1 5 4 0\n11 0 10 2 6 3 0\n"), Ok([5, 3, 0])),
            (K3, &both("9 4 -1 -2 0 -7 0"), wrong(9, "only 1 of the 2 clauses with -4 are named")),
            (K3, &both("9 4 -1 -2 0 -8 -7 0"), unfinished()),
            (K3, &both("9 4 -1 -2 0 -7 -7 0"), out(9, 7)),
            (K3, &both("9 4 -1 -2 0 -8 -7 -8 0"), out(9, 8)),
            (K3, &(both("9 -4 1 2 3 0 0") + "10 4 -1 -2 0 -8 -7 -9 0\n"), unfinished()),
            (K3, &(both("9 -4 1 2 3 0 0") + "10 4 -1 -2 0 -7 -9 -8 0\n"), out(10, 8)),
            // What follows its contradiction does not matter there either.
            (K3, &both("9 4 -1 -2 0 -7 1 -8 2 0"), unfinished()),
            (K3, &both("9 4 -1 -2 0 -6 -7 -8 0"), wrong(9, "clause 6 is named, which has no -4")),
            (K3, &both("9 4 -1 -2 0 0"), none(9)),
            (K3, &both("9 4 -1 0 -7 -8 0"), open(9, 8)),
            // Only the first literal counts, and it does so however often it comes.
            (K3, &both("9 -1 4 -2 0 -7 -8 0"), wrong(9, "clause 8 is named, which has no 1")),
            (K3, &both("9 4 4 -1 4 -2 0 -7 -8 0"), unfinished()),
            (K3, &both("8 d 7 0\n9 4 -2 0 -7 -8 0"), missing(9, 7)),
            (K3, &both("8 d 7 0\n9 4 -2 0 -8 0"), unfinished()),
            (shared, "6 1 5 0 3 -1 4 -2 5 0\n", unfinished()),
            (shared, "6 1 5 0 3 4 -1 -2 5 0\n", unfinished()),
            (shared, "6 1 5 0 -1 3 4 -2 5 0\n", open(6, 2)),
            (shared, "6 1 5 0 -1 5 -2 5 0\n", two(6, 5)),
            // A formula with the empty clause needs no proof.
            ("p cnf 1 2\n1 0\n0\n", "", Ok([0, 0, 0])),
            ("p cnf 1 2\n1 0\n0\n", "2 d 2 0\n", Ok([0, 0, 1])),
            ("p cnf 1 2\n1 0\n0\n", "2 d 2 0\n3 -1 0 0\n", none(3)),
            ("p cnf 0 1\n0\n", "2 5 0 1 0\n", Ok([1, 0, 0])),
        ] {
            assert_eq!(counts(run(formula, proof.as_bytes())), expected, "{formula}{proof}");
            assert_eq!(counts(run(formula, &binary(proof))), expected, "{formula}{proof} in the binary form");
        }
    }

    #[test]
    fn what_is_no_proof_is_refused_with_its_place() {
        let first = binary("7 1 0 1 5 4 0\n");
        let (odd, too_large) = ("a number is written in an odd way", "a number is too large");
        let (no_number, no_clause) = ("there is something else than a number", "there is a number that no clause has");
        let (no_line, no_literal) =
            ("there is something else than a line that begins with a or d", "a literal is too large");
        for (proof, after, why) in [
            (&b"s VERIFIED\n"[..], 1, no_number),
            (b"7 1 0 1 5 4", 11, "it ends within a line"),
            (b"7 1 0 1 5 4 \n", 13, "it ends within a line"),
            (b"7 1 0 1 5 04 0\n", 12, no_number),
            (b"7 1 0 1 5 -0\n", 12, no_number),
            (b"7 1 0 1 5 4x 0\n", 12, no_number),
            (b"-7 1 0 1 5 4 0\n", 2, no_clause),
            (b"0 1 0 1 5 4 0\n", 1, no_clause),
            (b"7 d -1 0\n", 6, no_clause),
            (b"7 9223372036854775808 0 0\n", 21, no_number),
            (b"7 -1234567890123456789012 0 0\n", 23, no_number),
            (b"7 2147483648 0 0\n", 12, no_literal),
            (b"7 -2147483648 0 0\n", 13, no_literal),
            (&[&first[..], b"7 1 0"].concat(), 9, no_line),
            (&[&binary(RIGHT)[..], b"garbage"].concat(), 17, no_line),
            (b"a\x8e\0\x02\0\x02\n\x08\0", 3, odd),
            (b"a\x0e\x01\0\x02\n\x08\0", 3, odd),
            (b"a\x0e\x02\0\x02\n\x08\x01\0", 8, odd),
            (b"a\x0f\x02\0\x02\n\x08\0", 2, no_clause),
            (b"d\x0f\0", 2, no_clause),
            (b"a\0\x02\0\x02\n\x08\0", 2, no_clause),
            (b"a\x80\x80\x80\x80\x80\x80\x80\x80\x80\x01", 10, too_large),
            (&[b"a\x0e", &packed(&[1 << 31])[..]].concat(), 7, no_literal),
            (&[b"a\x0e", &packed(&[-1 << 31])[..]].concat(), 7, no_literal),
        ] {
            let expected = Refusal::Form(format!("After {after} bytes of the proof, {why}."));
            assert_eq!(run(K3, proof), Err(expected), "{}", proof.escape_ascii());
        }
        for good in
            [RIGHT.replace('\n', "\r\n"), RIGHT.trim_end().into(), format!("\n{}\n\n", RIGHT.replace(' ', "  "))]
        {
            assert_eq!(counts(run(K3, good.as_bytes())), Ok([2, 0, 0]), "{good:?}");
        }
        assert_eq!(run(K3, b"\n"), Err(Refusal::Unfinished));
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(ErrorKind::PermissionDenied.into())
            }
        }
        assert_eq!(check(&formula(K3), Broken, 1 << 20, &|| false), Err(Refusal::Storage));
    }

    #[test]
    fn numbers_may_be_as_large_as_they_can_be_written() {
        let last = (1_i64 << 62) - 1;
        let proof = format!("{} 1 0 1 5 4 0\n{last} 0 {} 2 6 3 0\n", last - 1, last - 1);
        assert_eq!(counts(run(K3, &binary(&proof))), Ok([2, 0, 0]));
        let proof = format!("7 1 0 1 5 4 0\n{} 0 7 2 6 3 0\n", i64::MAX);
        assert_eq!(counts(run(K3, proof.as_bytes())), Ok([2, 0, 0]));
        // Room for this variable would be 38 gigabytes. Nobody tries to get them.
        for proof in [format!("7 {} 0 0\n", i32::MAX), format!("7 -{} 0 0\n", i32::MAX)] {
            assert_eq!(run(K3, proof.as_bytes()), Err(Refusal::Memory));
            assert_eq!(run(K3, &binary(&proof)), Err(Refusal::Memory));
        }
    }

    #[test]
    fn a_proof_gets_the_memory_that_it_may_have_and_not_more() {
        let try_with = |text, proof: &str, memory| check(&formula(text), proof.as_bytes(), memory, &|| false);
        let run = |proof: &str, memory| try_with(K3, proof, memory);
        let tables = 7 + LITERAL * 8;
        let places = |clauses: u64, literals: u64| clauses * size_of::<Added>() as u64 + 4 * literals;
        let first = places(1_024, 1_024);
        assert!(run(RIGHT, tables + first).is_ok());
        assert_eq!(run(RIGHT, tables + first - 1), Err(Refusal::Memory));
        assert_eq!(run("", tables), Err(Refusal::Unfinished));
        assert_eq!(run("", tables - 1), Err(Refusal::Memory));
        // The last clause gets twice as many places as there are clauses, and the first ones are there until all have moved.
        let many = |last: u64| (7..=last).map(|id| format!("{id} 1 0 1 5 4 0\n")).collect::<String>();
        let more = places(2 * 1_025, 2 * 1_025);
        assert_eq!(run(&many(6 + 1_024), tables + first), Err(Refusal::Unfinished));
        assert_eq!(run(&many(6 + 1_025), tables + first + more), Err(Refusal::Unfinished));
        assert_eq!(run(&many(6 + 1_025), tables + first + more - 1), Err(Refusal::Memory));
        // What is removed makes room, and neither literals nor hints take any that a line repeats.
        let lines = (7..5_000).map(|id| format!("{id} 1 0 1 5 4 0\n{id} d {id} 0\n")).collect::<String>();
        assert_eq!(run(&lines, tables + 2 * first), Err(Refusal::Unfinished));
        let line = format!("7 {}0 {}5 4 0\n", "1 ".repeat(9_000), "1 ".repeat(9_000));
        assert_eq!(run(&line, tables + first), Err(Refusal::Unfinished));
        // The tables for a new variable are twice as long, and the old ones are there until those are complete.
        let new = 1 + LITERAL * (42 + 84);
        let row = "1 21 0 0\n";
        assert_eq!(try_with("p cnf 20 0\n", row, new - 1), Err(Refusal::Memory));
        assert_eq!(try_with("p cnf 20 0\n", row, 1 + LITERAL * 84 + first), Err(Refusal::Unfinished));
        assert_eq!(try_with("p cnf 20 0\n", row, 1 + LITERAL * 84 + first - 1), Err(Refusal::Memory));
        // No computer has so much. That is the same as if Lemma may not have it.
        assert_eq!(room::<u8>(1 << 46), Err(Refusal::Memory));
    }

    #[test]
    fn whoever_ends_the_check_does_not_wait_for_a_long_line() {
        let size = 50_000;
        let long: String = (2..=size).map(|variable| format!("{variable} ")).collect();
        let formula = formula(&format!("p cnf {size} 1\n1 {long}0\n"));
        // A few bytes name the long clause again and again.
        let proof = binary(&format!("2 {long}0 {}0\n", "1 ".repeat(40)));
        let asked = Cell::new(0);
        let run = |most| {
            asked.set(0);
            let is_over = || {
                asked.set(asked.get() + 1);
                asked.get() == most
            };
            check(&formula, &*proof, 1 << 30, &is_over)
        };
        assert_eq!(run(usize::MAX), Err(Refusal::Unfinished));
        let all = asked.get();
        assert!(all >= proof.len() / PIECE + 40 * size / STRETCH, "{all}");
        for most in 1..=all {
            assert_eq!((run(most), asked.get()), (Err(Refusal::Stopped), most));
        }
    }

    /// Always the same numbers, which look like chance.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, end: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as usize % end
        }

        fn is_one_in(&mut self, count: usize) -> bool {
            self.below(count) == 0
        }

        fn clause(&mut self, variables: usize, lengths: std::ops::Range<usize>) -> Vec<i64> {
            let length = lengths.start + self.below(lengths.len());
            let mut literal = || (1 + self.below(variables) as i64) * if self.is_one_in(2) { 1 } else { -1 };
            (0..length).map(|_| literal()).collect()
        }

        fn pick(&mut self, ids: &[u64]) -> i64 {
            ids[self.below(ids.len())] as i64
        }
    }

    /// Looks at every assignment.
    fn has_solution<'a>(clauses: impl Iterator<Item = &'a Vec<i64>> + Clone, variables: usize) -> bool {
        let is_true = |bits: usize, literal: i64| (bits >> (literal.unsigned_abs() - 1) & 1 == 1) == (literal > 0);
        (0..1 << variables).any(|bits| clauses.clone().all(|clause| clause.iter().any(|one| is_true(bits, *one))))
    }

    fn line(id: u64, literals: &[i64], hints: &[i64]) -> String {
        let words = [literals, &[0], hints, &[0]].concat();
        words.iter().fold(id.to_string(), |line, word| format!("{line} {word}")) + "\n"
    }

    /// This is all that the check promises. Whether the last line has the empty clause makes no difference to it.
    #[test]
    fn no_line_that_is_accepted_takes_the_last_solution_away() {
        let mut dice = Dice(1);
        let (mut follow, mut rat, mut refused) = (0, 0, 0);
        for _ in 0..1_500 {
            let variables = 2 + dice.below(3);
            let lists: Vec<_> = (0..2 + dice.below(8)).map(|_| dice.clause(variables, 1..4)).collect();
            let (formula, _) = Formula::from_lists(&lists, MOST).unwrap();
            let own = formula.clauses().map(|clause| clause.iter().map(|literal| i64::from(*literal)).collect());
            let mut there: BTreeMap<u64, Vec<i64>> = (1..).zip(own).collect();
            let is_solvable = has_solution(there.values(), variables + 1);
            let (mut proof, mut last) = (String::new(), formula.count() as u64);
            for _ in 0..6 {
                let ids: Vec<u64> = there.keys().copied().collect();
                if ids.is_empty() {
                    break;
                }
                if dice.is_one_in(4) {
                    let id = dice.pick(&ids);
                    proof += &format!("{last} d {id} 0\n");
                    there.remove(&(id as u64));
                    continue;
                }
                let literals = dice.clause(variables + 1, 0..4);
                let mut hints: Vec<_> = (0..dice.below(4)).map(|_| dice.pick(&ids)).collect();
                if let Some(first) = literals.first().filter(|_| dice.is_one_in(2)) {
                    hints.truncate(1);
                    for (id, _) in there.iter().filter(|(_, clause)| clause.contains(&-first)) {
                        // Now and then one is left out or comes twice.
                        for _ in 0..[1, 1, 1, 1, 1, 1, 0, 2][dice.below(8)] {
                            hints.push(-(*id as i64));
                            hints.extend((0..dice.below(3)).map(|_| dice.pick(&ids)));
                        }
                    }
                }
                let next = line(last + 1, &literals, &hints);
                let text = proof.clone() + &next;
                let bytes = if dice.is_one_in(2) { binary(&text) } else { text.clone().into_bytes() };
                let before = (follow, rat);
                match check(&formula, &*bytes, 1 << 20, &|| false) {
                    Err(Refusal::Step(_)) => {
                        refused += 1;
                        continue;
                    }
                    Err(Refusal::Unfinished) => assert!(!literals.is_empty()),
                    said => assert!(said.unwrap().added > 0),
                }
                let is_implied = !has_solution(
                    there.values().chain(&literals.iter().map(|literal| vec![-literal]).collect::<Vec<_>>()),
                    variables + 1,
                );
                *(if is_implied { &mut follow } else { &mut rat }) += 1;
                last += 1;
                proof = text;
                there.insert(last, literals);
                assert!(!is_solvable || has_solution(there.values(), variables + 1), "{lists:?}\n{proof}{before:?}");
            }
        }
        // Chance has found enough of each.
        assert!(follow > 500 && rat > 500 && refused > 500, "{follow} {rat} {refused}");
    }

    /// Tries both values of one variable after the other. Adds a clause for each case, and returns the number of one
    /// that the case makes false. If the formula has a solution, there is none for it, and the proof is wrong there.
    fn refute(clauses: &mut Vec<Vec<i64>>, proof: &mut String, case: &mut Vec<i64>, variables: usize) -> i64 {
        let is_false = |clause: &Vec<i64>| clause.iter().all(|literal| case.contains(&-literal));
        if let Some(before) = clauses.iter().position(is_false) {
            return before as i64 + 1;
        }
        if case.len() == variables {
            return 1;
        }
        let next = case.len() as i64 + 1;
        let hints = [next, -next].map(|literal| {
            case.push(literal);
            let id = refute(clauses, proof, case, variables);
            case.pop();
            id
        });
        clauses.push(case.iter().map(|literal| -literal).collect());
        *proof += &line(clauses.len() as u64, &clauses[clauses.len() - 1], &hints);
        clauses.len() as i64
    }

    #[test]
    fn no_proof_is_accepted_for_a_formula_with_a_solution() {
        let mut dice = Dice(2);
        let (mut right, mut lucky, mut solvable) = (0, 0, 0);
        for _ in 0..1_000 {
            let variables = 2 + dice.below(3);
            let lists: Vec<_> = (0..4 * variables).map(|_| dice.clause(variables, 1..4)).collect();
            let (formula, _) = Formula::from_lists(&lists, MOST).unwrap();
            let own = formula.clauses().map(|clause| clause.iter().map(|literal| i64::from(*literal)).collect());
            let (mut clauses, mut proof): (Vec<Vec<i64>>, _) = (own.collect(), String::new());
            let is_solvable = has_solution(clauses.iter(), variables);
            refute(&mut clauses, &mut proof, &mut Vec::new(), variables);
            let whole = [proof.clone().into_bytes(), binary(&proof)];
            for bytes in &whole {
                assert_eq!(check(&formula, &**bytes, 1 << 20, &|| false).is_ok(), !is_solvable, "{lists:?}\n{proof}");
            }
            right += u32::from(!is_solvable);
            // The same proof with something wrong in it, or for another formula.
            for _ in 0..4 {
                let (mut lists, mut bytes) = (lists.clone(), whole[dice.below(2)].clone());
                match (dice.below(5), dice.below(bytes.len().max(1))) {
                    (0, _) => {
                        let list = dice.below(lists.len());
                        lists[list][0] *= -1;
                    }
                    (_, at) if at == bytes.len() => {}
                    (1, at) => bytes[at] = dice.below(256) as u8,
                    (2, at) => bytes[at] ^= 1 << dice.below(8),
                    (3, at) => drop(bytes.remove(at)),
                    (_, at) => bytes.insert(at, bytes[at]),
                }
                let (formula, _) = Formula::from_lists(&lists, MOST).unwrap();
                let is_solvable = has_solution(lists.iter(), variables);
                let is_accepted = check(&formula, &*bytes, 1 << 20, &|| false).is_ok();
                assert!(!(is_solvable && is_accepted), "{lists:?}\n{}", bytes.escape_ascii());
                lucky += u32::from(is_accepted);
                solvable += u32::from(is_solvable);
            }
        }
        assert!(right > 100 && lucky > 100 && solvable > 100, "{right} {lucky} {solvable}");
    }
}
