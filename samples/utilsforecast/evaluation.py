"""Positive and negative samples for UtilsForecast pack rules."""

from functools import partial

from utilsforecast.evaluation import evaluate
from utilsforecast.losses import mae, mase


def evaluate_forecasts(forecasts, train):
    bad = evaluate(forecasts, [mae, partial(mase, seasonality=7)])  # xpd: mase-without-train-df
    good = evaluate(forecasts, metrics=[partial(mase, seasonality=7)], train_df=train)
    good_mae = evaluate(forecasts, metrics=[mae])
    return bad, good, good_mae
