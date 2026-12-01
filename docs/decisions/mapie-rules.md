# Bind MAPIE calls before tracing their input rows

Status. Accepted.

`coverage-on-seen-rows` binds the model and row variables before searching earlier statements. An ast-grep object with `any` beside `inside` runs the search too early. `calibrate-on-training-rows` checks for reassignment between training and calibration explicitly because `stopBy` cannot see the captured row variable.

Consequences. `removed-in-mapie` leaves removed class imports manual when the replacement depends on `cv` or requires changes to constructor, fit and predict calls. A fix that writes `np.` requires the existing NumPy alias. `quantile-estimator-loss` leaves LightGBM manual because it needs a quantile level and leaves positional scikit-learn calls manual because they may already pass the loss. `deprecated-in-mapie` leaves adaptation manual because it needs a separate `adapt_conformal_inference` call.

Evidence. See `rules/mapie/coverage-on-seen-rows.yml`, `rules/mapie/calibrate-on-training-rows.yml`, `rules/mapie/removed-in-mapie.yml`, `rules/mapie/quantile-estimator-loss.yml`, `rules/mapie/deprecated-in-mapie.yml` and `rules/mapie/pack.yml`.
