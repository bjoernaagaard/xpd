Use a project's canonical API for operations that have an approved implementation. This keeps validation, numerical conventions and backend selection consistent.

## What the rule reports

Declare exact dotted names in the project's `pyproject.toml`. Each quoted key names an external primitive and the value names the public API that should replace it.

```toml
[tool.xpd.canonical-apis]
"statistics.NormalDist" = "billing.distributions.Normal"
"scipy.stats.norm" = "billing.distributions.Normal"
```

With this mapping, production modules in the `billing` package receive one warning per external API per file. The implementation module `billing.distributions` and its descendants can still use those primitives. Tests and other packages are outside the policy.

xpd looks for packages next to `pyproject.toml` and in the project's `src/` and `python/` directories. Namespace packages there count even without `__init__.py`. If `src/` or `python/` has its own `__init__.py`, it is a package itself. In any other directory, a package can also start at its outermost `__init__.py`. For example, the policy covers `src/billing/sub/use.py` and leaves `src/other/billing/use.py` alone because it belongs to `other`.

The rule checks explicit imports, including renamed imports, and qualified references such as `stats.norm.ppf` after `from scipy import stats`. Unrelated names such as `scipy.linalg.norm` are unaffected. Dynamic imports and wildcard bindings are outside this check. The mapping is authoritative and works without an index. No equivalences are inferred from similar names.

## How to fix it

Supply a replacement statement in the fix plan. Preserve unrelated imports, check the internal signature and adapt each caller. Compare numerical behavior at the domain boundaries before removing the external import.
