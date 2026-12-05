# xpd

`xpd` is a fast static analyzer, API search engine, and recorded review workbench for Python codebases, data pipelines, and coding agents. Run `uvx xpd check .` to catch slow or wrong library calls without running Python, or run `uvx xpd audit .` for a unified read-only health report across linter rules, static review workflows, `--since` regression deltas, and recorded ledger debt.

Read the full documentation at <https://xpd-docs.aagaardbs.workers.dev/>.

```mermaid
flowchart LR
    Code["Python, TSX, and Rust files"] --> Lint["Lint and audit (xpd check, audit, lsp)"]
    Code --> Search["Search bundled APIs (xpd find, api)"]
    Code --> Ledgers["Recorded workflows (quest, enhance, optimize, data, ML, charts)"]
    Code --> Proof["Data profiling and proof (xpd profile, equiv)"]
    Code --> Agent["Agent and media tools (xpd mcp, plugin, animate)"]
```

`xpd` ships rule packs and symbol indexes for pandas, Polars, NumPy, SciPy, scikit-learn, skrub, Feature-engine, scikit-lego, optbinning, glum, InterpretML, quantile-forest, MAPIE, venn-abers, PyMC, skore, model-diagnostics, SHAP, fippy, effector, Optuna, Optuna Integration, Category Encoders, LightGBM, XGBoost, statsmodels, linearmodels, arch, tslearn, CVXPY, skfolio, pymoo, Nixtla forecasting libraries, plotly, Apache Hamilton, DSPy, and core Python.

## Install

`xpd` requires Python 3.13 or newer. Install it once with [uv](https://docs.astral.sh/uv/), or invoke any command directly with `uvx xpd`.

```sh
uv tool install --python '>=3.13' xpd
```

## Check and fix a file

Save `bad.py` in an empty folder. `xpd` parses the source statically, so you do not need pandas installed.

```python title="bad.py"
import pandas as pd

df = pd.DataFrame({"a": [1, 2], "k": [1, 2]})
other = df.copy()
for i, row in df.iterrows():
    df["a"][i] = row["a"] * 2
df.dropna(inplace=True)
m = pd.merge(df, other, on="k")
out = pd.DataFrame()
for f in ["x.csv"]:
    out = pd.concat([out, pd.read_csv(f)])
```

Run `xpd check bad.py --format text`. Terminal runs default to text, and piped runs default to JSON.

```console
$ xpd check bad.py --format text
bad.py:5:15: warning [pandas/row-loop] iterrows() builds a Series for every row. Compute on whole columns instead, such as df["a"] * df["w"]. When each row has to become a Python object, loop over itertuples() or to_dict("records").
bad.py:6:5: error [pandas/chained-assignment] Chained assignment writes to a copy under copy-on-write, so the frame keeps its old values. Assign to df.loc[i, "a"] instead.
bad.py:7:1: info [pandas/no-inplace] inplace=True gives no speedup and blocks chaining. Reassign instead.
bad.py:8:5: warning [pandas/merge-without-validate] This merge can silently duplicate rows. Prove the key unique first, or pass validate=.
bad.py:11:5: warning [pandas/concat-in-loop] out grows by one concat per pass, and each concat copies every earlier row. Collect the frames in a list and concat once after the loop.
xpd: 5 issues, 2 more with --fix --unsafe-fixes
```

| Severity | Meaning | Exit code |
| --- | --- | --- |
| `error` | Code gives a wrong result or raises an exception | `1` |
| `warning` | Code is slow or easy to get wrong | `0` |
| `info` | A shorter or newer form exists | `0` |

Apply safe rewrites with `--fix`. Add `--unsafe-fixes` when you accept fixes that can change runtime behavior, and review the diff afterwards.

```console
$ xpd check bad.py --fix --unsafe-fixes --format text
...
xpd: fixed 2, 3 issues
```

```diff
 for i, row in df.iterrows():
-    df["a"][i] = row["a"] * 2
-df.dropna(inplace=True)
+    df.loc[i, "a"] = row["a"] * 2
+df = df.dropna()
```

Set `style = "strict"` in `[tool.xpd]` of `pyproject.toml` or in `~/.config/xpd/config.toml` to promote house style `info` rules to warnings. See [`xpd check`](https://xpd-docs.aagaardbs.workers.dev/commands/check/#house-style) for details.

## Audit a repository in one command

Run `xpd audit` for a read-only rollup of `xpd check`, static ledger workflows (`untangle`, `harden`, `optimize`, `discover`, or `--workflows all`), `--since` regression counts, and recorded ledger debt. Add `--fail-on-regression` in CI or local gates to exit `1` when new issues appear.

```sh
xpd audit src/ --since HEAD~1 --fail-on-regression
```

## Commands at a glance

Run `xpd <command> -h` or read the [command reference](https://xpd-docs.aagaardbs.workers.dev/commands/) for every option and exit status.

| Area | Commands | What they do |
| --- | --- | --- |
| Guided meta-workflows | `quest`, `enhance` | Clarify an open-ended goal and sequence workflows step by step (`quest`), or triage and coordinate `harden`, `discover`, `untangle`, and `optimize` (`enhance`) |
| Lint, audit, and editors | `check`, `audit`, `rules`, `lsp` | Lint files, aggregate read-only audits with `--since` regression gating, and serve editor diagnostics plus workspace structural hints |
| Code quality ledgers | `enhance untangle`, `enhance harden`, `enhance discover`, `optimize` | Audit coupling (`--map` for Python and Rust, `--move`, `--inline-facade`), silent failures or flaky tests, search-unfriendly names, and honest-performance CPU or memory waste |
| Data, ML, and visual workflows | `data-prep`, `time-series`, `feature-engineering`, `modeling`, `math-opt`, `charts` | Guide and verify ingestion and scaling, time series diagnostics, feature engineering lift, model selection and calibration, numerical solvers, and charts or tables across ten visualization and table books |
| Library lookup | `find`, `api` | Search bundled library symbols, rules, and playbooks with semantic and keyword ranking |
| Data profiling and proof | `profile`, `equiv` | Profile data files and prove refactors preserve `result` |
| Authoring and media | `rules new`, `rules test`, `rules run`, `rules outline`, `animate` | Author custom ast-grep rules, map modules, and inspect or render editable ManimGX animations with `animate catalog`, `animate inspect`, and `--profile draft` |
| Integrations | `hook`, `mcp`, `doctor`, `skill`, `completions` | Run the 6-tool MCP server, strict-core and overlay Duroxide `doctor`, bundled agent skills, and shell completions |

## Connect agents and editors

Install the xpd plugin in Claude Code or Codex to check Python edits automatically and enable the 6-tool MCP server and all 5 bundled skills (`xpd`, `xpd-animate`, `xpd-enhance`, `xpd-look`, `xpd-quest`) in one step.

```sh
claude plugin marketplace add https://git.cafe/dynd/xpd.git
claude plugin install xpd@xpd
```

| Goal | Setup | Guide |
| --- | --- | --- |
| Connect agents with MCP and bundled skills | Install the Claude Code or Codex plugin | [Claude Code and other agents](https://xpd-docs.aagaardbs.workers.dev/guides/claude-code/) |
| Install only the agent skills | `npx skills add https://git.cafe/dynd/xpd.git` | [Agent skills](https://xpd-docs.aagaardbs.workers.dev/guides/claude-code/#agent-skill) |
| Add discovery gate and ManimGX animation MCP tools | `claude mcp add xpd -- uvx xpd mcp` | [Connect an agent with MCP](https://xpd-docs.aagaardbs.workers.dev/guides/mcp/) |
| Run a unified read-only repository audit | `xpd audit src/ --since main` | [Audit a repository](https://xpd-docs.aagaardbs.workers.dev/guides/audit/) |
| Lint, quick-fix, and view workspace hints in an editor | Configure `xpd lsp` | [Use xpd in an editor](https://xpd-docs.aagaardbs.workers.dev/guides/editors/) |
| Refactor coupling or render ManimGX animations | `xpd enhance` or `xpd animate` | [Untangle](https://xpd-docs.aagaardbs.workers.dev/guides/untangle/) and [Animate](https://xpd-docs.aagaardbs.workers.dev/guides/animate/) |

## License

You may use `xpd` under MIT or Apache-2.0. Bundled recipes and dependencies keep their own licenses in `licenses/`.

| Component | License | Location |
| --- | --- | --- |
| `xpd` source and playbooks | MIT or Apache-2.0 | `LICENSE-MIT`, `LICENSE-APACHE` |
| Library recipes | Library license (MIT, BSD-3-Clause, Apache-2.0, or NCSA) | `licenses/` (`xpd api <recipe>` prints license and source) |
| ManimGX API index | MIT | [Academa, Inc.](licenses/manimgx-MIT) |
| `option-ext` | MPL-2.0 | `licenses/option-ext-LICENSE.txt`, `licenses/option-ext-0.2.0-source.tar.gz` |
| `libcst` | MIT and PSF-2.0 | `licenses/libcst-LICENSE` |
| EmbeddingGemma (`xpd find` download) | Gemma Terms of Use (<https://ai.google.dev/gemma/terms>) | Downloaded on first `xpd find`, not shipped |
