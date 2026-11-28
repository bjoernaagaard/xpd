"""Positive and negative samples for scikit-lego MonotonicSplineTransformer and IntervalEncoder."""

from sklearn.linear_model import Lasso, LinearRegression, Ridge
from sklearn.pipeline import Pipeline, make_pipeline
from sklego.preprocessing import IntervalEncoder, MonotonicSplineTransformer


def monotonic_splines():
    bad_ridge = make_pipeline(MonotonicSplineTransformer(n_knots=5), Ridge(alpha=1.0))  # xpd: monotonic-spline-without-positive
    bad_pipe = Pipeline([("spline", MonotonicSplineTransformer()), ("reg", LinearRegression())])  # xpd: monotonic-spline-without-positive
    bad_lasso = make_pipeline(MonotonicSplineTransformer(), Lasso(alpha=0.1))  # xpd: monotonic-spline-without-positive
    good_ridge = make_pipeline(MonotonicSplineTransformer(n_knots=5), Ridge(alpha=1.0, positive=True))
    good_lasso = make_pipeline(MonotonicSplineTransformer(), Lasso(alpha=0.1, positive=True))
    return bad_ridge, bad_pipe, bad_lasso, good_ridge, good_lasso


def interval_encoders():
    bad_ignored = IntervalEncoder(n_chunks=8, span=0.5, method="increasing")  # xpd: interval-encoder-ignored-span
    bad_ignored_dec = IntervalEncoder(8, 0.5, "decreasing")  # xpd: interval-encoder-ignored-span
    bad_span_hi = IntervalEncoder(n_chunks=8, span=1.5, method="normal")  # xpd: interval-encoder-ignored-span
    bad_span_zero = IntervalEncoder(n_chunks=8, span=0, method="normal")  # xpd: interval-encoder-ignored-span
    good_inc = IntervalEncoder(n_chunks=8, method="increasing")
    good_norm = IntervalEncoder(n_chunks=8, span=0.5, method="normal")
    return bad_ignored, bad_ignored_dec, bad_span_hi, bad_span_zero, good_inc, good_norm
