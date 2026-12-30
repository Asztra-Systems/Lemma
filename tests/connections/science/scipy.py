"""What SciPy says is compared with closed forms."""
import ctypes
import math

import numpy as np
from scipy import LowLevelCallable, integrate, linalg, optimize, sparse, special, stats
from scipy.sparse import linalg as sparse_linalg

checks = 0


def check(name, is_so):
    global checks
    assert is_so, name
    checks += 1


def near(value, known, error=1e-10):
    return abs(value - known) <= error


# Integrals.
value, bound = integrate.quad(lambda x: math.exp(-x * x), -math.inf, math.inf)
check("Gauss", near(value, math.sqrt(math.pi)) and near(value, math.sqrt(math.pi), max(bound, 1e-12)))
value, _ = integrate.quad(lambda x: math.log(x), 0, 1)
check("singular at an end", near(value, -1))
value, _ = integrate.dblquad(lambda y, x: x * y, 0, 1, 0, lambda x: x)
check("triangle", near(value, 1 / 8))
flow = integrate.solve_ivp(lambda t, y: [y[1], -y[0]], (0, math.pi), [0, 1], rtol=1e-10, atol=1e-12)
check("oscillator", flow.success and near(flow.y[0][-1], 0, 1e-8) and near(flow.y[1][-1], -1, 1e-8))

# Sparse matrices: the Laplacian of a cycle and of a path.
n = 2_000
second = sparse.diags_array([-1.0, 2.0, -1.0], offsets=[-1, 0, 1], shape=(n, n), format="csc")
check("stored", second.nnz == 3 * n - 2)
found = sparse_linalg.spsolve(second, np.ones(n))
at = np.arange(1, n + 1)
check("sparse system", np.allclose(found, at * (n + 1 - at) / 2, rtol=1e-8, atol=0))
largest = sparse_linalg.eigsh(second, k=3, which="LA", return_eigenvectors=False, tol=1e-12)
known = sorted(2 - 2 * math.cos(k * math.pi / (n + 1)) for k in (n - 2, n - 1, n))
check("sparse eigenvalues", np.allclose(sorted(largest), known, rtol=0, atol=1e-9))
cycle = sparse.csr_array(([1.0] * 10, (range(10), [(i + 1) % 10 for i in range(10)])))
check("power of a cycle", np.array_equal(sparse_linalg.matrix_power(cycle, 10).toarray(), np.eye(10)))
found, code = sparse_linalg.cg(second[:50, :50], np.ones(50), rtol=1e-12)
check("conjugate gradients", code == 0 and np.allclose(second[:50, :50] @ found, 1, rtol=0, atol=1e-8))

# The exponential of a rotation is a rotation.
turn = linalg.expm(np.array([[0.0, -math.pi / 3], [math.pi / 3, 0.0]]))
check("exponential", np.allclose(turn, [[0.5, -math.sqrt(3) / 2], [math.sqrt(3) / 2, 0.5]], rtol=0, atol=1e-14))

# Optimization, of a function, of a root and of a linear program with a known corner.
rosen = optimize.minimize(optimize.rosen, [-1.2, 1, 1], jac=optimize.rosen_der, method="BFGS", options={"gtol": 1e-10})
check("minimum", np.allclose(rosen.x, 1, rtol=0, atol=1e-7))
check("root", near(optimize.brentq(lambda x: x**3 - 2, 0, 2, xtol=1e-14), 2 ** (1 / 3), 1e-12))
plan = optimize.linprog([-3, -5], A_ub=[[1, 0], [0, 2], [3, 2]], b_ub=[4, 12, 18])
check("linear program", plan.status == 0 and near(plan.fun, -36) and np.allclose(plan.x, [2, 6], rtol=0, atol=1e-9))
check("no solution", optimize.linprog([1], A_ub=[[1], [-1]], b_ub=[1, -2]).status == 2)

# Distributions.
check("normal", near(stats.norm.cdf(1) - stats.norm.cdf(-1), math.erf(1 / math.sqrt(2)), 1e-14))
check("quantile", near(stats.norm.ppf(stats.norm.cdf(1.25)), 1.25, 1e-12))
check("binomial", near(stats.binom.pmf(3, 10, 0.5), math.comb(10, 3) / 1024, 1e-14))
check("Poisson", near(stats.poisson.sf(2, 3), 1 - math.exp(-3) * (1 + 3 + 4.5), 1e-14))
check("Cauchy", near(stats.t.cdf(1, 1), 0.75, 1e-12))
draws = stats.expon(scale=2).rvs(20_000, random_state=np.random.default_rng(7))
check("test", stats.kstest(draws, "expon", args=(0, 2)).pvalue > 1e-3 > stats.kstest(draws, "expon").pvalue)
check("special", near(special.gamma(0.5), math.sqrt(math.pi), 1e-14) and near(special.zeta(2), math.pi**2 / 6, 1e-14))
check("Bessel", near(special.jv(0.5, 2.0), math.sqrt(1 / math.pi) * math.sin(2.0), 1e-14))


# A function of Python that compiled code calls through ctypes, and one of the C library that Python never sees.
@ctypes.CFUNCTYPE(ctypes.c_double, ctypes.c_int, ctypes.POINTER(ctypes.c_double))
def polynomial(count, x):
    global calls
    calls += 1
    return x[0] ** 4 if count == 1 else math.nan


calls = 0
value, _ = integrate.quad(LowLevelCallable(polynomial), 0, 1)
check("callback through ctypes", near(value, 1 / 5, 1e-14) and calls >= 21)
sine = ctypes.CDLL("ucrtbase").sin
sine.restype, sine.argtypes = ctypes.c_double, (ctypes.c_double,)
value, _ = integrate.quad(LowLevelCallable(sine), 0, math.pi)
check("function of C", near(value, 2, 1e-13))
print("checks", checks)
