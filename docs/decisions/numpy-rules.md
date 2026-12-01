# Limit NumPy rewrites to the matched expression

Status. Accepted.

`almost-equal-assert`, `file-roundtrip` and `mask-operator-precedence` check the local syntax before searching for imports or calls in the enclosing module. The order keeps a module-wide search off unrelated nodes. `builtin-on-array` uses calls known to return arrays as evidence because ast-grep cannot infer the type of an arbitrary argument. `result-discarded` treats the last module-level statement before the next cell marker or the end of the file as displayed, skipping ordinary comments in between. Its method patterns omit `tolist` and `transpose` because those calls can be made for display or to check that they run.

`dot-on-matrices`, `per-value-comprehension` and `removed-in-numpy-2` use a separate parenthesized replacement when the surrounding syntax would otherwise change how the new expression binds. `logaddexp`, `sum-of-products`, `vecdot` and `deprecated-in-numpy-2` restrict fixes that reuse an operand so they do not repeat calls. `matmul-diagonal` uses `einsum` because `vecdot` conjugates a complex first argument. `expm1-log1p`, `logaddexp` and `norm-by-hand` limit their diagnostic claims to the benefits shown by their probes. The stable exponential rewrites improve accuracy, and the norm rewrite reduces work without moving the overflow threshold.

Consequences. A fix stays manual when it needs another statement, as with `growth-in-loop` and the index and rank variants of `sort-then-select`. The same applies when the syntax leaves a choice open, such as an axis in `append-flattens`, a recurrence form in `recurrence-loop`, or sorted starting positions in `slice-fill-loop`. The pack declares `np` and bare testing functions such as `assert_allclose` so xpd can offer those fixes only where the corresponding imports exist.

Evidence. See the named rules under `rules/numpy/`, the cell helpers under `rules/numpy/utils/`, and `rules/numpy/pack.yml`.
