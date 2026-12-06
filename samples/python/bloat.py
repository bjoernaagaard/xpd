import pandas as pd


def build_features(base: pd.DataFrame) -> pd.DataFrame:  # xpd: repeated-block
    north_net = base["north_import"] - base["north_export"]
    north_total = base["north_import"] + base["north_export"]
    north_residual = base["north_load"] - base["north_wind"] - base["north_solar"]
    north_share = base["north_wind"] / base["north_load"]
    north_ramp = base["north_load"].diff()
    north_lag = base["north_load"].shift(24)
    north_roll = base["north_load"].rolling(24).mean()
    north_peak = base["north_load"].rolling(24).max()

    south_net = base["south_import"] - base["south_export"]
    south_total = base["south_import"] + base["south_export"]
    south_residual = base["south_load"] - base["south_wind"] - base["south_solar"]
    south_share = base["south_wind"] / base["south_load"]
    south_ramp = base["south_load"].diff()
    south_lag = base["south_load"].shift(24)
    south_roll = base["south_load"].rolling(24).mean()
    south_peak = base["south_load"].rolling(24).max()

    east_net = base["east_import"] - base["east_export"]
    east_total = base["east_import"] + base["east_export"]
    east_residual = base["east_load"] - base["east_wind"] - base["east_solar"]
    east_share = base["east_wind"] / base["east_load"]
    east_ramp = base["east_load"].diff()
    east_lag = base["east_load"].shift(24)
    east_roll = base["east_load"].rolling(24).mean()
    east_peak = base["east_load"].rolling(24).max()

    west_net = base["west_import"] - base["west_export"]
    west_total = base["west_import"] + base["west_export"]
    west_residual = base["west_load"] - base["west_wind"] - base["west_solar"]
    west_share = base["west_wind"] / base["west_load"]
    west_ramp = base["west_load"].diff()
    west_lag = base["west_load"].shift(24)
    west_roll = base["west_load"].rolling(24).mean()
    west_peak = base["west_load"].rolling(24).max()

    return base.assign(  # xpd: assign-echo-keywords
        north_net=north_net,
        north_total=north_total,
        north_residual=north_residual,
        north_share=north_share,
        north_ramp=north_ramp,
        north_lag=north_lag,
        north_roll=north_roll,
        north_peak=north_peak,
        south_net=south_net,
        south_total=south_total,
        south_residual=south_residual,
        south_share=south_share,
        south_ramp=south_ramp,
        south_lag=south_lag,
        south_roll=south_roll,
        south_peak=south_peak,
        east_net=east_net,
        east_total=east_total,
        east_residual=east_residual,
        east_share=east_share,
        east_ramp=east_ramp,
        east_lag=east_lag,
        east_roll=east_roll,
        east_peak=east_peak,
        west_net=west_net,
        west_total=west_total,
        west_residual=west_residual,
        west_share=west_share,
        west_ramp=west_ramp,
        west_lag=west_lag,
        west_roll=west_roll,
        west_peak=west_peak,
    )


def epoch_ns(index: pd.DatetimeIndex) -> pd.Index:
    return pd.Index(index.asi8)


def epoch_view(stamps: pd.Series) -> pd.Series:
    return stamps.view("int64")


async def load_wind_forecast(client, start: pd.Timestamp, end: pd.Timestamp) -> pd.DataFrame:  # xpd: look-alike-definition
    cached = await client.cache_get("wind_forecast", start, end)
    if cached is not None:
        return cached
    rows = await client.fetch("wind_forecast", start=start, end=end)
    frame = pd.DataFrame.from_records(rows).set_index("timestamp").sort_index()
    await client.cache_put("wind_forecast", start, end, frame)
    return frame


async def load_solar_forecast(client, start: pd.Timestamp, end: pd.Timestamp) -> pd.DataFrame:
    cached = await client.cache_get("solar_forecast", start, end)
    if cached is not None:
        return cached
    rows = await client.fetch("solar_forecast", start=start, end=end)
    frame = pd.DataFrame.from_records(rows).set_index("timestamp").sort_index()
    await client.cache_put("solar_forecast", start, end, frame)
    return frame


def record_region_totals(sink: dict[str, int], values: dict[str, int]) -> dict[str, int]:  # xpd: repeated-block
    raw = values.get("north_in", 0)
    sink["north_out"] = raw * 2
    raw = values.get("south_in", 0)
    sink["south_out"] = raw * 2
    raw = values.get("east_in", 0)
    sink["east_out"] = raw * 2
    return sink
