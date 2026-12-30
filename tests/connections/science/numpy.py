"""What NumPy says is compared with sums over plain integers, with closed forms or with what it was asked to undo."""
import math

import numpy as np

checks = 0


def check(name, is_so):
    global checks
    assert is_so, name
    checks += 1


# Products of matrices, against Python's integers. The native library only does the one with floating point.
n = 60
left = [[(3 * i + 5 * j) % 17 - 8 for j in range(n)] for i in range(n)]
right = [[(7 * i + j * j) % 19 - 9 for j in range(n)] for i in range(n)]
exact = [[sum(left[i][k] * right[k][j] for k in range(n)) for j in range(n)] for i in range(n)]
check("product of integers", (np.array(left) @ np.array(right)).tolist() == exact)
check("product of floats", np.array_equal(np.array(left, float) @ np.array(right, float), np.array(exact, float)))

# The second difference matrix has the eigenvalues 2 - 2 cos(k pi / (m + 1)).
m = 40
second = 2 * np.eye(m) - np.eye(m, k=1) - np.eye(m, k=-1)
values, vectors = np.linalg.eigh(second)
known = np.array([2 - 2 * math.cos(k * math.pi / (m + 1)) for k in range(1, m + 1)])
check("eigenvalues", np.allclose(values, known, rtol=0, atol=1e-12))
check("eigenvectors", np.allclose(second @ vectors, vectors * values, rtol=0, atol=1e-12))
check("orthonormal", np.allclose(vectors.T @ vectors, np.eye(m), rtol=0, atol=1e-12))
check("determinant", math.isclose(np.linalg.det(second), m + 1, rel_tol=1e-11))
turn = np.linalg.eigvals(np.array([[0.0, -1.0], [1.0, 0.0]]))
check("complex eigenvalues", np.allclose(sorted(turn, key=lambda z: z.imag), [-1j, 1j], rtol=0, atol=1e-14))

# Linear systems, also one with a bad condition number, where the result is worse and by how much is known.
wanted = np.arange(1.0, m + 1)
check("linear system", np.allclose(np.linalg.solve(second, second @ wanted), wanted, rtol=1e-11, atol=0))
hilbert = np.array([[1 / (i + j + 1) for j in range(8)] for i in range(8)])
found = np.linalg.solve(hilbert, hilbert @ np.ones(8))
error = np.abs(found - 1).max()
check("condition", error <= np.linalg.cond(hilbert) * 1e-15 and np.linalg.cond(hilbert) > 1e10)
try:
    np.linalg.solve(np.array([[1.0, 2.0], [2.0, 4.0]]), np.array([1.0, 0.0]))
    check("singular", False)
except np.linalg.LinAlgError as error:
    check("singular", "Singular" in str(error))

# Singular values of a matrix that is made of known ones.
q, _ = np.linalg.qr(np.array([[math.sin(1 + i * j) for j in range(12)] for i in range(12)]))
sizes = np.array([2.0**-k for k in range(12)])
u, s, v = np.linalg.svd(q @ np.diag(sizes) @ q.T)
check("singular values", np.allclose(s, sizes, rtol=0, atol=1e-14))
check("decomposition", np.allclose(u @ np.diag(s) @ v, q @ np.diag(sizes) @ q.T, rtol=0, atol=1e-14))
check("rank", np.linalg.matrix_rank(np.outer(np.arange(9), np.arange(9)) + np.ones((9, 9))) == 2)

# The same seed gives the same numbers, now and in every version that keeps to the promise about its bit generators.
one, two = np.random.Generator(np.random.PCG64(2026)), np.random.Generator(np.random.PCG64(2026))
first = one.random(100_000)
check("same seed", np.array_equal(first, two.random(100_000)))
check("the number in the documentation", np.random.default_rng(42).random() == 0.7739560485559633)
check("mean", abs(first.mean() - 0.5) < 5 / math.sqrt(12 * 100_000))
inside = np.count_nonzero(one.random(400_000) ** 2 + one.random(400_000) ** 2 < 1)
check("pi", abs(4 * inside / 400_000 - math.pi) < 5 * 4 * math.sqrt(math.pi / 4 * (1 - math.pi / 4) / 400_000))
print("checks", checks)
