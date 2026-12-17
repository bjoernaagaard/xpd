"""Project predicate that sizes.py spells out inline (untangle/inline-project-helper)."""

import numpy as np


def integer_scalar(value: object) -> bool:
    """Whether value is an integer scalar other than a bool."""
    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)
