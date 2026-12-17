A condition that repeats a project's own predicate drifts from it. When the helper gains a case, such as rejecting `bool` or accepting `np.integer`, the inline copies keep the old test. The same holds for a function that repeats the checks of a project validator.

## What the rule reports

A helper is a module-level function in a production Python file whose body, after its docstring, is a single `return` of an `and`/`or`/`not` expression with at least two operands that reads a parameter. The rule reports every other `and`/`or`/`not` expression in a production file that equals the helper's expression, or its negation, once parentheses are dropped, chains flattened, `not` pushed inward and single comparisons flipped. Chain operands match in any order, and the helper's parameters match any expression used the same way at every place. A longer chain also matches when it contains all the operands of the helper.

For example, with `integer_scalar(value)` returning `isinstance(value, (int, np.integer)) and not isinstance(value, bool)`, the test `isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1` is reported with the suggestion `not integer_scalar(n) or n < 1`.

The rule skips the helper's own body and the whole return value of another one-return function, which `untangle/duplicate-definition` reports instead. When several helpers have the same expression, the message names a public one with the shortest module path.

## Validators with several statements

A validator that converts its input and raises on bad values has no single expression to match. List such validators by dotted name to have the rule match them by the checks they make:

```toml
[tool.xpd.untangle]
preferred-helpers = [
  "skcom._finite_arrays.nonempty_finite_real_array",
  "skcom._finite_arrays.finite_real_vector",
]
```

For each parameter of each function and method, the rule follows the value through `np.asarray` or `np.array` and through names assigned from calls that take it. It collects each `or` operand of an `if` test whose block ends in `raise`, and adds the checks of each project function the value is passed to. `x.size == 0` counts as `not x.size`, and `np.all(e)` counts as `e.all()`. A function is reported when it checks one parameter with every check of a listed validator, for example:

```python
def risk_array(values):
    array = np.asarray(values)
    if array.dtype.kind not in "iuf":
        raise ValueError("Risk backtest inputs must be real numbers")
    if not array.size or not np.isfinite(array).all():
        raise ValueError("Risk backtest sample must be nonempty and finite")
    return array
```

`nonempty_finite_real_array` converts with `finite_real_array`, which checks `dtype.kind` and `isfinite`, and adds a size check. `risk_array` makes all three checks on `values`, so the rule suggests `nonempty_finite_real_array(values, ...)`.

A validator needs at least two checks. The rule skips the listed validators, the functions they call, and functions that already call the validator. When one callee already makes every check, the rule reports that callee and not its callers. When several validators match, the message names the one with the most checks.

## How to fix it

Replace the reported operands with the call the message suggests, import the helper from the module it names, and keep the other operands. `xpd check --fix --unsafe-fixes` makes that edit and adds `from <module> import <helper>`. The fix is unsafe because the helper may later diverge from the copy it replaces. It is skipped when the file already binds the helper's name to something else, the helper's module imports other modules of its project, so the new import could close a cycle, the helper sits in a package whose `__init__.py` declares `__all__` and the condition is outside that package, a same-module site runs before the helper is defined, the condition holds a comment, or the condition is the return value of another one-return function, whose rewrite would change what that helper matches. Those findings carry a `RefactorBrief` from `xpd check --plan --format json` instead. For a validator, replace the conversion and the checks it repeats with the call, and keep any extra checks; validator findings always carry the `RefactorBrief`.
