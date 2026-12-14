A distribution in `[project].dependencies` installs with every copy of the package. When no shipped code imports it, users download it for nothing and the dependency list stops describing what the code needs.

```diff lang="toml"
 dependencies = [
   "numpy>=2",
-  "httpx>=0.29",
 ]
```

## What the rule reports

The rule reads `[project].dependencies` and every `[project.optional-dependencies]` extra in the nearest `pyproject.toml`. It maps each distribution to its import names from the venv's `.dist-info` folder, using `top_level.txt` or else the first path segments in `RECORD`, so `scikit-learn` maps to `sklearn` without configuration. A distribution is used when any production or script Python file under the project imports one of those names, or writes it as a dotted module string such as `"plugin_pkg.loader"`. The rule scans the whole project even when `xpd check` runs on one folder.

The rule stays silent for a distribution that the venv does not have, for every distribution when the project has no venv, and for a package that an xpd package check asks an installed library to have, such as plotly for `pandas/missing-plotly`. A distribution that only tests import is reported, because it belongs in a dependency group.

## How to fix it

`uvx xpd@latest check --plan` emits a `remove-project-dependency` plan for each finding. Applying it with `--apply-plan` (or MCP `fix_apply_plan`) deletes the requirement from `pyproject.toml` as a local text edit without running uv. Run `uv lock` afterwards to refresh `uv.lock`.
