"""Positive samples that trigger every tslearn pack rule."""

from tslearn.clustering import KernelKMeans, KShape, TimeSeriesDBSCAN, TimeSeriesKMeans
from tslearn.metrics import cdist_dtw, cdist_soft_dtw, dtw, soft_dtw, soft_dtw_normalized
from tslearn.preprocessing import (
    TimeSeriesImputer,
    TimeSeriesScalerMeanVariance,
    TimeSeriesScalerMinMax,
)


def bad_tslearn(s1, s2, X_train, X_scaled):
    d1 = dtw(s1, s2, sakoe_chiba_radius=2, itakura_max_slope=2.0)  # xpd: dtw-conflicting-constraints
    d2 = cdist_dtw(X_train, global_constraint=None, sakoe_chiba_radius=1, itakura_max_slope=2.0)  # xpd: dtw-conflicting-constraints
    d3 = dtw(s1, s2, global_constraint="itakura", sakoe_chiba_radius=2)  # xpd: dtw-mismatched-constraint
    d4 = soft_dtw(s1, s2, global_constraint="sakoe_chiba", itakura_max_slope=1.5)  # xpd: dtw-mismatched-constraint
    d5 = soft_dtw_normalized(s1, s2, gamma=-1.0)  # xpd: soft-dtw-negative-gamma
    d6 = cdist_soft_dtw(X_train, gamma=-0.5)  # xpd: soft-dtw-negative-gamma

    km_unseeded = TimeSeriesKMeans(n_clusters=3, metric="dtw")  # xpd: kmeans-unseeded-random-state
    ks_unseeded = KShape(n_clusters=3)  # xpd: kmeans-unseeded-random-state
    kkm_unseeded = KernelKMeans(n_clusters=3)  # xpd: kmeans-unseeded-random-state

    km_dtw_gamma = TimeSeriesKMeans(  # xpd: kmeans-metric-params-mismatch
        n_clusters=3,
        metric="dtw",
        metric_params={"gamma": 0.5},
        random_state=0,
    )
    km_euc_params = TimeSeriesKMeans(  # xpd: kmeans-metric-params-mismatch
        n_clusters=3,
        metric_params={"sakoe_chiba_radius": 2},
        random_state=0,
    )
    db_softdtw = TimeSeriesDBSCAN(eps=2.0, min_ts=3, metric="softdtw")  # xpd: dbscan-unnormalized-softdtw

    scaler = TimeSeriesScalerMeanVariance().fit(X_train)
    restored = scaler.inverse_transform(X_scaled)  # xpd: scaler-inverse-per-timeseries
    restored_chained = TimeSeriesScalerMinMax().fit(X_train).inverse_transform(X_scaled)  # xpd: scaler-inverse-per-timeseries

    imp_kw = TimeSeriesImputer(method="constant")  # xpd: imputer-constant-missing-value
    imp_pos = TimeSeriesImputer("constant")  # xpd: imputer-constant-missing-value
    return (
        d1,
        d2,
        d3,
        d4,
        d5,
        d6,
        km_unseeded,
        ks_unseeded,
        kkm_unseeded,
        km_dtw_gamma,
        km_euc_params,
        db_softdtw,
        restored,
        restored_chained,
        imp_kw,
        imp_pos,
    )
