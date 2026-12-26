import polars as pl
from polars.testing import assert_frame_equal

df = pl.DataFrame({"x": [1, 2], "y": [3, 4]})
other = pl.DataFrame({"x": [2, 1], "z": [5, 6]})

df.join(df, on="x")  # xpd: polars-join-without-validate
df.join_asof(other, on="x", check_sortedness=False)  # xpd: polars-join-asof-unsorted
pl.Series(["open", "closed"], dtype=pl.Categorical)  # xpd: polars-categorical-vs-enum
pl.sql("SELECT * FROM df")  # xpd: polars-sql-frame-globals
assert df.equals(other)  # xpd: polars-assert-frame-equals
