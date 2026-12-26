import polars as pl

lf = pl.LazyFrame({"x": [1, 2], "y": [3, 4]})
expr = pl.col("x")

pl.read_parquet("data.parquet").lazy().filter(expr > 1).select("x")  # xpd: polars-eager-read-before-query
lf.collect().lazy()  # xpd: polars-collect-then-lazy
lf.collect().write_parquet("data.parquet")  # xpd: polars-collect-then-write
for _ in range(3):
    lf.collect()  # xpd: polars-collect-in-loop
lf.schema  # xpd: polars-lazy-schema-property
_ = f"{lf.schema=}"  # xpd: polars-lazy-schema-property
lf.columns  # xpd: polars-lazy-schema-property
lf.dtypes  # xpd: polars-lazy-schema-property
lf.width  # xpd: polars-lazy-schema-property
