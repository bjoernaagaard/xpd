"""Sample for scaled-target-without-inverse without an inverse transform in the module."""

import numpy as np
from sklearn.linear_model import Ridge


def log_target_without_inverse(X_train, y_train):
    y_log = np.log1p(y_train)  # xpd: scaled-target-without-inverse
    return Ridge().fit(X_train, y_log)
