A short helper with one caller makes a reader jump away from the call to read a few lines that belong there. Such helpers often appear when a complexity limit pushes code out of a function rather than simplifying it.

```diff lang="python"
 __all__ = ["settle"]


-def _ramp(levels: list[float], step: float) -> list[float]:
-    return [level + step * index for index, level in enumerate(levels)]
-
-
 def settle(levels: list[float], step: float) -> float:
-    ramped = _ramp(levels, step)
+    ramped = [level + step * index for index, level in enumerate(levels)]
     return sum(ramped)
```

## What the rule reports

Reports the statement holding the only call of an undecorated top-level production Python function that its module does not export (absent from a static `__all__`, or `_`-prefixed in a module without `__all__`), when the function body holds at most 5 statements besides its docstring and that call, in the same module, is its only mention across the surveyed workspace.

The rule leaves alone:

- Functions passed by value as callbacks, keys, or registrations, and recursive functions.
- Decorated functions, such as `@overload`, `@pytest.fixture`, `@lru_cache`, or `@njit`.
- Generators, which cannot move into their caller.
- Functions named by tests, strings, entry points, or repository files outside the survey.
- Thin call wrappers, which `untangle/single-use-wrapper` reports.

## How to fix it

Move the helper body into the reported statement, binding each parameter once in the original order, and keep a function only when its name explains a step the caller cannot. Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to replace the statement. Removing the then unreferenced helper stays an explicit opt-in plan (`untangle/unreferenced` with `confirm_delete: true`).
