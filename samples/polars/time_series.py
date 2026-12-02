import polars as pl


def unregularized_time_lags(df: pl.DataFrame) -> pl.DataFrame:  # xpd: look-alike-definition
    return df.sort("timestamp").with_columns(
        lag=pl.col("y").shift(1),  # xpd: polars-row-lag-on-time-series
        avg=pl.col("y").rolling_mean(7),  # xpd: polars-row-lag-on-time-series
        delta=pl.col("y").diff(1),  # xpd: polars-row-lag-on-time-series
    )


def regularized_time_lags(df: pl.DataFrame) -> pl.DataFrame:
    return (
        df.sort("timestamp")
        .upsample(time_column="timestamp", every="1d")
        .with_columns(
            lag=pl.col("y").shift(1),
            avg=pl.col("y").rolling_mean(7),
        )
    )


def calendar_rolling_by(df: pl.DataFrame) -> pl.DataFrame:
    return df.sort("timestamp").with_columns(
        avg=pl.col("y").rolling_mean_by("timestamp", window_size="7d"),
    )


def non_time_lags(df: pl.DataFrame) -> pl.DataFrame:
    return df.sort("id").with_columns(
        lag=pl.col("x").shift(1),
        avg=pl.col("x").rolling_mean(3),
    )
