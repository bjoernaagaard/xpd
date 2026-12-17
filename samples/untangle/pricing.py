"""Recomputes discounted_payoff inline (untangle/inline-exported-expression)."""

import numpy as np


def discounted_payoff(payoff: float, rate: float, years: float) -> float:
    """Payoff floored at zero and discounted at a continuous rate."""
    return np.maximum(payoff, 0.0) * np.exp(-rate * years)


def net_value(payoffs: float, rate: float, years: float, fee: float) -> float:
    """Discounted payoff net of a fee."""
    return np.maximum(payoffs, 0.0) * np.exp(-rate * years) - fee
