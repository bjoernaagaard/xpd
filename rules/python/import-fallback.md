A `try`/`except ImportError` block that falls back to a second import or sets a module to `None` keeps a dead compatibility shim alive when you control the runtime environment. Import the single real module directly.

```diff lang="python"
-try:
-    import tomllib
-except ImportError:
-    import tomli as tomllib
+import tomllib
```

## What the rule reports

The rule reports a `try` statement whose body imports a module and whose `except ImportError` or `except ModuleNotFoundError` handler imports a fallback module or assigns `None` to a placeholder name.

The rule leaves alone a `try`/`except ImportError` guard whose handler raises an error telling the caller which optional extra to install, because that guard fails loudly instead of silently switching implementations.

## How to fix it

xpd has no automatic fix, so make the change by hand.

Delete the `try`/`except` wrapper and keep the single import that matches your project's declared Python version and dependencies. If a dependency is genuinely optional at runtime, raise a clear `ImportError` naming the required package instead of binding a silent fallback.
