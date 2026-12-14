An `__init__` parameter stored on `self` (`self.tol = tol`) satisfies single-function unused-argument linters like Ruff `ARG002`, even when no method or caller ever reads `self.tol`.

```diff lang="python"
 class PricingModel:
-    def __init__(self, alpha: float = 0.1, dead_tol: float = 1e-6) -> None:
+    def __init__(self, alpha: float = 0.1) -> None:
         self.alpha = alpha
-        self.dead_tol = dead_tol
 
     def score(self, value: float) -> float:
         return value * self.alpha
```

## What the rule reports

Reports `__init__` parameters on undecorated production classes with at least one non-dunder method where the parameter is read only once to assign `self.<attr> = param`, and `<attr>` is never read on `self` in the class or subclasses or accessed as `.<attr>` anywhere in the surveyed workspace.

The rule leaves alone:

- Schema and data classes (`@dataclass`, `NamedTuple`, `BaseModel`, `TypedDict`, `Protocol`, `ABC`, `Enum`) and pure data-holder classes with no non-dunder methods.
- Classes that read attributes reflectively via `self.get_params()`, `vars(self)`, `self.__dict__`, or `getattr(self, ...)`.

## How to fix it

Update callers to stop passing the unused parameter, then remove the parameter and its `self.<attr>` assignment. Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to edit the statement.
