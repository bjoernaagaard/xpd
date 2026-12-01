# Keep pymoo fixes tied to verified imports and versions

Status. Accepted.

`pack.yml` requires the existing NumPy import for fixes that write `np.`, and it maps bare constructor names such as `PBI` to the modules that define them. `ignored-problem-keyword` leaves the old `parallelization=` form manual because rewriting it needs `StarmapParallelization`, whose import path depends on the pymoo version. The pack omits package checks because pymoo brings its required dependencies and the optional packages serve individual features.

Consequences. `removed-in-pymoo` leaves factory calls manual when the string selects the replacement class. It also leaves mixed imports manual when a fix would have to split the statement. `decision-weights` leaves `PseudoWeights` manual because normalizing the weights requires the complete list and the rule matches a single number. `unread-history` is informational because another file can read the stored history.

Evidence. See `rules/pymoo/pack.yml`, `rules/pymoo/ignored-problem-keyword.yml`, `rules/pymoo/removed-in-pymoo.yml`, `rules/pymoo/decision-weights.yml` and `rules/pymoo/unread-history.yml`.
