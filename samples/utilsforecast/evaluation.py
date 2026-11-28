"""Positive and negative samples for UtilsForecast pack rules."""

from functools import partial

from utilsforecast.evaluation import evaluate
from utilsforecast.feature_engineering import future_exog_to_historic
from utilsforecast.losses import mae, mase


def evaluate_forecasts(forecasts, train):
    bad = evaluate(forecasts, [mae, partial(mase, seasonality=7)])  # xpd: mase-without-train-df
    good = evaluate(forecasts, metrics=[partial(mase, seasonality=7)], train_df=train)
    good_mae = evaluate(forecasts, metrics=[mae])
    return bad, good, good_mae


def historic_exog(df):
    bad_default = future_exog_to_historic(df, freq="D", features=["temp"])  # xpd: future-exog-zero-horizon
    bad_zero = future_exog_to_historic(df, freq="D", features=["temp"], h=0)  # xpd: future-exog-zero-horizon
    good = future_exog_to_historic(df, freq="D", features=["temp"], h=7)
    good_pos = future_exog_to_historic(df, "D", ["temp"], 7)
    return bad_default, bad_zero, good, good_pos
