"""Measure candidate features, target profile, grouping structure and pipeline variants in folds."""

from __future__ import annotations

import hashlib
import json
import random
import runpy
import sys
from contextlib import redirect_stdout
from itertools import combinations
from pathlib import Path
from typing import Any, Protocol

import numpy as np
import pandas as pd

MINIMUM_SPLITS = 2
MINIMUM_PAIRS = 3
CORRELATION_THRESHOLD = 0.95
MIN_SKEW_COUNT = 3
OUTLIER_IQR_MULTIPLIER = 1.5
SMALL_GROUP_THRESHOLD = 30
MIN_GROUP_SPREAD_SIZE = 2


def fingerprint(value: object) -> str:
    encoded = json.dumps(value, default=str, separators=(",", ":")).encode()
    return hashlib.sha256(encoded).hexdigest()


def require(condition: object, reason: str) -> None:
    if not condition:
        raise ValueError(reason)


def split_evidence(
    frame: pd.DataFrame, train: pd.Index, validation: pd.Index, config: dict[str, Any]
) -> dict[str, Any]:
    require(len(train) > 0 and len(validation) > 0, "inner fold has an empty side")
    require(train.is_unique and validation.is_unique, "inner fold contains duplicate row IDs")
    require(
        train.isin(frame.index).all() and validation.isin(frame.index).all(),
        "inner fold contains unknown row IDs",
    )
    require(train.intersection(validation).empty, "inner fold train and validation rows overlap")
    evidence: dict[str, Any] = {"overlap": 0}
    mode = config["mode"]
    if mode in ("time", "both"):
        prediction = pd.to_datetime(frame[config["prediction_time"]], utc=True)
        published = pd.to_datetime(frame[config["label_available_time"]], utc=True)
        cutoff = prediction.loc[validation].min()
        require(
            prediction.notna().all()
            and prediction.is_monotonic_increasing
            and prediction.loc[train].is_monotonic_increasing
            and prediction.loc[validation].is_monotonic_increasing,
            "prediction timestamps must be present and sorted",
        )
        latest_train = prediction.loc[train].max()
        require(
            latest_train < cutoff, "inner training prediction timestamps reach validation cutoff"
        )
        train_labels = published.loc[train]
        latest_label = train_labels.max()
        require(
            train_labels.notna().all() and latest_label <= cutoff,
            "inner training label was unavailable at validation cutoff",
        )
        evidence.update(
            train_latest=latest_train.isoformat(),
            validation_cutoff=cutoff.isoformat(),
            train_label_latest=latest_label.isoformat(),
        )
    if mode in ("group", "both"):
        groups = frame[config["group"]]
        tr, va = groups.loc[train], groups.loc[validation]
        require(tr.notna().all() and va.notna().all(), "inner fold has a missing group")
        require(set(tr).isdisjoint(va), "inner training and validation groups overlap")
        evidence["group_overlap"] = 0
    return evidence


def unseen_levels(train: pd.Series, validation: pd.Series) -> dict[str, Any]:
    known = train.dropna()
    observed = validation.dropna()
    count = int((~observed.isin(known)).sum())
    return {
        "numerator": count,
        "denominator": len(observed),
        "rate": count / len(observed) if len(observed) else None,
        "missing": len(validation) - len(observed),
        "reason": None if len(observed) else "No nonmissing validation levels",
    }


def numeric_distribution(usable: pd.Series) -> dict[str, Any]:
    array = usable.to_numpy(dtype=float)
    q1, median, q3 = np.quantile(array, [0.25, 0.5, 0.75])
    iqr = float(q3 - q1)
    centered = array - float(array.mean())
    variance = float(np.mean(centered**2))
    skew = (
        float(np.mean(centered**3) / (variance**1.5))
        if len(array) >= MIN_SKEW_COUNT and variance > 0.0
        else 0.0
    )
    low = q1 - OUTLIER_IQR_MULTIPLIER * iqr
    high = q3 + OUTLIER_IQR_MULTIPLIER * iqr
    outliers = int(np.sum((array < low) | (array > high)))
    return {
        "min": float(np.min(array)),
        "max": float(np.max(array)),
        "median": float(median),
        "iqr": iqr,
        "skew": skew,
        "zero_share": float(np.mean(array == 0.0)),
        "outlier_share": outliers / len(array),
    }


def training_stability(values: pd.Series, *, categorical: bool) -> tuple[dict[str, Any], pd.Series]:
    usable = values.dropna() if categorical else values.replace([np.inf, -np.inf], np.nan).dropna()
    result: dict[str, Any] = {
        "usable_count": len(usable),
        "missing_share": 1 - len(usable) / len(values),
    }
    if categorical:
        return {**result, "levels": usable.nunique()}, usable
    if not len(usable):
        return {
            **result,
            "median": None,
            "iqr": None,
            "reason": "No finite training values",
        }, usable
    stats = numeric_distribution(usable)
    return {
        **result,
        "median": stats["median"],
        "iqr": stats["iqr"],
        "min": stats["min"],
        "skew": stats["skew"],
        "zero_share": stats["zero_share"],
        "outlier_share": stats["outlier_share"],
        "reason": None,
    }, usable


def target_profile(values: pd.Series) -> dict[str, Any]:
    base: dict[str, Any] = {
        "usable_count": 0,
        "missing_share": 1.0,
        "min": None,
        "max": None,
        "median": None,
        "iqr": None,
        "skew": None,
        "zero_share": None,
        "outlier_share": None,
        "has_negative": False,
        "has_nonpositive": False,
        "positive_only": False,
        "reason": None,
    }
    if not pd.api.types.is_numeric_dtype(values):
        return {**base, "reason": "Non-numeric target"}
    usable = values.replace([np.inf, -np.inf], np.nan).dropna()
    missing_share = 1 - len(usable) / len(values)
    if not len(usable):
        return {**base, "missing_share": missing_share, "reason": "No finite target values"}
    stats = numeric_distribution(usable)
    minimum = stats["min"]
    return {
        "usable_count": len(usable),
        "missing_share": missing_share,
        **stats,
        "has_negative": minimum < 0.0,
        "has_nonpositive": minimum <= 0.0,
        "positive_only": minimum > 0.0,
        "reason": None,
    }


def resolved_group_columns(config: dict[str, Any], manifest: dict[str, Any]) -> list[str]:
    ordered: list[str] = []
    sources: list[str] = [
        *config.get("group_columns", []),
        *manifest.get("pipeline", {}).get("group_cols", []),
    ]
    if config.get("group"):
        sources.append(config["group"])
    for column in sources:
        if column and column not in ordered:
            ordered.append(column)
    return ordered


def group_column_stats(
    train_groups: pd.Series,
    validation_groups: pd.Series,
    train_y: pd.Series,
) -> dict[str, Any]:
    known = train_groups.dropna()
    counts = known.value_counts()
    group_count = len(counts)
    sizes = counts.to_numpy(dtype=float)
    observed_val = validation_groups.dropna()
    unseen_groups = int((~observed_val.isin(known)).sum())
    eta_squared: float | None = None
    spread_ratio: float | None = None
    if pd.api.types.is_numeric_dtype(train_y) and group_count >= MINIMUM_SPLITS:
        paired = pd.DataFrame({"g": train_groups, "y": train_y}).replace([np.inf, -np.inf], np.nan)
        paired = paired.dropna()
        if len(paired) >= MINIMUM_PAIRS:
            y_all = paired["y"].to_numpy(dtype=float)
            grand_mean = float(y_all.mean())
            ss_total = float(np.sum((y_all - grand_mean) ** 2))
            if ss_total > 0.0:
                grouped = paired.groupby("g", sort=False)["y"]
                ss_between = float(
                    sum(
                        len(series) * (float(series.mean()) - grand_mean) ** 2
                        for _, series in grouped
                    )
                )
                eta_squared = float(np.clip(ss_between / ss_total, 0.0, 1.0))
                spreads = []
                for _, series in grouped:
                    if len(series) >= MIN_GROUP_SPREAD_SIZE:
                        q1, q3 = np.quantile(series.to_numpy(dtype=float), [0.25, 0.75])
                        spread = float(q3 - q1)
                        if spread > 0.0:
                            spreads.append(spread)
                if len(spreads) >= MINIMUM_SPLITS:
                    spread_ratio = float(max(spreads) / min(spreads))
    return {
        "group_count": group_count,
        "min_group_size": int(sizes.min()) if group_count else 0,
        "median_group_size": float(np.median(sizes)) if group_count else 0.0,
        "small_groups": int(np.sum(sizes < SMALL_GROUP_THRESHOLD)) if group_count else 0,
        "target_eta_squared": eta_squared,
        "target_spread_ratio": spread_ratio,
        "unseen_groups": unseen_groups,
    }


def measure_groups(
    config: dict[str, Any],
    manifest: dict[str, Any],
    frames: tuple[pd.DataFrame, pd.DataFrame, pd.DataFrame],
    indices: tuple[pd.Index, pd.Index],
    train_y: pd.Series,
) -> dict[str, Any]:
    frame, tr, va = frames
    train, validation = indices
    result: dict[str, Any] = {}
    for column in resolved_group_columns(config, manifest):
        if column in tr.columns and column in va.columns:
            tr_col, va_col = tr[column], va[column]
        elif column in frame.columns:
            tr_col, va_col = frame.loc[train, column], frame.loc[validation, column]
        else:
            msg = f"declared group column {column!r} not found in development or feature matrices"
            raise ValueError(msg)
        result[column] = group_column_stats(tr_col, va_col, train_y)
    return result


def collinearity(numeric: dict[str, pd.Series]) -> dict[str, Any]:
    edges = []
    components: list[set[str]] = []
    for left, right in combinations(sorted(numeric), 2):
        pairs = pd.concat([numeric[left], numeric[right]], axis=1, join="inner")
        if len(pairs) < MINIMUM_PAIRS or min(pairs.nunique()) < MINIMUM_SPLITS:
            continue
        ranks = pairs.rank()
        coefficient = float(np.clip(ranks.iloc[:, 0].corr(ranks.iloc[:, 1]), -1, 1))
        if abs(coefficient) < CORRELATION_THRESHOLD:
            continue
        edges.append(
            {"left": left, "right": right, "coefficient": coefficient, "pairs": len(pairs)}
        )
        component = {left, right}
        disjoint = []
        for previous in components:
            if previous.isdisjoint(component):
                disjoint.append(previous)
            else:
                component.update(previous)
        components = [*disjoint, component]
    return {"edges": edges, "components": sorted(sorted(component) for component in components)}


class Fittable(Protocol):
    def fit(self, features: pd.DataFrame, target: pd.Series, **kwargs: object) -> object: ...


def score_estimator(
    config: dict[str, Any],
    estimator: Fittable,
    columns: list[str],
    data: tuple[tuple[pd.DataFrame, pd.Series], tuple[pd.DataFrame, pd.Series]],
    *,
    fit_kwargs: dict[str, Any] | None = None,
) -> float:
    (train_features, train_y), (validation_features, validation_y) = data
    estimator.fit(train_features.loc[:, columns], train_y, **(fit_kwargs or {}))
    return float(config["score"](estimator, validation_features.loc[:, columns], validation_y))


def score_variant(
    config: dict[str, Any],
    columns: list[str],
    train: tuple[pd.DataFrame, pd.Series],
    validation: tuple[pd.DataFrame, pd.Series],
) -> float:
    random.seed(0)
    estimator = config["make_estimator"](columns)
    return score_estimator(config, estimator, columns, (train, validation))


def measure_variants(
    config: dict[str, Any],
    baseline: tuple[list[str], float],
    raw_train: pd.DataFrame,
    data: tuple[tuple[pd.DataFrame, pd.Series], tuple[pd.DataFrame, pd.Series]],
) -> dict[str, Any]:
    baseline_cols, baseline_score = baseline
    train, validation = data
    specs = config.get("variants") or {}
    if not specs:
        return {}
    default_columns = list(config.get("variant_columns") or baseline_cols)
    reference_cache: dict[tuple[str, ...], float] = {tuple(baseline_cols): baseline_score}
    results: dict[str, Any] = {}
    for name, spec in specs.items():
        if callable(spec):
            columns = default_columns
            maker = spec
            fit_kwargs: dict[str, Any] = {}
        elif isinstance(spec, dict):
            columns = list(spec.get("columns") or default_columns)
            maker = spec["make_estimator"]
            fit_kwargs = {}
            if "fit_params" in spec:
                fit_kwargs.update(spec["fit_params"](raw_train))
            if "sample_weight" in spec:
                fit_kwargs["sample_weight"] = spec["sample_weight"](raw_train)
        else:
            msg = f"variant {name!r} must be a callable or a mapping"
            raise TypeError(msg)
        key = tuple(columns)
        if key not in reference_cache:
            reference_cache[key] = score_variant(config, columns, train, validation)
        reference_score = reference_cache[key]
        random.seed(0)
        estimator = maker(columns)
        score = score_estimator(
            config, estimator, columns, (train, validation), fit_kwargs=fit_kwargs
        )
        improvement = (
            reference_score - score if config["direction"] == "loss" else score - reference_score
        )
        results[name] = {
            "score": score,
            "reference_score": reference_score,
            "improvement": improvement,
        }
    return results


def measure_fold(
    config: dict[str, Any],
    manifest: dict[str, Any],
    frame: pd.DataFrame,
    train: pd.Index,
    validation: pd.Index,
) -> dict[str, Any]:
    target = manifest["target"]
    train_y, validation_y = frame.loc[train, target], frame.loc[validation, target]
    predictors = frame.drop(columns=target)
    random.seed(0)
    tr, va, categories = config["build_features"](
        predictors.loc[train], train_y.copy(), predictors.loc[validation]
    )
    require(
        tr.index.equals(train) and va.index.equals(validation),
        "feature matrices changed fold row IDs",
    )
    require(
        tr.columns.is_unique and va.columns.is_unique, "feature matrices have duplicate columns"
    )
    baseline = manifest["baseline"]
    baseline_score = score_variant(config, baseline, (tr, train_y), (va, validation_y))
    stability, unseen, numeric, ablation = {}, {}, {}, {}
    for feature in manifest["features"]:
        if feature["kind"] != "feature":
            continue
        feature_id, column = feature["id"], feature["column"]
        categorical = feature_id in categories
        if categorical:
            raw_train, raw_validation = categories[feature_id]
            require(
                raw_train.index.equals(train) and raw_validation.index.equals(validation),
                "categorical levels changed fold row IDs",
            )
            unseen[feature_id] = unseen_levels(raw_train, raw_validation)
        else:
            raw_train = tr[column]
            require(
                pd.api.types.is_numeric_dtype(raw_train), "categorical feature needs raw levels"
            )
        stability[feature_id], usable = training_stability(raw_train, categorical=categorical)
        if not categorical:
            numeric[feature_id] = usable
        score = score_variant(config, [*baseline, column], (tr, train_y), (va, validation_y))
        improvement = (
            baseline_score - score if config["direction"] == "loss" else score - baseline_score
        )
        ablation[feature_id] = {"score": score, "improvement": improvement}
    return {
        "baseline_score": baseline_score,
        "target_profile": target_profile(train_y),
        "group_structure": measure_groups(
            config, manifest, (frame, tr, va), (train, validation), train_y
        ),
        "variants": measure_variants(
            config,
            (baseline, baseline_score),
            frame.loc[train],
            ((tr, train_y), (va, validation_y)),
        ),
        "stability": stability,
        "unseen": unseen,
        "clusters": collinearity(numeric),
        "ablation": ablation,
    }


def measure_features(config: dict[str, Any], manifest: dict[str, Any]) -> dict[str, Any]:
    frame = config["development"]
    require(frame.index.is_unique and not frame.index.hasnans, "development needs unique row IDs")
    require(frame.columns.is_unique, "development has duplicate columns")
    mode, direction = config["mode"], config["direction"]
    require(mode in ("time", "group", "both", "iid"), "unsupported inner split mode")
    require(
        mode != "iid" or bool(config.get("justification", "").strip()), "IID needs justification"
    )
    require(direction in ("loss", "gain"), "metric direction must be loss or gain")
    splits = [(pd.Index(train), pd.Index(validation)) for train, validation in config["splits"]]
    memberships = [(train.tolist(), validation.tolist()) for train, validation in splits]
    require(
        len({fingerprint(pair) for pair in memberships}) == len(splits) >= MINIMUM_SPLITS,
        "development needs at least two distinct inner splits",
    )
    boundaries = [split_evidence(frame, train, validation, config) for train, validation in splits]
    development_hash = pd.util.hash_pandas_object(frame, index=True).tolist()
    return {
        "schema_version": 1,
        "protocol": {
            "development_fingerprint": fingerprint([frame.columns.tolist(), development_hash]),
            "split_fingerprint": fingerprint(memberships),
            "development_rows": len(frame),
            "mode": mode,
            "baseline": manifest["baseline"],
            "metric": config["metric"],
            "direction": direction,
            "justification": config.get("justification"),
        },
        "folds": [
            {
                "id": index,
                "train_count": len(train),
                "validation_count": len(validation),
                "boundary": boundary,
                **measure_fold(config, manifest, frame, train, validation),
            }
            for index, ((train, validation), boundary) in enumerate(
                zip(splits, boundaries, strict=True), start=1
            )
        ],
    }


def main() -> None:
    adapter = Path(sys.argv[1])
    sys.path.insert(0, str(adapter.parent))
    with redirect_stdout(sys.stderr):
        manifest = json.loads(Path("feature-review.json").read_text(encoding="utf-8"))
        config = runpy.run_path(str(adapter))["review"]()
        facts = measure_features(config, manifest)
    print(json.dumps(facts, allow_nan=False))


if __name__ == "__main__":
    try:
        main()
    except (AttributeError, ImportError, KeyError, OSError, TypeError, ValueError) as error:
        print(json.dumps({"error": str(error)}))
        sys.exit(2)
