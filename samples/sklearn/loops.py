"""Hand-rolled evaluation, search and explanation loops, and the loops that are meant.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import numpy as np
import pandas as pd
from sklearn.base import clone
from sklearn.ensemble import GradientBoostingRegressor
from sklearn.inspection import permutation_importance
from sklearn.linear_model import Lasso, LinearRegression, LogisticRegression, Ridge
from sklearn.metrics import f1_score, mean_squared_error, r2_score
from sklearn.model_selection import KFold
from sklearn.neighbors import KNeighborsClassifier

RNG = np.random.default_rng(0)
X = RNG.normal(size=(60, 3))
Y = X @ np.array([1.0, 2.0, 3.0]) + RNG.normal(size=60)
LABELS = (Y > 0).astype(int)
FOLDS = list(KFold(3, shuffle=True, random_state=0).split(X))


def folds_made_before(est):
    scores = []
    for tr, va in FOLDS:  # xpd: manual-cv-loop
        est.fit(X[tr], Y[tr])
        scores.append(mean_squared_error(Y[va], est.predict(X[va])))
    oof = np.full(len(Y), np.nan)
    for _, (tr, va) in enumerate(FOLDS):  # xpd: manual-cv-loop
        est.fit(X[tr], Y[tr])
        oof[va] = est.predict(X[va])
    for tr, va in FOLDS:  # xpd: manual-cv-loop
        est.fit(X[tr], Y[tr])
        permutation_importance(est, X[va], Y[va], n_repeats=2, random_state=0)
    return scores, oof


def folds_not_reported():
    by_family = {}
    for name, est in [("ridge", Ridge()), ("ols", LinearRegression())]:
        by_family[name] = est.fit(X, Y).score(X, Y)
    return by_family


def date_windows(df, windows, est):
    preds = []
    for start, end in windows:  # xpd: manual-cv-loop
        train = df.loc[:start]
        est.fit(train[["x"]], train["y"])
        preds.append(est.predict(df.loc[start:end][["x"]]))
    return preds


def sweeps(X_val, y_val, alphas):
    by_alpha = [Ridge(alpha=a).fit(X, Y).score(X_val, y_val) for a in alphas]  # xpd: manual-param-sweep
    coefs = [Lasso(alpha=a).fit(X, Y).coef_ for a in alphas]  # xpd: manual-param-sweep
    acc = []
    for k in range(1, 10):
        knn = KNeighborsClassifier(n_neighbors=k)  # xpd: manual-param-sweep
        knn.fit(X, LABELS)
        acc.append(knn.score(X_val, y_val))
    seeds = [LogisticRegression(random_state=s).fit(X, LABELS).score(X, LABELS) for s in range(3)]
    return by_alpha, coefs, acc, seeds


def thresholds(proba):
    f1 = [f1_score(LABELS, (proba >= t).astype(int)) for t in np.linspace(0, 1, 11)]  # xpd: manual-threshold-loop
    return f1


def importance(est, grid):
    drops = []
    for j in range(X.shape[1]):
        X_perm = X.copy()
        X_perm[:, j] = RNG.permutation(X_perm[:, j])  # xpd: manual-importance-loop
        drops.append(r2_score(Y, est.predict(X_perm)))
    curve = []
    for v in grid:
        X_tmp = X.copy()
        X_tmp[:, 0] = v  # xpd: manual-importance-loop
        curve.append(est.predict(X_tmp).mean())
    return drops, curve


def leave_one_out(df, groups, features, est):
    for group in groups:  # xpd: manual-importance-loop
        cols = [c for c in features if c not in group]
        est.fit(df[cols], df["y"])


def impute_each(df, features, est):
    for col in features:
        rows = df[col].notna()
        others = [c for c in features if c != col]
        est.fit(df.loc[rows, others], df.loc[rows, col])


def bootstrap(est, n_boot):
    models = []
    for _ in range(n_boot):  # xpd: manual-bootstrap-loop
        idx = RNG.choice(len(Y), len(Y))
        models.append(clone(est).fit(X[idx], Y[idx]))
    return models


def per_group(df: pd.DataFrame, est):
    models = {}
    for key, part in df.groupby("g"):  # xpd: fit-per-group-loop
        models[key] = clone(est).fit(part[["x"]], part["y"])
    return models


def factory_and_candidates(X_val, y_val, make, candidates):
    by_depth = [make(d).fit(X, Y).score(X_val, y_val) for d in [2, 4, 8]]  # xpd: manual-param-sweep
    by_config = []
    for cfg in candidates:
        by_config.append(make(**cfg).fit(X, Y).score(X_val, y_val))  # xpd: manual-param-sweep
    by_family = [make(name).fit(X, Y).score(X_val, y_val) for name in ["ridge", "lasso"]]
    return by_depth, by_config, by_family


def quantiles():
    return [GradientBoostingRegressor(loss="quantile", alpha=q, random_state=0).fit(X, Y) for q in [0.1, 0.9]]  # xpd: manual-param-sweep
