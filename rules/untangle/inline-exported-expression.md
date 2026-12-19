An expression that recomputes a formula the package already exports drifts from it. When the exported function gains a guard, a dtype or a sign fix, the inline copy keeps the old arithmetic.

## What the rule reports

A formula is the final `return` of a public module-level function in a production Python file. The function's other statements may only be a docstring, assignments, bare expressions, and `if` blocks without `else` that end in `raise` or `return`. Locals assigned once are substituted back into the returned expression, and the parameters match any expression used the same way at every place.

Formulas and the expressions of every production function are compared after this normalization:

- no-op wrappers are removed: `np.asarray`, `np.asanyarray`, `np.array`, `np.ascontiguousarray` and `float` with one positional argument, `.item()`, and a plain-name validator call such as `finite_float_array(load, "load")` whose other positional arguments are strings;
- `np.sum(x)` and `x.sum()` are the same, as are `mean`, `prod`, `max` and `min`;
- `+`/`-` chains become one unordered signed sum, and `*`/`/` chains one unordered product, so `a - (b + c)` equals `a - c - b`;
- the two arguments of `np.maximum`, `np.minimum`, `np.fmax` and `np.fmin` match in any order.

An expression is reported when it equals a formula from a module in the same top-level package, or when it is a sum or product that contains all the terms of a formula's sum or product. For example, with `capture_price(price, generation)` returning `np.vdot(p, q) / np.sum(q)` after coercion, `np.vdot(p_arr, g_arr).item() / total_gen / mean_price` is reported with the suggestion `capture_price(prices, generation)`.

A parameter usually matches a name, attribute, subscript or literal. It matches a call when the expression is the whole return of another formula function in the same subpackage. It matches any compound expression, such as `volatility * volatility * maturity`, when the formula comes from the same subpackage and one of these holds:

- the two functions share a word in their names or docstrings, leaving out common words such as `the`, `value` or `mean`;
- the expression is the whole return of a formula function in the formula's own module, and that function's name or docstring shares a word with the formula's parameter names.

So `black76_call` returning `lognormal_option(forward, strike, volatility * volatility * maturity, "call", ...)` is reported as `black_call_on_future(forward, strike, volatility * volatility * maturity, rate, maturity)`. A sign or reciprocal that normalization makes of a name, such as `-alpha` standing in for `alpha`, never counts as a compound match.

A formula needs at least two operations and two parameters, and to match by shape it must name at least two distinct operations in its own subpackage (three across subpackages). A formula built only from parameters and operators, such as `load - wind - solar`, matches only where the same names appear and is never paired with another function by shape alone. A function's own body is never reported against its own formula. Two public functions with the same formula are reported once as a pair when the formula names enough distinct operations for their distance. If they already match before normalization, `untangle/duplicate-definition` reports them instead. Pairs that compute the same arithmetic for different quantities, such as mirrored supply and demand conditions, stay reported unless `[tool.xpd.untangle] allowed-duplicates` lists both functions in one entry.

## How to fix it

`xpd check --fix --unsafe-fixes` writes the suggested call over an inline copy and adds `from <module> import <function>`. A copy inside a longer sum or product keeps its other terms, such as `capture_price(prices, generation) / mean_price`. The fix is unsafe because the exported function may validate, coerce or return a different type than the inline arithmetic.

A copy keeps the `RefactorBrief` and gets no automatic edit in these cases:

- the file binds the function's name to something else, or the function's module imports its own project;
- the function sits behind an `__all__` facade that the site is outside of;
- a site in the same module runs before the `def`;
- the statement holds a comment;
- the other terms of the sum or product come from a local that the site no longer spells;
- the call would read a name that the site function rebinds.

For a pair, keep one function and make the other call it, or list both in `allowed-duplicates`. Run `xpd check --plan --format json` for the structured `RefactorBrief`.
