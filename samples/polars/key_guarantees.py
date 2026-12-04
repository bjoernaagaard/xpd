import polars as pl


def proven_polars_group_by(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    totals: pl.DataFrame = orders.group_by("k").agg(pl.col("v").sum())
    lookup = regions.unique(subset="k")
    return totals.join(lookup, on="k")


def proven_polars_left_join(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    lookup = regions.unique(subset=["k"])
    return orders.join(lookup, on="k", how="left")


def unproven_polars_other_key(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    lookup = regions.unique(subset="name")
    return orders.join(lookup, on="k", how="left")  # xpd: polars-join-without-validate


def unproven_polars_whole_row(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    lookup = regions.unique()
    return orders.join(lookup, on="k", how="left")  # xpd: polars-join-without-validate


def unproven_polars_concat(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    lookup = regions.unique(subset="k")
    lookup = pl.concat([lookup, regions])
    return orders.join(lookup, on="k", how="left")  # xpd: polars-join-without-validate


def unproven_polars_key_rewritten(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    lookup = regions.unique(subset="k")
    lookup = lookup.with_columns(pl.col("k").str.to_lowercase())
    return orders.join(lookup, on="k", how="left")  # xpd: polars-join-without-validate


def unproven_polars_wrong_side(orders: pl.DataFrame, regions: pl.DataFrame) -> pl.DataFrame:
    totals: pl.DataFrame = orders.group_by("k").agg(pl.col("v").sum())
    return totals.join(regions, on="k", how="left")  # xpd: polars-join-without-validate
