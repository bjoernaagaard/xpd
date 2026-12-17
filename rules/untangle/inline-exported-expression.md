An expression that recomputes a formula the package already exports drifts from it. When the exported function gains a guard, a dtype or a sign fix, the inline copy keeps the old arithmetic.

## What the rule reports

A formula is the final `return` of a public module-level function in a production Python file. The function's other statements may only be a docstring, assignments, bare expressions, and `if` blocks without `else` that end in `raise` or `return`. Locals assigned once are substituted back into the returned expression, and the parameters match any expression used the same way at every place.

Formulas and the expressions of every production function are compared after this normalization:

- no-op wrappers are removed: `np.asarray`, `np.asanyarray`, `np.array`, `np.ascontiguousarray` and `float` with one positional argument, `.item()`, and a plain-name validator call such as `finite_float_array(load, "load")` whose other positional arguments are strings;
- `np.sum(x)` and `x.sum()` are the same, as are `mean`, `prod`, `max` and `min`;
- `+`/`-` chains become one unordered signed sum, and `*`/`/` chains one unordered product, so `a - (b + c)` equals `a - c - b`;
- the two arguments of `np.maximum`, `np.minimum`, `np.fmax` and `np.fmin` match in any order.

An expression is reported when it equals a formula from a module in the same top-level package, or when it is a sum or product that contains all the terms of a formula's sum or product. For example, with `capture_price(price, generation)` returning `np.vdot(p, q) / np.sum(q)` after coercion, `np.vdot(p_arr, g_arr).item() / total_gen / mean_price` is reported with the suggestion `capture_price(prices, generation)`.

A formula needs at least two operations and two parameters. A formula built only from parameters and operators, such as `load - wind - solar`, matches only where the same names appear. A function's own body is never reported against its own formula. Two public functions with the same formula are reported once as a pair when the formula names two distinct operations, or, when it is built only from operators, when both are in one module. If they already match before normalization, `untangle/duplicate-definition` reports them instead.

## How to fix it

Replace the expression, or the matching terms, with the call the message suggests, and import the function from the module it names. For a pair, keep one function and make the other call it, or remove it. Run `xpd check --plan --format json` for the structured `RefactorBrief`.
