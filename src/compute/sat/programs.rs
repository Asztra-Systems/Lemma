//! The solver CaDiCaL and the checker cake_lpr that this Lemma came with, and how each of them says what it has found. Both run in
//! the sandbox, and an exit code alone means nothing: cake_lpr ends with 0 also if it refuses a proof.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use lemma_exec::place::{Checked, read};
use lemma_exec::supervise::Exits;
use lemma_exec::{Limits, Status};

use super::super::Halt;
use super::super::cpp::relative;
use super::super::sandbox::{Errand, Install, Ran, carry, folders_of, hex, read_list};

pub const SOLVER: &str = "CaDiCaL 3.0.1";
pub const CHECKER: &str = "cake_lpr 2f20b14";

pub const FORMULA: &str = "formula.cnf";
pub const SOLUTION: &str = "solution.txt";
pub const PROOF: &str = "proof.lrat";

/// The folder that `exec/sat.ps1` has made, and the SHA-256 of the list of its files.
#[derive(Debug)]
pub struct Programs {
    pub folder: PathBuf,
    pub listing: [u8; 32],
}

/// The same, and nobody can exchange one of them for as long as this is there.
pub struct Opened {
    solver: Checked,
    checker: Checked,
    pub solver_hash: String,
    pub checker_hash: String,
}

const LIST: &str = "sat.txt";

impl Programs {
    pub fn are_there(&self) -> bool {
        self.folder.join(LIST).is_file()
    }

    /// Compares them with what this Lemma was built with. That takes some milliseconds, so it happens every time.
    pub fn open(&self) -> Result<Opened, &'static str> {
        let wrong = |error: io::Error| match (error.raw_os_error(), error.kind()) {
            // Somebody has it to himself. That says nothing about what is in it.
            (Some(32 | 33), _) => "solver_busy",
            (_, ErrorKind::NotFound) => "solver_missing",
            _ => "solver_modified",
        };
        let mut list = Checked::open(&self.folder.join(LIST), &self.listing).map_err(wrong)?;
        let files = read_list(&list.text().map_err(wrong)?).ok_or("solver_modified")?;
        let open = |name: &str| {
            let (hash, _) = files.get(name).ok_or("solver_modified")?;
            Ok((Checked::open(&self.folder.join(name), hash).map_err(wrong)?, hex(hash)))
        };
        let ((solver, solver_hash), (checker, checker_hash)) = (open("cadical.exe")?, open("cake_lpr.exe")?);
        Ok(Opened { solver, checker, solver_hash, checker_hash })
    }
}

/// How the solver is told what to do, but for the names of the formula and of the proof. A solution goes to a file, because it can
/// be longer than what anybody prints.
pub fn options(seed: u32) -> [String; 5] {
    ["-q".into(), "--lrat".into(), format!("--seed={seed}"), "-w".into(), SOLUTION.into()]
}

/// What a solver works on.
pub struct Task<'a> {
    pub id: &'a str,
    pub seed: u32,
    pub limits: Limits,
    /// How large all that it writes may get.
    pub bytes: u64,
}

impl Opened {
    /// Lets the solver look for a solution of the formula in `from`. It works in the empty folder `to` beside that.
    pub fn solve(&self, install: &Install, from: &Path, to: &Path, task: Task<'_>, halt: &Halt) -> io::Result<Ran> {
        let formula = way(to, &from.join(FORMULA))?;
        let words = options(task.seed).into_iter().chain([formula, PROOF.into()]).collect();
        let program = self.solver.path();
        let errand = Errand {
            id: task.id,
            program,
            words,
            readable: folders_of([program].into_iter()).into_iter().chain([from]).collect(),
            writable: vec![to],
            limits: task.limits,
        };
        carry(install, errand, halt, Exits { place: Some((to, task.bytes, 10)), stream: None })
    }

    /// Lets the checker look at a formula and a proof.
    pub fn check(
        &self,
        install: &Install,
        place: (&str, &Path),
        files: [&Path; 2],
        memory: Memory,
        wall_ms: u64,
        halt: &Halt,
    ) -> io::Result<Ran> {
        let ((id, work), [formula, proof]) = (place, files);
        let sizes = [format!("--CML_HEAP_SIZE={}", memory.heap), format!("--CML_STACK_SIZE={}", memory.stack)];
        let program = self.checker.path();
        let errand = Errand {
            id,
            program,
            words: sizes.into_iter().chain([way(work, formula)?, way(work, proof)?]).collect(),
            readable: folders_of([program, formula, proof].into_iter()),
            writable: vec![work],
            limits: memory.limits(wall_ms),
        };
        carry(install, errand, halt, Exits::default())
    }
}

/// The way to a file as both programs understand it: they were written for other systems, and one of them does not get along with
/// the slashes of those here. It also tells them nothing about where on this computer they are.
fn way(from: &Path, to: &Path) -> io::Result<String> {
    relative(from, to).map(|way| way.replace('/', "\\")).ok_or(ErrorKind::InvalidInput.into())
}

/// What the solver says. That is a claim and no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    Solution,
    NoSolution,
}

/// Its exit code and its file have to say the same, and nothing else may have been said.
pub fn claimed(ran: &Ran, work: &Path) -> Option<Claim> {
    let has_ended = ran.status == Status::Exited && ran.is_clean && ran.why.is_none();
    if !has_ended || !ran.stdout.is_empty() || !ran.stderr.is_empty() {
        return None;
    }
    let text = read(&work.join(SOLUTION), super::TEXT * 2).ok()?;
    match ran.code? {
        10 if text.starts_with(b"s SATISFIABLE\n") => Some(Claim::Solution),
        20 if text == b"s UNSATISFIABLE\n" => Some(Claim::NoSolution),
        _ => None,
    }
}

/// What the checker takes at its start and works with until its end, in MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    pub heap: u64,
    pub stack: u64,
}

impl Memory {
    const HEAP: u64 = 6_144;
    const STACK: u64 = 1_536;

    /// What was enough for everything that somebody has tried. A formula needs about 20 times its size, because all of it stays
    /// there, a proof with short lines 5 times, and a clause 64 bytes of the stack for each literal.
    pub fn new(formula: u64, proof: u64, longest: u64) -> Self {
        let heap = 64 + (20 * formula + 6 * proof).div_ceil(1 << 20);
        Self { heap: heap.min(2_048), stack: (16 + (80 * longest).div_ceil(1 << 20)).min(Self::STACK) }
    }

    /// The next try, if one of them was not enough. Nothing if there is no more.
    pub fn after(self, short: Short) -> Option<Self> {
        let more = match short {
            Short::Heap => Self { heap: (4 * self.heap).min(Self::HEAP), ..self },
            Short::Stack => Self { stack: (8 * self.stack).min(Self::STACK), ..self },
        };
        (more != self).then_some(more)
    }

    fn limits(self, wall_ms: u64) -> Limits {
        // It needs some megabytes besides these two.
        let memory = (self.heap + self.stack + 32) << 20;
        Limits { wall_ms, cpu_ms: wall_ms, memory, processes: 1, output: 64 << 10, disk: 1 << 20, files: 10 }
    }
}

/// What the checker had too little of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Short {
    Heap,
    Stack,
}

/// What the checker says about a proof.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    Verified,
    Refused,
    Short(Short),
    /// This computer does not have as much memory as it was told to take.
    NoMemory,
    /// Something that it does not say about a proof.
    Odd,
}

/// Only exactly these words with exactly these codes count.
pub fn heard(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Heard {
    let says = |text: &[u8]| stdout.is_empty() && stderr.starts_with(text);
    match code {
        Some(0) if stdout == b"s VERIFIED UNSAT\n" && stderr.is_empty() => Heard::Verified,
        Some(0) if says(b"c Checking failed at line: ") || says(b"c empty clause not derived ") => Heard::Refused,
        Some(1) if says(b"CakeML heap space exhausted.") => Heard::Short(Short::Heap),
        Some(2) if says(b"CakeML stack space exhausted.") => Heard::Short(Short::Stack),
        Some(3) if says(b"CakeML: cannot allocate ") => Heard::NoMemory,
        _ => Heard::Odd,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::super::ended::tests::ran;
    use super::*;

    #[test]
    fn the_checker_counts_only_with_its_exact_words() {
        const GOOD: &[u8] = b"s VERIFIED UNSAT\n";
        let refused = b"c Checking failed at line: 3. Reason: clause not empty or singleton after reduction\n";
        assert_eq!(heard(Some(0), GOOD, b""), Heard::Verified);
        assert_eq!(heard(Some(0), b"", refused), Heard::Refused);
        assert_eq!(heard(Some(0), b"", b"c empty clause not derived at end of proof\n"), Heard::Refused);
        assert_eq!(heard(Some(1), b"", b"CakeML heap space exhausted.\n"), Heard::Short(Short::Heap));
        assert_eq!(heard(Some(2), b"", b"CakeML stack space exhausted.\n"), Heard::Short(Short::Stack));
        let text = b"CakeML: cannot allocate the heap and stack: Not enough space.\n";
        assert_eq!(heard(Some(3), b"", text), Heard::NoMemory);
        for (code, stdout, stderr) in [
            (None, GOOD, &b""[..]),
            (Some(20), GOOD, b""),
            (Some(0), b"", b""),
            (Some(0), b"s VERIFIED UNSAT", b""),
            (Some(0), b"s VERIFIED UNSAT\r\n", b""),
            (Some(0), b"c s VERIFIED UNSAT\n", b""),
            (Some(0), b"s VERIFIED UNSAT\n\n", b""),
            (Some(0), GOOD, refused),
            (Some(0), b"x", refused),
            (Some(1), b"", refused),
            (Some(0), b"", b"c DIMACS parse failed at line: 2. Reason: failed to parse line\n"),
            (Some(0), b"", b"c Input file: f.cnf no such file or directory\n"),
        ] {
            assert_eq!(heard(code, stdout, stderr), Heard::Odd, "{code:?} {}", stdout.escape_ascii());
        }
    }

    /// Its exit code, its file and its silence have to say the same.
    #[test]
    fn the_solver_claims_something_only_if_everything_says_so() {
        let place = std::env::temp_dir().join(format!("lemma-claimed-{}", std::process::id()));
        fs::create_dir(&place).unwrap();
        let (some, none) = ("s SATISFIABLE\nv 1 0\n", "s UNSATISFIABLE\n");
        let silent = |code| Ran { stdout: Vec::new(), ..ran(Status::Exited, Some(code), None) };
        let says = |ran: Ran, text: &str| {
            fs::write(place.join(SOLUTION), text).unwrap();
            claimed(&ran, &place)
        };
        assert_eq!(says(silent(10), some), Some(Claim::Solution));
        assert_eq!(says(silent(20), none), Some(Claim::NoSolution));
        for (code, text) in [
            (20, ""),
            (20, some),
            (20, "s UNSATISFIABLE"),
            (20, "s UNSATISFIABLE\nv 1 0\n"),
            (10, ""),
            (10, none),
            (10, "v 1 0\n"),
            (0, none),
            (0, some),
        ] {
            assert_eq!(says(silent(code), text), None, "{code} {text:?}");
        }
        for (code, text) in [(10, some), (20, none)] {
            let good = || silent(code);
            assert_eq!(says(Ran { stdout: b"c".to_vec(), ..good() }, text), None);
            assert_eq!(says(Ran { stderr: b"c".to_vec(), ..good() }, text), None);
            assert_eq!(says(Ran { is_clean: false, ..good() }, text), None);
            assert_eq!(says(Ran { why: Some("cleanup_forced"), ..good() }, text), None);
            assert_eq!(says(Ran { status: Status::WallLimit, ..good() }, text), None);
        }
        fs::remove_file(place.join(SOLUTION)).unwrap();
        assert_eq!(claimed(&silent(20), &place), None);
        fs::remove_dir(&place).unwrap();
    }

    #[test]
    fn the_checker_gets_more_memory_once_and_never_more_than_a_plan_may_have() {
        let small = Memory::new(52, 28, 2);
        assert_eq!(small, Memory { heap: 65, stack: 17 });
        // These were measured: a formula of 124 MB needed 2,048 MiB, a proof of 108 MB with short lines 512.
        assert_eq!(Memory::new(124_000_000, 1_000, 3).heap, 2_048);
        assert!(Memory::new(1_000, 108_000_000, 3).heap > 512);
        assert!(Memory::new(1_000, 1_000, 1_047_700).stack > 64);
        assert_eq!(small.after(Short::Heap), Some(Memory { heap: 260, stack: 17 }));
        assert_eq!(small.after(Short::Stack), Some(Memory { heap: 65, stack: 136 }));
        let most = Memory::new(u64::from(u32::MAX), 1 << 32, 1 << 24);
        let last = most.after(Short::Heap).unwrap().after(Short::Stack).unwrap_or(most);
        assert!(last.limits(1).memory <= 8 << 30, "{last:?}");
        assert_eq!(Memory { heap: Memory::HEAP, stack: Memory::STACK }.after(Short::Heap), None);
        assert!(Memory { heap: Memory::HEAP, stack: Memory::STACK }.limits(1).memory <= 8 << 30);
    }
}
