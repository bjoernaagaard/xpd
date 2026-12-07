"""Joins whose keys an earlier line proves unique, and the changes that end such a proof."""

import pandas as pd


def proven_by_grouping(orders, regions):
    totals = orders.groupby("k", as_index=False)["v"].sum()
    lookup = regions.drop_duplicates("k")
    return totals.merge(lookup, on="k")


def proven_through_filters(orders, regions):
    totals = orders.groupby("k")["v"].sum().reset_index()  # xpd: groupby-then-reset-index
    lookup = regions.drop_duplicates(subset=["k"]).sort_values("k").head(10)  # xpd: sort-then-head
    kept = totals[totals["v"] > 0]
    return kept.merge(lookup[["k", "name"]], on="k")


def proven_by_check(left, right):
    assert left["k"].is_unique
    if right.duplicated("k").any():
        raise ValueError("duplicate key")
    return left.merge(right, on="k")


def proven_by_validated_join(orders, regions, names):
    lookup = regions.drop_duplicates("k")
    keyed = orders.merge(lookup, on="k", validate="one_to_one")
    labels = names.drop_duplicates("k")
    return keyed.merge(labels, on="k")


def unproven_after_concat(first, second, regions):
    lookup = regions.drop_duplicates("k")
    both = pd.concat([first.drop_duplicates("k"), second.drop_duplicates("k")])
    return both.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_after_key_conversion(orders, regions):
    lookup = regions.drop_duplicates("k")
    folded = lookup.assign(k=lookup["k"].str.strip().str.lower())
    totals = orders.drop_duplicates("k")
    return totals.merge(folded, on="k")  # xpd: merge-without-validate


def unproven_after_write(orders, regions):
    lookup = regions.drop_duplicates("k")
    totals = orders.drop_duplicates("k")
    lookup["k"] = lookup["k"].str.lower()
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_after_type_change(orders, regions):
    lookup = regions.drop_duplicates("k").astype({"k": "int64"})
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_after_fill(orders, regions):
    lookup = regions.drop_duplicates("k").fillna({"k": "unknown"})
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_after_branch(orders, regions, extra):
    lookup = regions.drop_duplicates("k")
    totals = orders.drop_duplicates("k")
    if extra is not None:
        lookup = extra
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_in_loop(orders, regions, extras):
    lookup = regions.drop_duplicates("k")
    totals = orders.drop_duplicates("k")
    joined = []
    for extra in extras:
        joined.append(totals.merge(lookup, on="k"))  # xpd: merge-without-validate
        lookup["k"] = extra
    return joined


def unproven_after_unknown_call(orders, regions, widen):
    lookup = regions.drop_duplicates("k")
    totals = orders.drop_duplicates("k")
    widen(lookup)
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_after_rename(orders, regions):
    lookup = regions.drop_duplicates("k").rename(columns={"other": "k"})
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_on_part_of_key(orders, regions):
    lookup = regions.drop_duplicates(["k", "day"])
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_key_in_index(orders, regions):
    lookup = regions.groupby("k")["v"].sum()
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_group_transform(orders, regions):
    lookup = regions.groupby("k", as_index=False)["v"].cumsum()
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def unproven_many_side(orders, regions):
    lookup = regions.drop_duplicates("k")
    keyed = orders.merge(lookup, on="k", validate="many_to_one")
    labels = regions.drop_duplicates("k")
    return keyed.merge(labels, on="k")  # xpd: merge-without-validate


def unproven_after_explode(orders, regions):
    lookup = regions.drop_duplicates("k").explode("tags")
    totals = orders.drop_duplicates("k")
    return totals.merge(lookup, on="k")  # xpd: merge-without-validate


def proven_right_key_for_left_join(orders: pd.DataFrame, regions: pd.DataFrame) -> pd.DataFrame:
    lookup = regions.drop_duplicates(subset=["k"])
    return orders.merge(lookup, on="k", how="left")


def unproven_left_key_for_left_join(orders: pd.DataFrame, regions: pd.DataFrame) -> pd.DataFrame:
    unique_orders = orders.drop_duplicates(subset=["k"])
    return unique_orders.merge(regions, on="k", how="left")  # xpd: merge-without-validate


def unproven_with_splat_kwargs(orders: pd.DataFrame, regions: pd.DataFrame, **kwargs) -> pd.DataFrame:
    unique_orders = orders.drop_duplicates(subset=["k"])
    return unique_orders.merge(regions, on="k", **kwargs)  # xpd: merge-without-validate
