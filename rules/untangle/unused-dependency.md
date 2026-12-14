A distribution in `[project].dependencies` installs with every copy of the package. When no shipped code imports it, users download it for nothing and the dependency list stops describing what the code needs.

```diff lang="toml"
 dependencies = [
   "numpy>=2",
-  "httpx>=0.29",
 ]
```

## What the rule reports

The rule reads `[project].dependencies` and every `[project.optional-dependencies]` extra in the nearest `pyproject.toml`. It maps each distribution to its import names from the venv's `.dist-info` folder, using `top_level.txt` or else the first path segments in `RECORD`, so `scikit-learn` maps to `sklearn` without configuration. An editable install maps to the packages of the source tree that its `direct_url.json` (PEP 610) names.

A distribution counts as used when any of these holds:

- A production or script Python file imports one of its names, or writes it as a string such as `"plugin_pkg.loader"` or `nuts_sampler="nutpie"`.
- A config or task file (TOML other than `pyproject.toml`, YAML, Pkl, shell, `Makefile`, `justfile`, `mise-tasks/`, `.github/`, `.gitea/`, `.mise/`) names one of its modules, as `module: dagster_postgres.storage` does, or runs one of its `console_scripts`, as `run = "dg dev"` does.
- `pyproject.toml` has a `[tool.<name>]` table for the distribution, one of its modules or one of its scripts, such as `[tool.dg]`.
- It registers an entry point outside `console_scripts` and `gui_scripts`, so a host loads it as a plugin.

The rule scans the whole project even when `xpd check` runs on one folder. It reads the project's own `.venv` even when `VIRTUAL_ENV` names another project's venv.

The rule stays silent for a distribution that the venv does not have, for an editable install whose source tree is gone, for every distribution when the project has no venv, and for a package that an xpd package check asks an installed library to have, such as plotly for `pandas/missing-plotly`. A distribution that only tests import is reported, because it belongs in a dependency group.

## How to fix it

`uvx xpd@latest check --plan` emits a `remove-project-dependency` plan for each finding. Applying it with `--apply-plan` (or MCP `fix_apply_plan`) deletes the requirement from `pyproject.toml` as a local text edit without running uv. Run `uv lock` afterwards to refresh `uv.lock`.
