A package whose `__init__.py` declares a static `__all__` names its public surface. Code in another package that imports from the files behind that facade depends on internal layout, so moving a definition between files breaks callers that the facade would have shielded.

```diff lang="python"
 # pkg/adequacy/margin.py
-from pkg.curves.steps import Steps
+from pkg.curves import Steps
```

## What the rule reports

The rule reports imports in production files that resolve to a module inside another package, past the outermost package the importing file is not part of, when that package's `__init__.py` declares a non-empty static `__all__`. These imports are not reported:

- imports of a package's `__init__.py` itself, or of a submodule that its parent's `__all__` lists, such as `from pkg.lab import registry`;
- paths with a `_`-prefixed segment below the facade, which `untangle/intra-package-private-import` and Ruff `PLC2701` cover;
- facades whose `__all__` is built dynamically or absent;
- imports in test, script, configuration, generated and vendored files.

## How to fix it

When a facade between the boundary and the module exports every imported name, `--fix --unsafe-fixes` rewrites the import to the deepest such facade. The fix is unsafe because importing through a facade loads the whole package and can close an import cycle. Otherwise `uvx xpd@latest check --plan` emits a plan that replaces the import statement: export the name from the facade's `__all__`, or stop importing it.
