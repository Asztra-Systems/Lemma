//! A formula for a SAT solver: clauses, each of which needs one true literal. It comes from a DIMACS file or from lists
//! of numbers, and from here on there is one text for it, which Lemma writes. So the solver, each checker and whoever
//! repeats this later read the same bytes. Nothing else from the file reaches them: CaDiCaL takes options from
//! comments.
//!
//! What programs read in different ways is refused. An answer about a formula that is nearly the right one helps
//! nobody.

use std::fmt::{self, Display, Formatter};
use std::io::{self, BufReader, BufWriter, Read, Write};

/// How large a formula may be.
#[derive(Clone, Copy, Debug)]
pub struct Most {
    pub variables: u32,
    /// Of all literals, and one more for the end of each clause.
    pub numbers: u32,
}

/// Why there is no formula.
#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    /// Nobody could read the file to its end.
    Storage,
    /// What is wrong and where, in words for a person.
    Form(String),
}

impl Display for Fault {
    fn fmt(&self, to: &mut Formatter<'_>) -> fmt::Result {
        to.write_str(match self {
            Self::Storage => "The formula could not be read.",
            Self::Form(what) => what,
        })
    }
}

/// What the one form of a formula leaves out. None of it changes which assignments satisfy it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Literals that their clause had already. Those of dropped clauses do not count.
    pub literals: u64,
    /// Clauses with a variable and its opposite, which are always true.
    pub clauses: u64,
}

impl Dropped {
    /// For whoever knows the formula as it was before. Nothing if that is the same.
    pub fn words(&self) -> Option<String> {
        let all = [(self.literals, "repeated literal"), (self.clauses, "always true clause")];
        let some: Vec<_> = all
            .iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, what)| format!("{count} {what}{}", if *count == 1 { "" } else { "s" }))
            .collect();
        (!some.is_empty()).then(|| some.join(" and "))
    }
}

/// No clause has a literal twice or together with its opposite. A clause without literals stays: nothing satisfies it.
#[derive(Debug, PartialEq, Eq)]
pub struct Formula {
    variables: u32,
    /// The literals of all clauses, one clause after the other.
    literals: Vec<i32>,
    /// Where each clause ends in there, after a 0.
    ends: Vec<u32>,
}

/// Where a table with two places for each variable has this literal.
#[inline]
pub fn index(literal: i32) -> usize {
    2 * literal.unsigned_abs() as usize + usize::from(literal < 0)
}

/// How long such a table is.
pub fn places(variables: u32) -> usize {
    2 * (variables as usize + 1)
}

/// A whole number, for which there is one way to write it: no plus, no zero in front, and no minus for zero.
pub fn number(word: &[u8]) -> Option<i64> {
    let digits = word.strip_prefix(b"-").unwrap_or(word);
    let is_plain = digits.iter().all(u8::is_ascii_digit) && (*digits.first()? != b'0' || word == b"0");
    std::str::from_utf8(word).ok().filter(|_| is_plain)?.parse().ok()
}

const HEADER: &str =
    "`p cnf`, the number of variables and the number of clauses have to be here, in a line of their own";
/// The lines after the last clause in the files of SATLIB. This 0 ends no clause.
const TAIL: [&[u8]; 2] = [b"%", b"0"];

impl Formula {
    /// Reads a DIMACS file that anybody may have written.
    pub fn read(from: impl Read, most: Most) -> Result<(Self, Dropped), Fault> {
        let mut text = Text { from: BufReader::new(from).bytes(), word: Vec::new(), line: 0, is_line_over: true };
        let is_header = text.next()? == Some(true) && text.word == b"p" && text.next()? == Some(false);
        if !is_header || text.word != b"cnf" {
            return Err(text.wrong(HEADER));
        }
        let mut size = [0; 2];
        for value in &mut size {
            let is_here = text.next()? == Some(false);
            let word = number(&text.word).filter(|_| is_here).and_then(|number| u64::try_from(number).ok());
            *value = word.ok_or_else(|| text.wrong(HEADER))?;
        }
        let [variables, clauses] = size;
        let mut draft = Draft::new(variables, most).map_err(|what| text.wrong(what))?;
        let mut next = text.next()?;
        if next == Some(false) {
            return Err(text.wrong(HEADER));
        }
        let mut tail = TAIL.iter();
        while let Some(is_first) = next {
            let word = &*text.word;
            if word == b"p" && is_first {
                return Err(text.wrong("this is a second header"));
            } else if draft.clauses() < clauses {
                let number = number(word)
                    .ok_or_else(|| text.wrong(format!("{:?} is no number", String::from_utf8_lossy(word))))?;
                draft.take(number).map_err(|what| text.wrong(what))?;
            } else if !is_first || tail.next() != Some(&word) {
                return Err(
                    text.wrong(format!("there is more after the clauses that the header announces ({clauses})"))
                );
            }
            next = text.next()?;
        }
        if draft.is_open() {
            return Err(text.wrong("the last clause has no 0 at its end"));
        }
        if draft.clauses() < clauses {
            let there = draft.clauses();
            return Err(text.wrong(format!("the header announces more clauses ({clauses}) than there are ({there})")));
        }
        Ok((draft.formula, draft.dropped))
    }

    /// Takes a list for each clause. The largest variable in them is the last one.
    pub fn from_lists(lists: &[Vec<i64>], most: Most) -> Result<(Self, Dropped), Fault> {
        let last = lists.iter().flatten().map(|number| number.unsigned_abs()).max().unwrap_or(0);
        let mut draft = Draft::new(last, most).map_err(|what| Fault::Form(format!("In the clauses, {what}.")))?;
        for (at, list) in lists.iter().enumerate() {
            let wrong = |what: String| Fault::Form(format!("In clause {}, {what}.", at + 1));
            if list.contains(&0) {
                return Err(wrong("there is a 0, which is no literal".into()));
            }
            list.iter().chain([&0]).try_for_each(|&number| draft.take(number)).map_err(wrong)?;
        }
        Ok((draft.formula, draft.dropped))
    }

    /// Writes the one text of this formula: the header and then a line for each clause, with one space between two
    /// numbers.
    pub fn write(&self, to: impl Write) -> io::Result<()> {
        let mut to = BufWriter::new(to);
        writeln!(to, "p cnf {} {}", self.variables, self.count())?;
        for clause in self.clauses() {
            for literal in clause {
                write!(to, "{literal} ")?;
            }
            to.write_all(b"0\n")?;
        }
        to.flush()
    }

    pub fn variables(&self) -> u32 {
        self.variables
    }

    /// How many clauses it has.
    pub fn count(&self) -> usize {
        self.ends.len() - 1
    }

    /// The clause with this number. The first one has the number 1, as in a proof.
    pub fn clause(&self, number: usize) -> &[i32] {
        &self.literals[self.ends[number - 1] as usize..self.ends[number] as usize]
    }

    pub fn clauses(&self) -> impl Iterator<Item = &[i32]> {
        (1..=self.count()).map(|number| self.clause(number))
    }

    fn literal(&self, number: i64) -> Option<i32> {
        i32::try_from(number).ok().filter(|literal| (1..=self.variables).contains(&literal.unsigned_abs()))
    }
}

/// A formula whose numbers are still coming.
struct Draft {
    formula: Formula,
    dropped: Dropped,
    most: Most,
    /// How many numbers there were.
    numbers: u32,
    /// For each literal whether the clause that has not ended yet has it.
    has: Vec<bool>,
    /// How many literals this clause had already.
    repeated: u64,
}

impl Draft {
    fn new(variables: u64, most: Most) -> Result<Self, String> {
        let most = Most { variables: most.variables.min(i32::MAX as u32), ..most };
        let variables = u32::try_from(variables).ok().filter(|variables| *variables <= most.variables);
        let variables = variables.ok_or_else(|| format!("there are more than {} variables", most.variables))?;
        let formula = Formula { variables, literals: Vec::new(), ends: vec![0] };
        let has = vec![false; places(variables)];
        Ok(Self { formula, dropped: Dropped::default(), most, numbers: 0, has, repeated: 0 })
    }

    /// How many clauses have ended.
    fn clauses(&self) -> u64 {
        self.formula.count() as u64 + self.dropped.clauses
    }

    /// Where the clause begins that has not ended yet.
    fn start(&self) -> usize {
        self.formula.ends[self.formula.count()] as usize
    }

    fn is_open(&self) -> bool {
        self.start() < self.formula.literals.len()
    }

    /// Takes the next number, which is a literal or the 0 that ends a clause.
    fn take(&mut self, number: i64) -> Result<(), String> {
        if self.numbers == self.most.numbers {
            return Err(format!("there are more than {} numbers", self.most.numbers));
        }
        self.numbers += 1;
        if number != 0 {
            let literal = self.formula.literal(number);
            let last = self.formula.variables;
            let literal = literal.ok_or_else(|| format!("{number} is no literal, the last variable is {last}"))?;
            match std::mem::replace(&mut self.has[index(literal)], true) {
                true => self.repeated += 1,
                false => self.formula.literals.push(literal),
            }
            return Ok(());
        }
        let start = self.start();
        let clause = &self.formula.literals[start..];
        let is_always_true = clause.iter().any(|&literal| self.has[index(-literal)]);
        clause.iter().for_each(|&literal| self.has[index(literal)] = false);
        let repeated = std::mem::take(&mut self.repeated);
        if is_always_true {
            self.formula.literals.truncate(start);
            self.dropped.clauses += 1;
        } else {
            self.formula.ends.push(self.formula.literals.len() as u32);
            self.dropped.literals += repeated;
        }
        Ok(())
    }
}

/// The words of a file without its comments. It holds one word at a time, so nobody can fill the memory with a long
/// line.
struct Text<R> {
    from: io::Bytes<BufReader<R>>,
    word: Vec<u8>,
    /// The number of the line with the last byte.
    line: u64,
    is_line_over: bool,
}

impl<R: Read> Text<R> {
    fn wrong(&self, what: impl Display) -> Fault {
        Fault::Form(format!("In line {}, {what}.", self.line.max(1)))
    }

    /// The next byte. The end of a line is one byte, also in a file from Windows.
    fn byte(&mut self) -> Result<Option<u8>, Fault> {
        let mut read = || self.from.next().transpose().map_err(|_| Fault::Storage);
        let first = read()?;
        let byte = if first == Some(b'\r') { read()?.filter(|next| *next == b'\n').or(first) } else { first };
        self.line += u64::from(self.is_line_over && byte.is_some());
        self.is_line_over = byte == Some(b'\n');
        match byte {
            // Some programs take the one with the number 26 for the end of the file.
            Some(byte) if byte.is_ascii_control() && !b"\n\t".contains(&byte) => {
                Err(self.wrong(format!("there is a control character ({byte})")))
            }
            byte => Ok(byte),
        }
    }

    /// Finds the next word and says whether it is the first one of its line. Nothing at the end of the file.
    fn next(&mut self) -> Result<Option<bool>, Fault> {
        self.word.clear();
        let mut is_first = self.is_line_over;
        loop {
            match self.byte()? {
                None | Some(b' ' | b'\t' | b'\n') if !self.word.is_empty() => return Ok(Some(is_first)),
                None => return Ok(None),
                Some(b' ' | b'\t') => {}
                Some(b'\n') => is_first = true,
                Some(b'c') if is_first && self.word.is_empty() => while !matches!(self.byte()?, None | Some(b'\n')) {},
                // No number that anybody takes is as long.
                Some(_) if self.word.len() == 20 => return Err(self.wrong("a word is too long for a number")),
                Some(byte) => self.word.push(byte),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: Most = Most { variables: 100, numbers: 100 };

    fn read(text: &str) -> Result<(Formula, Dropped), Fault> {
        Formula::read(text.as_bytes(), MOST)
    }

    fn text(formula: &Formula) -> String {
        let mut bytes = Vec::new();
        formula.write(&mut bytes).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_formula_has_one_text_however_somebody_has_written_it() {
        let plain = "p cnf 9 3\n1 -2 0\n0\n9 0\n";
        for (written, dropped) in [
            (plain, (0, 0)),
            ("c --no-lrat\nc\n\n  c caf\u{e9}\np\tcnf  9 3 \n 1\n-2 0 0\nc 5 0\n\t9\nc in a clause\n0", (0, 0)),
            ("p cnf 9 3\r\n1 -2 0\r\n0\r\n9 0\r\n", (0, 0)),
            ("p cnf 9 3\n1 -2 0\n0\n9 0\n%\n0\n\n", (0, 0)),
            ("p cnf 9 3\n1 -2 1 1 -2 0\n0\n9 9 0\n", (4, 0)),
            ("p cnf 9 5\n3 3 -3 0\n1 -2 0\n0\n9 0\n-4 5 4 0\n", (0, 2)),
        ] {
            let (formula, (literals, clauses)) = (read(written).unwrap(), dropped);
            assert_eq!(text(&formula.0), plain, "{written}");
            assert_eq!(formula.1, Dropped { literals, clauses }, "{written}");
            assert_eq!(read(plain).unwrap(), (formula.0, Dropped::default()));
        }
        let (formula, _) = read(plain).unwrap();
        assert_eq!((formula.variables(), formula.count(), formula.clause(1)), (9, 3, &[1, -2][..]));
        assert_eq!(formula.clauses().collect::<Vec<_>>(), [&[1, -2][..], &[], &[9]]);
        assert_eq!(text(&read("p cnf 0 0\n").unwrap().0), "p cnf 0 0\n");
    }

    #[test]
    fn what_is_no_plain_formula_is_refused_with_its_line() {
        let header = HEADER;
        for (written, line, why) in [
            ("", 1, header),
            ("c nothing\n\n", 2, header),
            ("1 2 0\n", 1, header),
            ("c\np inccnf\n1 0\na 1 0\n", 2, header),
            ("p wcnf 1 1 1\n1 1 0\n", 1, header),
            ("p cnf 1\n1\n1 0\n", 2, header),
            ("p cnf 1 1 1 0\n", 1, header),
            ("p cnf -1 1\n", 1, header),
            ("p cnf 1 +1\n", 1, header),
            ("p cnf 101 1\n", 1, "there are more than 100 variables"),
            ("p cnf 3 1\n1 4 0\n", 2, "4 is no literal, the last variable is 3"),
            ("p cnf 3 1\n1 -4294967297 0\n", 2, "-4294967297 is no literal, the last variable is 3"),
            ("p cnf 3 1\n1\n\nx 0\n", 4, "\"x\" is no number"),
            ("p cnf 3 1\n1 -0\n", 2, "\"-0\" is no number"),
            ("p cnf 3 1\n01 0\n", 2, "\"01\" is no number"),
            ("p cnf 3 1\n1 99999999999999999999 0\n", 2, "\"99999999999999999999\" is no number"),
            ("p cnf 3 1\n1 100000000000000000000 0\n", 2, "a word is too long for a number"),
            ("p cnf 3 1\n1 c 0\n", 2, "\"c\" is no number"),
            ("p cnf 3 2\n1 0\np cnf 3 2\n2 0\n", 3, "this is a second header"),
            ("p cnf 3 1\n1 0\n2 0\n", 3, "there is more after the clauses that the header announces (1)"),
            ("p cnf 3 1\n1 0 %\n0\n", 2, "there is more after the clauses that the header announces (1)"),
            ("p cnf 3 1\n1 0\n%\n0\n0\n", 5, "there is more after the clauses that the header announces (1)"),
            ("p cnf 3 1\n1 0\n%\n2\n", 4, "there is more after the clauses that the header announces (1)"),
            ("p cnf 3 2\n1 0\n%\n0\n", 3, "\"%\" is no number"),
            ("p cnf 3 3\n1 0\n2 0\n", 3, "the header announces more clauses (3) than there are (2)"),
            ("p cnf 3 1\n1 2\n", 2, "the last clause has no 0 at its end"),
            ("p cnf 3 1\n1 0\n\u{1a}", 3, "there is a control character (26)"),
            ("c \u{1a}\np cnf 3 0\n", 1, "there is a control character (26)"),
            ("p cnf 3 1\r1 0\n", 1, "there is a control character (13)"),
            ("p cnf 3 1\n1\0 0\n", 2, "there is a control character (0)"),
        ] {
            assert_eq!(read(written), Err(Fault::Form(format!("In line {line}, {why}."))), "{written:?}");
        }
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::PermissionDenied.into())
            }
        }
        assert_eq!(Formula::read(Broken, MOST), Err(Fault::Storage));
        assert_eq!(Formula::read(&b"p cnf 1 1\n1 \xff 0\n"[..], MOST).unwrap_err().to_string().lines().count(), 1);
    }

    #[test]
    fn a_formula_is_as_large_as_allowed_and_not_larger() {
        let most = |variables, numbers| Most { variables, numbers };
        let written = "p cnf 5 3\n1 -1 5 0\n0\n2 2 0\n";
        assert!(Formula::read(written.as_bytes(), most(5, 8)).is_ok());
        let refusal = |most| Formula::read(written.as_bytes(), most).unwrap_err().to_string();
        assert_eq!(refusal(most(5, 7)), "In line 4, there are more than 7 numbers.");
        assert_eq!(refusal(most(4, 8)), "In line 1, there are more than 4 variables.");
        // A literal and its opposite have to be numbers of 32 bits.
        let largest = most(u32::MAX, 0);
        assert_eq!(Draft::new(1 << 31, largest).err().unwrap(), "there are more than 2147483647 variables");
        let lists = [vec![1, -1, 5], vec![], vec![2, 2]];
        assert!(Formula::from_lists(&lists, most(5, 8)).is_ok());
        let refusal = |most| Formula::from_lists(&lists, most).unwrap_err().to_string();
        assert_eq!(refusal(most(5, 7)), "In clause 3, there are more than 7 numbers.");
        assert_eq!(refusal(most(4, 8)), "In the clauses, there are more than 4 variables.");
    }

    #[test]
    fn lists_of_numbers_are_a_formula_as_well() {
        let lists = [vec![1, 2, 1], vec![-7, 7], vec![], vec![-2]];
        let (formula, dropped) = Formula::from_lists(&lists, MOST).unwrap();
        assert_eq!((&*text(&formula), dropped), ("p cnf 7 3\n1 2 0\n0\n-2 0\n", Dropped { literals: 1, clauses: 1 }));
        assert_eq!(text(&Formula::from_lists(&[], MOST).unwrap().0), "p cnf 0 0\n");
        let why = |lists: &[Vec<i64>]| Formula::from_lists(lists, MOST).unwrap_err().to_string();
        assert_eq!(why(&[vec![1], vec![1, 0]]), "In clause 2, there is a 0, which is no literal.");
        assert_eq!(why(&[vec![i64::MIN]]), "In the clauses, there are more than 100 variables.");
    }
}
