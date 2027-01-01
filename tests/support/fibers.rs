//! Checks what somebody says about the fibers of ℚ[x,y]/(y − x², y − t) at t = 0 and t = 1. This belongs to the tests
//! alone: Lemma knows nothing about it, and whatever it says rests on exact arithmetic with integers.

use lemma::engine::{Checked, Checker, Tool};
use serde::Deserialize;

pub const FIBERS: &str = "Compare the fibers at t = 0 and t = 1 of ℚ[x,y]/(y − x², y − t).";
pub const TOOL: &str = "check_fibers";
pub const PROOF: &str = "fibers-of-x2-minus-t(0,1)";

/// Polynomials in x, with the constant coefficient first.
type Poly = Vec<i128>;

/// A whole argument. Whoever only counts points has nothing to fill in here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Argument {
    /// Where y goes if the ring is mapped to ℚ[x]/(x² − t). It has to be the same for every t.
    y: Poly,
    /// An element of the fiber at 0.
    nilpotent: Poly,
    /// Two factors of x² − 1.
    factors: [Poly; 2],
    /// What these have to be multiplied with so that the sum of both is `unit`. Then the factors are coprime, and the
    /// fiber at 1 is the product of two fields.
    cofactors: [Poly; 2],
    unit: i128,
}

fn times(a: &[i128], b: &[i128]) -> Poly {
    let mut product = vec![0; (a.len() + b.len()).max(1) - 1];
    for (i, a) in a.iter().enumerate() {
        for (j, b) in b.iter().enumerate() {
            product[i + j] += a * b;
        }
    }
    trimmed(product)
}

fn plus(a: &[i128], b: &[i128]) -> Poly {
    let at = |poly: &[i128], power: usize| poly.get(power).copied().unwrap_or_default();
    trimmed((0..a.len().max(b.len())).map(|power| at(a, power) + at(b, power)).collect())
}

fn trimmed(mut poly: Poly) -> Poly {
    while poly.last() == Some(&0) {
        poly.pop();
    }
    poly
}

/// What is left of it in ℚ[x]/(x² − t).
fn reduced(poly: &[i128], t: i128) -> Poly {
    let mut poly = poly.to_vec();
    while poly.len() > 2 {
        let last = poly.pop().unwrap();
        let power = poly.len() - 2;
        poly[power] += last * t;
    }
    trimmed(poly)
}

/// What is wrong with an argument.
fn flaw(argument: &Argument) -> Option<&'static str> {
    let [f, g] = &argument.factors;
    let [u, v] = &argument.cofactors;
    let all = [&argument.y, &argument.nilpotent, f, g, u, v];
    let is_small = |poly: &&Poly| poly.len() <= 8 && poly.iter().all(|number| number.unsigned_abs() <= 1_000_000);
    if !all.iter().all(is_small) {
        return Some("a polynomial is too large to be checked");
    }
    // y is x² + c(x)(x² − t) for every t, so more of them than its degree leave nothing but x² itself.
    for t in 0..=8 {
        // Both relations have to become zero: y − x² and y − t.
        if [vec![0, 0, -1], vec![-t]].iter().any(|relation| !reduced(&plus(&argument.y, relation), t).is_empty()) {
            return Some("y does not go to x², so the ring is not reduced to ℚ[x]/(x² − t)");
        }
    }
    let element = reduced(&argument.nilpotent, 0);
    if element.is_empty() {
        return Some("the element of the fiber at 0 is zero");
    }
    if !reduced(&times(&element, &element), 0).is_empty() {
        return Some("the square of the element of the fiber at 0 is not zero");
    }
    let (f, g) = (&trimmed(f.clone()), &trimmed(g.clone()));
    if f.len() < 2 || g.len() < 2 || times(f, g) != [-1, 0, 1] {
        return Some("the factors do not make up x² − 1");
    }
    if argument.unit == 0 || plus(&times(u, f), &times(v, g)) != [argument.unit] {
        return Some("nothing shows that the factors of x² − 1 are coprime");
    }
    None
}

pub struct Fibers;

impl Checker for Fibers {
    fn tool(&self) -> Tool {
        Tool {
            name: TOOL,
            about: "Check an argument about the fibers of Q[x,y]/(y - x^2, y - t) at t = 0 and t = 1.",
            schema: r#"{"type":"object","properties":{"y":{"type":"array","items":{"type":"integer"}},"nilpotent":{"type":"array","items":{"type":"integer"}},"factors":{"type":"array","items":{"type":"array","items":{"type":"integer"}}},"cofactors":{"type":"array","items":{"type":"array","items":{"type":"integer"}}},"unit":{"type":"integer"}},"required":["y","nilpotent","factors","cofactors","unit"],"additionalProperties":false}"#,
        }
    }

    fn check(&self, arguments: &str) -> Checked {
        let (flaw, failed) = match serde_json::from_str(arguments) {
            Ok(argument) => (flaw(&argument), false),
            Err(_) => (Some("this is no argument about the rings"), true),
        };
        let summary = flaw.unwrap_or("both fibers are as claimed").to_owned();
        let evidence = flaw.is_none().then(|| PROOF.to_owned());
        let output = serde_json::json!({"accepted": flaw.is_none(), "says": summary, "evidence": evidence}).to_string();
        Checked { accepted: flaw.is_none(), evidence, summary, output, failed, is_known: false }
    }
}
