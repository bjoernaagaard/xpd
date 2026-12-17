"""Hand-written forms of standard-library and NumPy conversions, and the native forms left alone.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

from fractions import Fraction
from itertools import combinations_with_replacement, product

import numpy as np


def quotes(tick: Fraction, lot: Fraction) -> tuple[float, float, float]:
    price = tick.numerator / tick.denominator  # xpd: fraction-to-float
    size = int(lot.numerator) / int(lot.denominator)  # xpd: fraction-to-float
    return price, size, float(tick + lot)


def optimum(res) -> tuple[float, float, float]:
    best = res.x.item() if isinstance(res.x, np.floating) else res.x  # xpd: optional-numpy-scalar
    gain = (-res.fun).item() if isinstance(res.fun, np.floating) else float(-res.fun)  # xpd: optional-numpy-scalar
    loss = (-res.x).item() if isinstance(res.x, np.floating) else -res.x  # xpd: optional-numpy-scalar
    return best, gain, loss + float(res.nit)


def falling_bids(grid: list[float], caps: list[int]) -> list[tuple[float, ...]]:
    out = []
    for idx in product(*[range(c) for c in caps]):  # xpd: monotone-product-filter
        if all(idx[i] >= idx[i + 1] for i in range(len(idx) - 1)):
            out.append(tuple(grid[i] for i in idx))
    return out


def native_bids(grid: list[float], k: int) -> list[tuple[float, ...]]:
    falling = combinations_with_replacement(range(len(grid) - 1, -1, -1), k)
    return [tuple(grid[i] for i in idx) for idx in falling]


def any_pairs(grid: list[float]) -> list[tuple[float, float]]:
    pairs = []
    for a, b in product(grid, grid):
        if a != b:
            pairs.append((a, b))
    return pairs
