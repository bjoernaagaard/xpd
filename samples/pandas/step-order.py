"""Pipelines of steps that run in an order that raises.

`cost_after_margin` runs `add_margin` before `add_cost` joins the `cost` column that it reads, and
`cost_twice` joins `cost` a second time. `cost_then_margin` runs the same steps in an order that
works, so `xpd check` reports nothing about it. `xpd map samples/pandas/step-order.py` lists the
columns that each step reads and adds.
"""

import pandas as pd


def add_margin(frame: pd.DataFrame) -> pd.DataFrame:  # xpd: step-reads-later-column
    return frame.assign(margin=frame["price"] - frame["cost"])


def add_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(cost=frame["unit_cost"] * frame["qty"])
    return frame.join(cost)


def add_shipped_cost(frame: pd.DataFrame) -> pd.DataFrame:
    cost = pd.DataFrame(index=frame.index).assign(
        cost=frame["unit_cost"] * frame["qty"] + frame["shipping"],  # xpd: step-joins-existing-column
    )
    return frame.join(cost)


def cost_after_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_margin).pipe(add_cost)


def cost_twice(frame: pd.DataFrame) -> pd.DataFrame:
    frame = add_cost(frame)
    return add_shipped_cost(frame)


def cost_then_margin(frame: pd.DataFrame) -> pd.DataFrame:
    return frame.pipe(add_cost).pipe(add_margin)
