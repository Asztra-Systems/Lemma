"""What mpmath says is compared with sums and products of Python's own integers, with more digits than it was asked for."""
from fractions import Fraction
from math import factorial

from mpmath import mp, mpf, quad

checks = 0


def check(name, is_so):
    global checks
    assert is_so, name
    checks += 1


def digits(value, count):
    """The first digits after the point of a fraction, without rounding."""
    return value.numerator * 10**count // value.denominator


def arctan(k, count):
    """arctan(1/k), with the error of the first term that is left out."""
    return sum(Fraction((-1) ** n, (2 * n + 1) * k ** (2 * n + 1)) for n in range(count))


mp.dps = 120
machin = 16 * arctan(5, 90) - 4 * arctan(239, 30)
check("pi", int(mp.floor(mp.pi * mpf(10) ** 110)) == digits(machin, 110))
check("e", int(mp.floor(mp.e * mpf(10) ** 110)) == digits(sum(Fraction(1, factorial(n)) for n in range(90)), 110))
root = int(mp.floor(mp.sqrt(2) * mpf(10) ** 110))
check("square root", root**2 <= 2 * 10**220 < (root + 1) ** 2)
check("exact power", mpf(2) ** 300 == 2**300)

# The precision is what somebody asks for, and no more than that.
mp.dps = 15
third = mpf(1) / 3
mp.dps = 50
check("fifteen digits", mpf(10) ** -20 < abs(third - mpf(1) / 3) < mpf(10) ** -15)
tiny = mpf(10) ** -45
check("fifty digits", (1 + tiny) - 1 != 0 and (1.0 + 1e-45) - 1 == 0 and abs((1 + tiny) - 1 - tiny) < mpf(10) ** -50)

near = lambda one, other: abs(one - other) < mpf(10) ** -45  # noqa: E731
check("Gauss", near(quad(lambda t: mp.exp(-t * t), [-mp.inf, mp.inf]), mp.sqrt(mp.pi)))
check("arc", near(quad(lambda t: 4 / (1 + t * t), [0, 1]), mp.pi))
check("logarithm at an end", near(quad(lambda t: mp.log(t) ** 2, [0, 1]), 2))
check("double integral", near(quad(lambda s, t: s * t, [0, 1], [0, 1]), mpf(1) / 4))

check("zeta", near(mp.zeta(4), mp.pi**4 / 90) and near(mp.zeta(-1), mpf(-1) / 12))
check("zero of zeta", abs(mp.zeta(mp.zetazero(1))) < mpf(10) ** -45 and mp.zetazero(1).real == mpf(1) / 2)
check("the first of them", abs(mp.zetazero(1).imag - mpf("14.134725141734693790")) < mpf(10) ** -17)
s = mpf("0.3")
check("reflection", near(mp.gamma(s) * mp.gamma(1 - s), mp.pi / mp.sin(mp.pi * s)))
check("Bessel", near(mp.besselj(mpf(1) / 2, 2), mp.sin(2) / mp.sqrt(mp.pi)))
check("hypergeometric", near(mp.hyp2f1(1, 1, 2, mpf(1) / 2), 2 * mp.log(2)))
check("elliptic", near(mp.ellipk(0), mp.pi / 2) and near(mp.agm(1, 1), 1))
k = mpf("0.4")
legendre = mp.ellipe(k) * mp.ellipk(1 - k) + mp.ellipe(1 - k) * mp.ellipk(k) - mp.ellipk(k) * mp.ellipk(1 - k)
check("Legendre", near(legendre, mp.pi / 2))
check("root", near(mp.findroot(lambda t: mp.cos(t) - t, 0.7), mp.cos(mp.findroot(lambda t: mp.cos(t) - t, 0.7))))
print("checks", checks)
