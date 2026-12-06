"""Entry point for untangle workspace codemod samples."""

import pandas as pd
from cycle_a import describe_b
from cycle_b import CycleB, make_a
from single_helper import scale_score


def unused_helper(value: int) -> int:
    return value + 1


def run_pipeline() -> float:
    frame = pd.DataFrame({"price": [3.0, 1.0, 2.0]})
    ordered = frame.sort_values("price", ascending=True)  # xpd: default-argument
    _ = describe_b(CycleB())
    _ = make_a()
    return scale_score(float(ordered["price"].iloc[0]))


if __name__ == "__main__":
    run_pipeline()
