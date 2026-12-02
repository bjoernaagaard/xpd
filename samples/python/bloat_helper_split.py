import pandas as pd


def north_features(base: pd.DataFrame) -> dict[str, pd.Series]:  # xpd: look-alike-definition
    return {
        "north_net": base["north_import"] - base["north_export"],
        "north_total": base["north_import"] + base["north_export"],
        "north_residual": base["north_load"] - base["north_wind"] - base["north_solar"],
        "north_share": base["north_wind"] / base["north_load"],
        "north_ramp": base["north_load"].diff(),
        "north_lag": base["north_load"].shift(24),
        "north_roll": base["north_load"].rolling(24).mean(),
        "north_peak": base["north_load"].rolling(24).max(),
    }


def south_features(base: pd.DataFrame) -> dict[str, pd.Series]:
    return {
        "south_net": base["south_import"] - base["south_export"],
        "south_total": base["south_import"] + base["south_export"],
        "south_residual": base["south_load"] - base["south_wind"] - base["south_solar"],
        "south_share": base["south_wind"] / base["south_load"],
        "south_ramp": base["south_load"].diff(),
        "south_lag": base["south_load"].shift(24),
        "south_roll": base["south_load"].rolling(24).mean(),
        "south_peak": base["south_load"].rolling(24).max(),
    }


def east_features(base: pd.DataFrame) -> dict[str, pd.Series]:
    return {
        "east_net": base["east_import"] - base["east_export"],
        "east_total": base["east_import"] + base["east_export"],
        "east_residual": base["east_load"] - base["east_wind"] - base["east_solar"],
        "east_share": base["east_wind"] / base["east_load"],
        "east_ramp": base["east_load"].diff(),
        "east_lag": base["east_load"].shift(24),
        "east_roll": base["east_load"].rolling(24).mean(),
        "east_peak": base["east_load"].rolling(24).max(),
    }


def west_features(base: pd.DataFrame) -> dict[str, pd.Series]:
    return {
        "west_net": base["west_import"] - base["west_export"],
        "west_total": base["west_import"] + base["west_export"],
        "west_residual": base["west_load"] - base["west_wind"] - base["west_solar"],
        "west_share": base["west_wind"] / base["west_load"],
        "west_ramp": base["west_load"].diff(),
        "west_lag": base["west_load"].shift(24),
        "west_roll": base["west_load"].rolling(24).mean(),
        "west_peak": base["west_load"].rolling(24).max(),
    }


def build_features(base: pd.DataFrame) -> pd.DataFrame:
    derived: dict[str, pd.Series] = {}
    derived |= north_features(base)
    derived |= south_features(base)
    derived |= east_features(base)
    derived |= west_features(base)
    return base.assign(**derived)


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
