# Keep scikit-lego fixes within the code they match

Status. Accepted.

`decay-without-sample-weight` uses estimator names because its unsupported cases were found by constructing the scikit-learn classifiers and regressors that take no constructor arguments and fitting them inside `DecayEstimator`. `deprecated-in-sklego` leaves the deprecated `allowed_*` properties manual because the warning points to private constants.

`pack.yml` requires the existing import for fixes that write a bare `FunctionTransformer`. Its fixes write no short module aliases. The pack omits package checks because cvxpy, umap-learn and formulaic serve only some estimators, and scikit-lego names the missing extra when it is needed.

Consequences. `dataset-frame-and-xy` leaves unpacking manual because the target column name and the unpacking are outside the match. `removed-in-sklego` leaves mixed `OutlierRemover` imports manual because moving the name requires a second import. `scorer-called-as-metric` keeps a `make_scorer` call with extra arguments manual because the scikit-lego scorer has nowhere to receive those arguments.

Evidence. See `rules/sklego/decay-without-sample-weight.yml`, `rules/sklego/deprecated-in-sklego.yml`, `rules/sklego/pack.yml`, `rules/sklego/dataset-frame-and-xy.yml`, `rules/sklego/removed-in-sklego.yml` and `rules/sklego/scorer-called-as-metric.yml`.
