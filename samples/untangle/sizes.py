"""Repeats checks.integer_scalar inside a longer condition (untangle/inline-project-helper)."""

import numpy as np


def require_count(n: object) -> int:
    if isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1:
        raise ValueError(n)
    return int(np.int64(n))
