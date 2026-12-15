"""float() around numbers: xpd reports it only where the file proves the value is a float64.

A float32 array or Series reduces to np.float32, which is not a float, so float() around a value
of a dtype the caller chose stays. Each function is one row of the 11.4.0 fleet sweep (#83).
"""

import json

import numpy as np
import pandas as pd
from numpy.typing import NDArray

__all__ = [
    "bool_share",
    "caller_dtype_mean",
    "container_elements",
    "float64_draws",
    "median_shift",
    "narrow_values",
    "numpy_mean_once",
]


def median_shift(validation: pd.Series) -> str:
    return json.dumps({"median": float(validation.median())})


def container_elements(model: dict) -> list[float]:
    levels = [float(level) for level in model.get("confidence_levels", ())]
    return levels


def caller_dtype_mean(array: np.ndarray):
    centered = array - float(array.mean())
    return float(np.mean(centered**2))


def numpy_mean_once(array: NDArray[np.float64]):
    return float(np.mean(array**2))  # xpd: same-type-conversion


def bool_share(array: np.ndarray):
    return float(np.mean(array == 0.0))  # xpd: same-type-conversion


def narrow_values(values: NDArray[np.float32]):
    return float(values.mean()), float(np.sqrt(values[0])), float(values[0])


def float64_draws(size: int):
    grid = np.zeros(size)
    return float(np.sqrt(grid[0])), float(grid[0]), float(grid[0] * 2)  # xpd: same-type-conversion, float-around-number, float-around-number
