import pandas as pd

REGIONS = ("north", "south", "east", "west")


def region_features(base: pd.DataFrame, region: str) -> dict[str, pd.Series]:
    load = base[f"{region}_load"]
    return {
        f"{region}_net": base[f"{region}_import"] - base[f"{region}_export"],
        f"{region}_total": base[f"{region}_import"] + base[f"{region}_export"],
        f"{region}_residual": load - base[f"{region}_wind"] - base[f"{region}_solar"],
        f"{region}_share": base[f"{region}_wind"] / load,
        f"{region}_ramp": load.diff(),
        f"{region}_lag": load.shift(24),
        f"{region}_roll": load.rolling(24).mean(),
        f"{region}_peak": load.rolling(24).max(),
    }


def build_features(base: pd.DataFrame) -> pd.DataFrame:
    derived: dict[str, pd.Series] = {}
    for region in REGIONS:
        derived |= region_features(base, region)
    return pd.concat([base, pd.DataFrame(derived, index=base.index)], axis=1, join="inner")
