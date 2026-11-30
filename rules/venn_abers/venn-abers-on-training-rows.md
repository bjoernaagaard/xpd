Venn-Abers probability calibration relies on exchangeability between the calibration rows and test rows. Passing in-sample training probabilities (`p_train`, `p_fit`) to `VennAbers().fit()`, `VennAbersCalibrator().predict_proba(p_cal=...)`, or `calc_p0p1()` fits isotonic regression on overconfident training predictions and destroys calibration guarantees.

```diff lang="python"
-va = VennAbers().fit(p_train, y_train)
+va = VennAbers().fit(p_cal, y_cal)
 p_prime, p0_p1 = va.predict_proba(p_test)
```

## What the rule reports

Calls to `VennAbers.fit(...)`, `VennAbersCalibrator.predict_proba(p_cal=...)`, `VennAbersCalibrator.predict(p_cal=...)`, or `calc_p0p1(...)` receiving a training-named probability array (`p_train`, `probs_train`, `p_fit`, etc.).

## How to fix it

Split training data into proper-training and calibration partitions (`X_train_proper, X_cal`), fit the base classifier on `X_train_proper`, predict `p_cal = clf.predict_proba(X_cal)`, and calibrate on `(p_cal, y_cal)` (or use `VennAbersCalibrator(estimator=clf, inductive=False, n_splits=5, random_state=0)`).
