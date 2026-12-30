"""One graph, looked at by four libraries that share no code for it: the path with three vertices. Its characteristic
polynomial is x^3 - 2x, so its eigenvalues are 0 and both roots of 2, and it has 8 closed walks of length 4."""
import math
from itertools import product

import mpmath
import numpy as np
import sympy as sp
from scipy import sparse

EDGES = [(0, 1), (1, 2)]
rows = [[int((i, j) in EDGES or (j, i) in EDGES) for j in range(3)] for i in range(3)]
x = sp.symbols("x")

# Exact.
matrix = sp.Matrix(rows)
assert matrix.charpoly(x).as_expr() == x**3 - 2 * x
assert matrix.eigenvals() == {0: 1, sp.sqrt(2): 1, -sp.sqrt(2): 1}
assert (matrix**4).trace() == 8
assert matrix.is_diagonalizable() and matrix.rank() == 2

# With floating point.
values = np.linalg.eigvalsh(np.array(rows, float))
assert np.allclose(values, [-math.sqrt(2), 0, math.sqrt(2)], rtol=0, atol=1e-14)
assert np.allclose(np.poly(np.array(rows, float)), [1, 0, -2, 0], rtol=0, atol=1e-14)
assert np.linalg.matrix_power(np.array(rows), 4).trace() == 8
assert math.isclose(float(np.sum(values**4)), 8, rel_tol=1e-14)

# Sparse, and with 60 digits.
graph = sparse.csr_array(np.array(rows))
assert (graph @ graph @ graph @ graph).trace() == 8
mpmath.mp.dps = 60
exact = mpmath.eigsy(mpmath.matrix(rows), eigvals_only=True)
assert abs(exact[2] - mpmath.sqrt(2)) < mpmath.mpf(10) ** -55
assert abs(sum(value**4 for value in exact) - 8) < mpmath.mpf(10) ** -55

# Without any library: closed walks, one by one.
assert sum(all(rows[w[i]][w[(i + 1) % 4]] for i in range(4)) for w in product(range(3), repeat=4)) == 8

# A hypothesis that is wrong has to fail, and in each of them.
assert matrix.charpoly(x).as_expr() != x**3 - 3 * x
assert not np.allclose(values, [-math.sqrt(3), 0, math.sqrt(3)], rtol=0, atol=1e-3)
assert (matrix**4).trace() != 6 and (graph @ graph @ graph @ graph).trace() != 6 and abs(exact[2] - mpmath.sqrt(3)) > 0.3
print(sp.factor(matrix.charpoly(x).as_expr()), (values.round(6) + 0.0).tolist(), mpmath.nstr(exact[2], 20), (matrix**4).trace())
