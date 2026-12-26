"""Clean forecasting samples exercising valid LagFeatures and WindowFeatures periods."""

from feature_engine.timeseries.forecasting import LagFeatures, WindowFeatures


def valid_forecasting_periods(extra_lags: list[int]):
    negated_offset = -7
    scalar_lag = LagFeatures(variables=["sales"], periods=2)
    multi_lag = LagFeatures(variables=["sales"], periods=[1, 3, 7])
    dynamic_scalar_lag = LagFeatures(variables=["sales"], periods=-negated_offset)
    dynamic_list_lag = LagFeatures(variables=["sales"], periods=[-negated_offset, 3])
    splatted_lag = LagFeatures(variables=["sales"], periods=[1, *extra_lags])
    freq_lag = LagFeatures(variables=["sales"], freq="1D")
    scalar_window = WindowFeatures(variables=["sales"], window=7, periods=2)
    dynamic_window = WindowFeatures(variables=["sales"], window=7, periods=-negated_offset)
    freq_window = WindowFeatures(variables=["sales"], window=7, freq="1D")
    return (
        scalar_lag,
        multi_lag,
        dynamic_scalar_lag,
        dynamic_list_lag,
        splatted_lag,
        freq_lag,
        scalar_window,
        dynamic_window,
        freq_window,
    )
