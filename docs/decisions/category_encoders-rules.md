# Resolve shared encoder names before reporting

Status. Accepted.

`cols-left-to-dtype`, `invalid-handle-option`, `sklearn-ships-encoder` and the target encoder checks distinguish category_encoders classes from scikit-learn classes of the same name. Conflicting imports make the binding uncertain. `encode-before-split` covers the bare category_encoders `TargetEncoder` form that scikit-learn's leakage rules leave alone because scikit-learn cross-fits in `fit_transform`.

`removed-in-category-encoders` binds the frame in its drop pattern before searching the file for assignments to that frame. `transform-with-test-target` puts its keyword form first because ast-grep keeps the first matching branch.

Consequences. The intercept-column migration stays manual because the drop can name other columns. The pack omits a statsmodels package check because only `GLMMEncoder` needs it and package checks cannot distinguish which encoder a project uses.

Evidence. See `rules/category_encoders/encode-before-split.yml`, `rules/category_encoders/sklearn-ships-encoder.yml`, `rules/category_encoders/removed-in-category-encoders.yml`, `rules/category_encoders/transform-with-test-target.yml` and `rules/category_encoders/pack.yml`.
