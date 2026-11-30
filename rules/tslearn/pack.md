# tslearn

The tslearn pack checks DTW/Soft-DTW warping constraints, Soft-DTW smoothing parameters, time-series clustering (`TimeSeriesKMeans`, `KShape`, `KernelKMeans`, `TimeSeriesDBSCAN`), and time-series preprocessing (`TimeSeriesScalerMinMax`, `TimeSeriesScalerMeanVariance`, `TimeSeriesImputer`) against [tslearn 0.10](https://tslearn.readthedocs.io/) on files that import `tslearn`.

## Metrics and warping constraints

- dtw-conflicting-constraints
- dtw-mismatched-constraint
- soft-dtw-negative-gamma

## Clustering

- kmeans-unseeded-random-state
- kmeans-metric-params-mismatch
- dbscan-unnormalized-softdtw

## Preprocessing

- scaler-inverse-per-timeseries
- imputer-constant-missing-value
