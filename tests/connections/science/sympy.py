"""What SymPy says is exact, so it is compared as such, or put to a test that does not use it."""
from fractions import Fraction
from math import comb

import sympy as sp
from sympy import Rational, cos, exp, oo, pi, sin, sqrt, symbols

checks = 0
x, y, z = symbols("x y z")


def check(name, is_so):
    global checks
    assert is_so is True or is_so == True, name  # noqa: E712
    checks += 1


# Integers and fractions.
check("factorization", sp.factorint(2**67 - 1) == {193707721: 1, 761838257287: 1})
check("prime", sp.isprime(2**127 - 1) and not sp.isprime(2**128 + 1))
harmonic = sum((Fraction(1, k) for k in range(1, 41)), Fraction(0))
check("harmonic", sp.harmonic(40) == Rational(harmonic.numerator, harmonic.denominator))
check("no rounding", Rational(1, 10) + Rational(2, 10) == Rational(3, 10) and 0.1 + 0.2 != 0.3)
check("root", sqrt(8) == 2 * sqrt(2) and sp.nsimplify(sqrt(2)) ** 2 == 2)

# Polynomials.
parts = sp.factor_list(x**12 - 1)[1]
check("cyclotomic", len(parts) == 6 and sorted(sp.degree(part, x) for part, _ in parts) == [1, 1, 2, 2, 2, 4])
check("product", sp.expand(sp.prod(part for part, _ in parts)) == x**12 - 1)
check("irreducible", sp.Poly(x**4 + 1, x).is_irreducible)
check("over the reals", sp.factor(x**4 + 1, extension=sqrt(2)) == (x**2 - sqrt(2) * x + 1) * (x**2 + sqrt(2) * x + 1))
check("over GF(2)", sp.factor(x**4 + 1, modulus=2) == (x + 1) ** 4)
check("binomials", sp.Poly((1 + x) ** 30, x).all_coeffs() == [comb(30, k) for k in range(31)])

# Calculus. An integral is right if its derivative is what it came from, whatever it looks like, unless
# it is only the question again.
for function in (x**3 * exp(-x), sin(x) ** 4, 1 / (1 + x**4), sp.log(x) ** 2):
    found = sp.integrate(function, x)
    check(f"integral of {function}", not found.has(sp.Integral) and sp.simplify(sp.diff(found, x) - function) == 0)
check("definite", sp.integrate(exp(-(x**2)), (x, -oo, oo)) == sqrt(pi))
check("derivative", sp.diff(sin(x * y) * exp(x), x, y).equals(exp(x) * (cos(x * y) * (1 + x) - x * y * sin(x * y))))
check("limit", sp.limit((1 - cos(x)) / x**2, x, 0) == Rational(1, 2))
check("series", sp.series(sp.tan(x), x, 0, 8).removeO() == x + x**3 / 3 + 2 * x**5 / 15 + 17 * x**7 / 315)

# Matrices. A matrix is a root of its characteristic polynomial.
matrix = sp.Matrix([[2, 0, 1], [1, 3, -1], [0, 5, 4]])
polynomial = matrix.charpoly(x)
check("trace and determinant", polynomial.all_coeffs()[1] == -9 and polynomial.all_coeffs()[3] == -matrix.det())
value = sp.zeros(3)
for coefficient in polynomial.all_coeffs():
    value = value * matrix + coefficient * sp.eye(3)
check("Cayley and Hamilton", value == sp.zeros(3))
check("exact inverse", sp.Matrix(5, 5, lambda i, j: Rational(1, i + j + 1)).inv()[0, 0] == 25)

# Gröbner bases: the meet of a circle and a hyperbola, and the graph with three colors.
basis = sp.groebner([x**2 + y**2 - 4, x * y - 1], x, y, order="lex")
check("elimination", basis.exprs[-1] == y**4 - 4 * y**2 + 1 and basis.contains(x**4 - 4 * x**2 + 1))


def colorings(edges, names):
    """Whether three colors are enough: the cube roots of one, a different one at both ends of each edge."""
    rules = [v**3 - 1 for v in names] + [a**2 + a * b + b**2 for a, b in edges]
    return sp.groebner(rules, *names, order="grevlex").exprs != [1]


a, b, c, d = names = symbols("a:d")
whole = [(p, q) for i, p in enumerate(names) for q in names[i + 1 :]]
check("four of four", colorings(whole, names) is False)
check("one edge less", colorings(whole[1:], names) is True)
check("nothing in common", sp.groebner([x * y - 1, x], x, y).exprs == [1])
print("checks", checks)
