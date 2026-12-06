"""Clean module without external wildcard imports for workspace codemod samples."""

from workspace_helper import *  # xpd: wildcard-import


def _scale_amount(value: float) -> float:  # xpd: module-private-name
    return value * 2.0


def double_amount(value: float) -> float:  # xpd: pass-through-function
    return _scale_amount(value)


TaxHelper = compute_tax  # xpd: symbol-alias


def run_invoice(amount: float) -> float:
    return double_amount(TaxHelper(amount)) + 1.0
