"""Negative samples that must not trigger any tslearn pack rule."""

from tslearn.clustering import KernelKMeans, KShape, TimeSeriesDBSCAN, TimeSeriesKMeans
from tslearn.metrics import cdist_dtw, cdist_soft_dtw_normalized, dtw, dtw_path, soft_dtw_normalized
from tslearn.neighbors import KNeighborsTimeSeries, KNeighborsTimeSeriesRegressor
from tslearn.preprocessing import (
    TimeSeriesImputer,
    TimeSeriesResampler,
    TimeSeriesScalerMeanVariance,
    TimeSeriesScalerMinMax,
)


def good_tslearn(s1, s2, X_train, y_train, X_query):
    d1 = dtw(s1, s2, global_constraint="sakoe_chiba", sakoe_chiba_radius=2)
    path, d2 = dtw_path(s1, s2, global_constraint="itakura", itakura_max_slope=2.0)
    dm = cdist_dtw(X_train, sakoe_chiba_radius=2)
    d3 = soft_dtw_normalized(s1, s2, gamma=0.5)
    dm_soft = cdist_soft_dtw_normalized(X_train, gamma=0.0)

    km_dtw = TimeSeriesKMeans(
        n_clusters=3,
        metric="dtw",
        metric_params={"global_constraint": "sakoe_chiba", "sakoe_chiba_radius": 2},
        random_state=0,
    )
    km_sdtw = TimeSeriesKMeans(
        n_clusters=3,
        metric="softdtw",
        metric_params={"gamma": 0.5},
        random_state=0,
    )
    ks = KShape(n_clusters=3, random_state=0)
    kkm = KernelKMeans(n_clusters=3, kernel="gak", random_state=0)
    db = TimeSeriesDBSCAN(eps=2.0, min_ts=3, metric="softdtw_normalized")

    knn = KNeighborsTimeSeries(n_neighbors=5, metric="dtw").fit(X_train)
    knn_reg = KNeighborsTimeSeriesRegressor(n_neighbors=5, metric="dtw").fit(X_train, y_train)
    resampler = TimeSeriesResampler(sz=24)

    scaler = TimeSeriesScalerMeanVariance(per_timeseries=False).fit(X_train)
    scaled = scaler.transform(X_query)
    restored = scaler.inverse_transform(scaled)
    mm_restored = TimeSeriesScalerMinMax(per_timeseries=False).fit(X_train).inverse_transform(scaled)

    imp_const = TimeSeriesImputer(method="constant", value=0.0)
    imp_lin = TimeSeriesImputer(method="linear")
    return (
        d1,
        path,
        d2,
        dm,
        d3,
        dm_soft,
        km_dtw,
        km_sdtw,
        ks,
        kkm,
        db,
        knn,
        knn_reg,
        resampler,
        restored,
        mm_restored,
        imp_const,
        imp_lin,
    )
