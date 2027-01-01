# The greedy orbit on a 3×3 grid

**The infimum is zero, and it is not attained.** For every *finite* start the orbit `x_{n+1} = x_n / (1 + |x_n|)` stays positive, so it only comes arbitrarily close.

## 1. Bound

Let a*b*c = 1 with a, b, c > 0 and write s_n = ∑_{k≤n} x_k. By induction

\[
\begin{aligned}
x_n &= \frac{x_0}{1 + n\,|x_0|} \\
    &\le \frac{1}{n}
\end{aligned}
\]

so $|x_n| \to 0$ while 0 < x_n ≤ 1/n. Three things matter here:

1. The step is **monotone**: x < y implies f(x) < f(y), and f_*(μ) = μ only for μ = δ_0.
2. The bound does not use the grid.
   - On a torus it holds with ‖x‖ in the place of |x|.
   - On ℤ² it can fail, see [OEIS A001187](https://oeis.org/A001187).
3. Nothing here needs the axiom of choice.

> A remark: this says nothing about the speed of convergence for a start that is not finite, and no numerical experiment can show that either.

## 2. A short Python simulator

```python
from fractions import Fraction

def orbit(x, steps):
    """Exact values, so nothing is rounded."""
    for n in range(steps):
        yield n, x
        x = x / (1 + abs(x))  # never negative

print([str(x) for _, x in orbit(Fraction(1, 2), 4)])
```

The grid that it walks on, with the start at `#`:

```text
+---+---+---+
| . | * | . |
+---+---+---+
| * | # | * |
+---+---+---+
| . | * | . |
+---+---+---+
```

### What came out

| n | x_n | bound | Remark |
|---|-----|------:|--------|
| 1 | 1/3 | 1.0000 | exact |
| 2 | 1/4 | 0.5000 | exact |
| 10 | 1/12 | 0.1000 | the bound is not sharp, and the quotient of both goes to 1 from below |
| 1000 | 1/1002 | 0.0010 | `Fraction`, no rounding |

## 3. The same elsewhere

```rust
fn step(x: f64) -> f64 { x / (1.0 + x.abs()) } // rounds
```

```cpp
#include <cmath>
double step(double x) { return x / (1 + std::abs(x)); }
```

```lean
theorem step_pos (x : ℚ) (h : 0 < x) : 0 < x / (1 + |x|) := by
  positivity -- the denominator is positive
```

---

Still open is the case of ***infinitely many*** starts at once.
