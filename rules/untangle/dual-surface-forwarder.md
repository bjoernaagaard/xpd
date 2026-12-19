When a module exports both a class method and a function that the method only calls, callers can reach the same behavior two ways, and tests, docs, and fixes must cover both.

```diff lang="python"
-__all__ = ["Ladder", "ladder_bids"]
+__all__ = ["Ladder"]


-def ladder_bids(prices: list[float], step: float) -> list[float]:
-    return [price - step for price in prices]
-
-
 class Ladder(BaseEstimator):
     def __init__(self, step: float = 1.0) -> None:
         self.step = step

     def bids(self, prices: list[float]) -> list[float]:
-        return ladder_bids(prices, self.step)
+        return [price - self.step for price in prices]
```

## What the rule reports

Reports, in production Python modules, either of two forwarders between definitions that the module exports (listed in a static `__all__`, or public in a module without `__all__`):

- A public undecorated method of a top-level class whose only statement calls a top-level function of the same module, passing only its own parameters, `self` attributes, and literals.
- A public undecorated top-level function whose body only builds a top-level class of the same module and calls one public method on it, chained or through one local name, passing only its own parameters and literals.

The rule leaves alone forwarders that validate, transform, or store anything, private methods and functions, decorated methods such as properties, targets imported from another module, and pairs where the module keeps one side out of its exports.

## How to fix it

Keep one public entry point. Replace the forwarding method with one that holds the forwarded function body and drop the function from `__all__`, or remove the forwarding method or function and point its callers at the survivor. Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to replace the reported definition.
