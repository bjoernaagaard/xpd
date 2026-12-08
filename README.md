# xpd

`xpd` is a fast static analyzer, autofix engine, and bundled API search engine for Python codebases, data pipelines, and coding agents. Run `uvx xpd check .` to catch slow or wrong library calls without running Python, or run `uvx xpd audit .` for a unified read-only health report with `--since` regression deltas. Companion tools [`xpv`](https://git.cafe/dynd/xpv) and [`xpo`](https://git.cafe/dynd/xpo) handle visual presentation inspection and durable Duroxide analysis workflows.

Read the full documentation at <https://xpd-docs.aagaardbs.workers.dev/>.

```mermaid
flowchart LR
    Code["Python, TSX, and Rust files"] --> Lint["Lint, fix, and audit (xpd check, fix, plan, audit, lsp)"]
    Code --> Search["Search bundled APIs (xpd find, catalog)"]
    Code --> Proof["Equivalence proof (xpd equiv)"]
    Code --> Agent["Agent tools (xpd mcp, skill, commands)"]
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
bad.py:5:15: warning [pandas/row-loop] [plan] iterrows() builds a Series for every row. Compute on whole columns instead, such as df["a"] * df["w"]. When each row has to become a Python object, loop over itertuples() or to_dict("records").
bad.py:6:5: error [pandas/chained-assignment] Chained assignment writes to a copy under copy-on-write, so the frame keeps its old values. Assign to df.loc[i, "a"] instead.
bad.py:7:1: info [pandas/no-inplace] inplace=True gives no speedup and blocks chaining. Reassign instead.
bad.py:8:5: warning [pandas/merge-without-validate] [plan] This merge can silently duplicate rows. Prove the key unique first, or pass validate=.
bad.py:11:5: warning [pandas/concat-in-loop] out grows by one concat per pass, and each concat copies every earlier row. Collect the frames in a list and concat once after the loop.
xpd: 5 issues, 3 more with --fix --unsafe-fixes, 2 with a fix plan from --plan
```

| Severity | Meaning | Exit code |
| --- | --- | --- |
| `error` | Code gives a wrong result or raises an exception | `1` |
| `warning` | Code is slow or easy to get wrong | `0` |
| `info` | A shorter or newer form exists | `0` |

Apply safe rewrites with `--fix`. Add `--unsafe-fixes` when you accept fixes that can change runtime behavior, and review the diff afterwards.

```console
$ xpd check bad.py --fix --unsafe-fixes --format text
bad.py:5:15: warning [pandas/row-loop] [plan] iterrows() builds a Series for every row. Compute on whole columns instead, such as df["a"] * df["w"]. When each row has to become a Python object, loop over itertuples() or to_dict("records").
bad.py:8:5: warning [pandas/merge-without-validate] [plan] This merge can silently duplicate rows. Prove the key unique first, or pass validate=.
xpd: fixed 3, 2 issues, 2 with a fix plan from --plan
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

Run `xpd audit` (or `xpd check --audit`) for a read-only rollup of `xpd check` diagnostics and `--since` regression counts. Add `--fail-on-regression` in CI or local gates to exit `1` when new issues appear.

```sh
xpd audit src/ --since HEAD~1 --fail-on-regression
```

## Commands at a glance

Run `xpd <command> -h` or read the [command reference](https://xpd-docs.aagaardbs.workers.dev/commands/) for every option and exit status.

| Area | Commands | What they do |
| --- | --- | --- |
| Lint, fix, audit, and editors | `check`, `fix`, `plan`, `apply-plan`, `audit`, `lsp` | Lint files (including built-in `optimize`, `harden`, and `untangle` packs), apply safe/unsafe fixes or typed-hole plans, run read-only `--since` regression audits, and serve editor diagnostics |
| Library, rule, and CLI lookup | `find`, `catalog`, `commands` | Search bundled library symbols, rules, and playbooks (including `--index` sidecars from `xpv`/`xpo`), inspect exact signatures, and emit machine-readable manifests |
| Equivalence proof | `equiv` | Prove refactors preserve `result` across isolated Python runs |
| Integrations | `mcp`, `skill`, `completions` | Run the 3-tool MCP server, print bundled agent skills, and generate shell completions |
| Companion tools | `xpv`, `xpo` | Visual chart/table/view inspection (`xpv look`, `xpv init`) and durable analysis workflows (`xpo workflow`, `xpo audit`, `xpo quest`) |

## Connect agents and editors

Install the bundled skills (`xpd`, `xpd-look`, `xpd-quest`) and register the 3-tool MCP server directly in your client.

```sh
npx skills add https://git.cafe/dynd/xpd.git
claude mcp add xpd -- uvx xpd mcp
```

| Goal | Setup | Guide |
| --- | --- | --- |
| Install agent skills | `npx skills add https://git.cafe/dynd/xpd.git` | [Claude Code and other agents](https://xpd-docs.aagaardbs.workers.dev/guides/claude-code/#agent-skill) |
| Add the discovery gate and fix plan MCP tools | `claude mcp add xpd -- uvx xpd mcp` | [Connect an agent with MCP](https://xpd-docs.aagaardbs.workers.dev/guides/mcp/) |
| Run a unified read-only repository audit | `xpd check src/ --since main` | [Audit a repository](https://xpd-docs.aagaardbs.workers.dev/guides/audit/) |
| Lint, quick-fix, and view workspace hints in an editor | Configure `xpd lsp` | [Use xpd in an editor](https://xpd-docs.aagaardbs.workers.dev/guides/editors/) |
| Check performance, reliability, and coupling rules | `xpd check src/` | [Optimize](https://xpd-docs.aagaardbs.workers.dev/rules/optimize/), [Harden](https://xpd-docs.aagaardbs.workers.dev/rules/harden/), and [Untangle](https://xpd-docs.aagaardbs.workers.dev/rules/untangle/) |

## License

You may use `xpd` under MIT or Apache-2.0. Bundled recipes and dependencies keep their own licenses in `licenses/`.

| Component | License | Location |
| --- | --- | --- |
| `xpd` source and playbooks | MIT or Apache-2.0 | `LICENSE-MIT`, `LICENSE-APACHE` |
| Library recipes | Library license (MIT, BSD-3-Clause, Apache-2.0, or NCSA) | `licenses/` (`xpd find <recipe>` prints license and source) |
| `libcst` | MIT and PSF-2.0 | `licenses/libcst-LICENSE` |
| EmbeddingGemma (`xpd find` download) | Gemma Terms of Use (<https://ai.google.dev/gemma/terms>) | Downloaded on first `xpd find`, not shipped |
