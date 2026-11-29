"""A quantile loop in a file that imports only xgboost, which the scikit-learn pack also runs on.

A line that xpd reports ends with a comment that names the rule. Each function returns what the
code computes.
"""

import xgboost as xgb


def per_quantile(X, y):
    return [xgb.XGBRegressor(objective="reg:quantileerror", quantile_alpha=q).fit(X, y) for q in [0.1, 0.5, 0.9]]  # xpd: manual-param-sweep

