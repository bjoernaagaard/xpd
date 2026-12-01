# Keep pandas rule fixes within the code they match

Status. Accepted.

`apply-arithmetic` and `apply-comparison` wrap a replacement expression when the original call is an operand, an attribute receiver or a subscript receiver. This preserves the grouping of the surrounding expression. `date-range-slice`, `date-range-then-localize` and `to-datetime-then-localize` add a keyword after the last argument, so they exclude a call with a trailing comma or comment. Rules that rebuild an argument list, such as `inplace-on-column`, `no-inplace` and `plot-kind-argument`, join the arguments they kept and trim the final separator. This transform drops intervening comments. `multiindex-from-tuples` needs separate patterns for one argument and for additional arguments because ast-grep does not match the one-argument form with a comma before a variadic capture.

`chained-assignment` uses `dict-name` to avoid treating a dictionary of frames as a frame. The utility shares the searched identifier between binding checks with YAML anchors because an ast-grep utility invoked with `matches` has its own metavariables. The ladder rules share a stop condition that skips ordinary comments and stops at cell markers. The NumPy, pandas and Python cell marker utilities use the same markers, drawn from VS Code's default cell marker pattern.

Consequences. A rewrite stays manual when it must join separate statements or choose a result the code does not specify. For example, `merge-indicator-anti-join` needs to change the earlier merge, `rename-after-agg` needs to pair each rename with its original aggregation key, and `mixed-offsets-without-utc` cannot choose a local timezone from the offsets. `groupby-apply-reads-key` cannot substitute the group name automatically because multiple keys make it a tuple and the original column had one value per row. `day-frequency-with-time-zone` cannot multiply a captured day count by 24 in its ast-grep transform.

Evidence. See the named rules under `rules/pandas/` and the helpers `rules/pandas/utils/dict-name.yml`, `rules/pandas/utils/ladder-end.yml` and `rules/pandas/utils/cell-marker.yml`.
