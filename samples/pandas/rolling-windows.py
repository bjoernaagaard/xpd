"""A rolling window counted in rows on a frame that names its time column.

A line that xpd reports ends with a comment that names the rule. Each case returns what the
code computes.
"""

import pandas as pd

CASES = {}


def case(fn):
    CASES[fn.__name__] = fn
    return fn


def days():
    day = pd.to_datetime(["2024-01-01", "2024-01-02", "2024-01-03", "2024-01-10", "2024-01-11", "2024-01-20"])
    return pd.DataFrame({"day": day, "sold": [1, 2, 4, 8, 16, 32]})


@case
def row_window_with_a_time_column():
    df = days()
    by_rows = df.rolling(3, on="day")["sold"].sum()  # xpd: row-window-on-uneven-times
    by_keyword = df.rolling(window=3, on="day", min_periods=1)["sold"].sum()  # xpd: row-window-on-uneven-times
    by_time = df.rolling("3D", on="day")["sold"].sum()
    return by_rows, by_keyword, by_time


@case
def windows_that_stay():
    """A row window without a time column, and a window held in a name."""
    df = days()
    width = 3
    return df["sold"].rolling(3).sum(), df.rolling(width, on="day")["sold"].sum()


@case
def integer_lag_on_datetime_index():
    ts = days().set_index("day").sort_index()
    lagged = ts["sold"].shift(1)  # xpd: integer-lag-on-datetime-index
    rolled = ts["sold"].rolling(3).sum()  # xpd: integer-lag-on-datetime-index
    delta = ts["sold"].diff(1)  # xpd: integer-lag-on-datetime-index
    pct = ts["sold"].pct_change(1)  # xpd: integer-lag-on-datetime-index
    return lagged, rolled, delta, pct


@case
def calendar_safe_datetime_index():
    ts = days().set_index("day").sort_index()
    by_freq = ts["sold"].shift(1, freq="D")
    by_offset = ts["sold"].rolling("3D").sum()
    by_pct_freq = ts["sold"].pct_change(freq="D")
    return by_freq, by_offset, by_pct_freq


@case
def unregularized_ewm_and_sorted_column():
    ts = days().set_index("day").sort_index()
    bad_ewm = ts["sold"].ewm(span=3).mean()  # xpd: integer-lag-on-datetime-index
    good_ewm = ts["sold"].ewm(halflife="2D", times=ts.index).mean()
    col_df = days().assign(day=lambda d: pd.to_datetime(d["day"])).sort_values("day")
    bad_col_lag = col_df["sold"].shift(1)  # xpd: integer-lag-on-datetime-index
    return bad_ewm, good_ewm, bad_col_lag


@case
def regularized_datetime_index():
    ts = days().set_index("day").sort_index().asfreq("D")
    return ts["sold"].shift(1), ts["sold"].rolling(3).sum(), ts["sold"].diff(1), ts["sold"].ewm(span=3).mean()


def lag_each_column(df, cols):
    for col in cols:  # xpd: column-loop
        df[f"{col}_lag1"] = df[col].shift(1)
    return df
