"""Entry point for untangle workspace codemod samples."""

import pandas as pd
from checks import integer_scalar
from cycle_a import describe_b
from cycle_b import CycleB, make_a
from pricing import net_value
from single_helper import scale_score
from sizes import require_count


def unused_helper(value: int) -> int:
    return value + 1


def run_pipeline() -> float:
    frame = pd.DataFrame({"price": [3.0, 1.0, 2.0]})
    ordered = frame.sort_values("price", ascending=True)  # xpd: default-argument
    _ = describe_b(CycleB())
    _ = make_a()
    _ = require_count(3) if integer_scalar(3) else 0
    _ = net_value(2.0, 0.05, 1.0, 0.1)
    return scale_score(float(ordered["price"].iloc[0]))


if __name__ == "__main__":
    run_pipeline()
