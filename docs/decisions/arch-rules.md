# Follow arch model bindings and keep rewrites in the matched call

Status. Accepted.

`analytic-forecast-horizon` follows a model from its constructor to a fit result. An assignment to the model's `.volatility` invalidates the settings supplied at construction. `unscaled-returns` stops at the first argument list to inspect the method chain that produces the series and leave values passed through helpers alone.

`reindex-is-default` removes the comma before the argument when the two are adjacent. It rebuilds the argument list when the keyword comes first or follows a comment, so the fix leaves valid Python in both cases. The pack omits aliases because its fixes write no short module names. It omits package checks because plotting is optional and arch wheels include the compiled recursions.

Consequences. `arch-rejected-number` can add a missing `o` for NGARCH at the matched `vol` keyword. An explicit `o=0` is manual because it is outside that match. `removed-in-arch` leaves removed `seed()` calls manual because `seed=` belongs on the constructor.

Evidence. See `rules/arch/analytic-forecast-horizon.yml`, `rules/arch/unscaled-returns.yml`, `rules/arch/reindex-is-default.yml`, `rules/arch/pack.yml`, `rules/arch/arch-rejected-number.yml` and `rules/arch/removed-in-arch.yml`.
