A condition that repeats a project's own predicate drifts from it. When the helper gains a case, such as rejecting `bool` or accepting `np.integer`, the inline copies keep the old test.

## What the rule reports

A helper is a module-level function in a production Python file whose body, after its docstring, is a single `return` of an `and`/`or`/`not` expression with at least two operands that reads a parameter. The rule reports every other `and`/`or`/`not` expression in a production file that equals the helper's expression, or its negation, once parentheses are dropped, chains flattened, `not` pushed inward and single comparisons flipped. Chain operands match in any order, and the helper's parameters match any expression used the same way at every place. A longer chain also matches when it contains all the operands of the helper.

For example, with `integer_scalar(value)` returning `isinstance(value, (int, np.integer)) and not isinstance(value, bool)`, the test `isinstance(n, bool) or not isinstance(n, (int, np.integer)) or n < 1` is reported with the suggestion `not integer_scalar(n) or n < 1`.

The rule skips the helper's own body and the whole return value of another one-return function, which `untangle/duplicate-definition` reports instead. When several helpers have the same expression, the message names a public one with the shortest module path.

## How to fix it

Replace the reported operands with the call the message suggests, import the helper from the module it names, and keep the other operands. Run `xpd check --plan --format json` for the structured `RefactorBrief`.
