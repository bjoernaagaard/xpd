# Keep scikit-learn rules specific to the call they diagnose

Status. Accepted.

In `metadata-routing`, `missing-random-state`, `pipeline-step-form` and the API migration
rules, a check of the call name or keyword comes before a search of the whole module for an
import, seed or routing setting. Ast-grep evaluates `constraints` after the match, so putting
the cheap check there would run the module search for unrelated calls. In `cross-val-score-per-metric`
and `predict-per-row`, `all` binds names before a later test reads them. Where two `any`
branches overlap, the more specific form comes first because the first match wins. This applies
to the subscript assignment in `fit-before-split` and to overlapping row forms in `predict-per-row`.

For removed APIs, the historical comparison classified a fix as safe when both forms ran on
the same release and returned the same imported object or equivalent results and fitted
attributes. For example, scikit-learn 0.22.2 with joblib 0.14.1 re-exported some of the same
objects, while the two module objects differed. Comparisons in 1.3.2 covered `sparse_output`,
`estimator` and `metric`, those in 1.6.1 covered `max_iter` on TSNE and `store_cv_results`, and
those in 1.7.2 and 1.8.0 covered `ensure_all_finite` and the integer `alphas` form, respectively.
For metric APIs, comparisons in 1.4.2 covered the default clipping from `eps="auto"`, those in
1.5.2 covered the squared-error and scorer changes, and those in 1.8.0 covered display keyword
renames and the move to `curve_kwargs`. A numerical `eps` can set a different clipping bound,
and `from_cv_results` accepted no direct matplotlib keywords in 1.7.2 or 1.8.0. Those fixes
are unsafe.

Consequences. A whole-call edit for `n_alphas`, `multi_class="ovr"` or `cv="prefit"` requires
the keyword on the call's first line, where the diagnostic is anchored. Repairs stay manual
when the needed edit is in another statement or depends on a value the call does not show.
This covers moving a fit past a split, combining two cross-validation calls, adding a metadata
request, and choosing a splitter for a target whose type is unknown.

Evidence. See the named rules under `rules/sklearn/`, including `deprecated-in-sklearn.yml`,
`removed-in-sklearn.yml` and `removed-metric-api.yml`.
