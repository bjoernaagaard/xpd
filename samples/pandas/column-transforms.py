"""Per-column transforms written one column per pass of a loop.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import pandas as pd


def lag_each_column(df: pd.DataFrame, cols):
    for col in cols:  # xpd: column-loop
        df[f"{col}_lag1"] = df[col].shift(1)
    return df


def lag_together(df: pd.DataFrame, cols):
    return df.join(df[cols].shift(1).add_suffix("_lag1"))
