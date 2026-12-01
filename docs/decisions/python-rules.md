# Infer whether a Python file is imported before reporting side effects

Status. Accepted.

`import-side-effect` uses `importable-module` to require a function or class and rule out scripts that run in editor cells. A file with neither a class nor a function is treated as a script. The rule also excludes `__main__.py`, collection setup, registration calls and `pytest.importorskip` so they can perform their normal work at module level.

Consequences. A report stays manual. Moving setup requires the entry point to call it, and moving an environment read can require passing the value to functions elsewhere. The comprehension rules also stay manual where the rewrite needs a name for the collection or a Python version that supports unpacking inside a comprehension.

Evidence. See `rules/python/import-side-effect.yml`, `rules/python/utils/importable-module.yml`, `rules/python/comprehension-two-fors.yml` and `rules/python/unpacked-comprehension.yml`.
