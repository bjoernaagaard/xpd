Sorting or materializing an entire sequence or frame just to keep one element or a small slice performs unnecessary O(n log n) work or allocation.

## What the rule reports

Reports `sorted(x)[0]`, `sorted(x)[-1]`, `arr.sort()[0]` / `[-1]`, `arr.argsort()[0]` / `[-1]`, `arr.cumsum()[-1]`, `diff(...)[0]` / `[-1]`, pandas `df.sort_values(...).iloc[0]` / `.iloc[-1]`, pandas `df.sort_values(...).head(n)` / `.tail(n)` for literal non-negative row counts `<= 20` (defaulting to `5` when omitted), and equivalent JS/TS/Go/Rust sort-or-collect-then-index patterns.

## How to fix it

Replace `sorted(x)[0]` with `min(x)`, `sorted(x)[-1]` with `max(x)`, `argsort()[0]` / `[-1]` with `argmin()` / `argmax()`, `cumsum()[-1]` with `sum()`, and pandas `df.sort_values(col).head(n)` with `df.nsmallest(n, col)` (or `df.nlargest(n, col)` when `ascending=False`), or use iterator `.next()` / single-pass selection in JS, Go, or Rust.

`xpd check --fix --unsafe-fixes` rewrites pandas `df.sort_values(col, ascending=True|False).head(n)` to `df.nsmallest(n, col)` or `df.nlargest(n, col)` when the row count is a literal non-negative integer `<= 20` and `ascending` (if given) is a boolean literal. Check the result, because `nsmallest` and `nlargest` require numeric or orderable dtypes (they raise on text columns) and resolve ties with `keep="first"`.

Autofix declines `.tail(...)` rewrites and keeps a refactor brief instead: replacing `sort_values(...).tail(n)` with `nlargest` or `nsmallest` reverses row order for `n >= 2` and does not preserve tie selection or `NaN` placement under the default `na_position="last"`. Autofix also declines non-literal `ascending` expressions and extra `sort_values` options such as `key`, `na_position`, `ignore_index`, or `inplace`.
