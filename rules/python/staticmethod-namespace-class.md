An undecorated class whose body contains only two or more `@staticmethod` methods adds a fake namespace layer in Python, where modules already group functions.

```diff lang="python"
-class PricingMath:
-    @staticmethod
-    def compute_spread(bid: float, ask: float) -> float:
-        return ask - bid
-
-    @staticmethod
-    def compute_mid(bid: float, ask: float) -> float:
-        return (bid + ask) / 2.0
+def compute_spread(bid: float, ask: float) -> float:
+    return ask - bid
+
+
+def compute_mid(bid: float, ask: float) -> float:
+    return (bid + ask) / 2.0
```

## What the rule reports

The rule reports undecorated Python classes with two or more `@staticmethod` methods and no other executable members (`__init__`, instance methods, `@classmethod`, `@property`, or class attributes).

It excludes classes inheriting from `Protocol`, `ABC`, `Enum`, `BaseModel`, `TypedDict`, `NamedTuple`, `Exception`, `Warning`, `TestCase`, or mixins, as well as classes with a single `@staticmethod`.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) to convert the namespace class into plain module-level functions and update callers.
