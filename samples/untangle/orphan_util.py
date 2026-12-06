"""Unimported helper module for orphaned-module verification."""


def orphan_step_one(value: float) -> float:
    return value + 1.0


def orphan_step_two(value: float) -> float:
    return value * 2.0


def orphan_step_three(value: float) -> float:
    return orphan_step_two(orphan_step_one(value)) + 1.0
