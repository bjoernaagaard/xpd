Run `xpd check` after editing Python files to report slow or wrong library calls and optionally rewrite them. `xpd` skips `.gitignore` paths and activates each library pack only on files that import that library.

```mermaid
flowchart LR
    Files["Target files or folders"] --> Parse["Parse syntax and imports"]
    Parse --> Filter["Skip rules newer than venv library versions"]
    Filter --> Report["Report text, JSON, SARIF, or GitHub annotations"]
    Report -->|--fix| Safe["Apply safe rewrites"]
    Report -->|--fix --unsafe-fixes| All["Apply safe and unsafe rewrites"]
```

## Examples

```console
$ uvx xpd@latest check samples/bad.py --unsafe-fixes --format text
samples/bad.py:5:15: warning [pandas/row-loop] [plan] iterrows() builds a Series for every row. Compute on whole columns instead, such as df["a"] * df["w"]. When each row has to become a Python object, loop over itertuples() or to_dict("records").
samples/bad.py:6:5: error [pandas/chained-assignment] [*] Chained assignment writes to a copy under copy-on-write, so the frame keeps its old values. Assign to df.loc[i, "a"] instead.
samples/bad.py:7:1: info [pandas/no-inplace] [*] inplace=True gives no speedup and blocks chaining. Reassign instead.
samples/bad.py:8:5: warning [pandas/merge-without-validate] [plan] This merge can silently duplicate rows. Prove the key unique first, or pass validate=.
samples/bad.py:11:5: warning [pandas/concat-in-loop] [*] out grows by one concat per pass, and each concat copies every earlier row. Collect the frames in a list and concat once after the loop.
xpd: 5 issues, 3 fixable with --fix --unsafe-fixes, 2 with a fix plan from --plan
```

```console
$ uvx xpd@latest check samples/bad.py --format json | jq -c '{fixed, fixable, issue: .issues[1]}'
{"fixed":0,"fixable":0,"issue":{"column":5,"file":"samples/bad.py","fix":"unsafe","line":6,"message":"Chained assignment writes to a copy under copy-on-write, so the frame keeps its old values. Assign to df.loc[i, \"a\"] instead.","package":"pandas","rule":"chained-assignment","severity":"error"}}
```

`[*]` marks issues fixable under the current flags. `[plan]` marks issues with no direct fix and a fix plan, which `--plan` emits and `--apply-plan` applies once its choices are answered. Use `--format sarif` for code scanning tools and `--format github` for pull request annotations.

## Fix modes

| Flags | Behavior |
| --- | --- |
| None | Report issues (`[*]` marks safe fixes) |
| `--fix` | Apply safe fixes, then report remaining issues |
| `--unsafe-fixes` | Report issues (`[*]` marks safe and unsafe fixes) |
| `--fix --unsafe-fixes` | Apply safe and unsafe fixes, then report remaining issues |
| `--fix --review` | Prompt interactively before writing each fix |

When `--apply-plan` renames an identifier in single-file mode, it edits only local declarations inside a function, lambda, or comprehension. It refuses parameters that callers can pass by keyword (allowing only positional-only and `*`/`**` parameters), files with syntax errors or dynamic scope access, and non-local or ambiguous bindings such as module-level symbols, class members, decorated definitions, imports, `global`/`nonlocal`/`delete` statements, or class bodies that may read the old name before binding it. It also refuses a rename when the new name collides in scope, conflicts with `global`/`nonlocal`, captures a nested reference, or would be captured by a nested binding.

## Project rules

`xpd` loads local rules from the nearest `sgconfig.yml` or `sgconfig.yaml` (or `--config`). Use `--plan` and `--apply-plan` for typed-hole fix plans, or `--audit` / `--strict-clean` / `--since` for read-only repository audits.

| File or key | Contents |
| --- | --- |
| `ruleDirs` in `sgconfig.yml` | Plain ast-grep rules for any language |
| `utilDirs` in `sgconfig.yml` | Shared utility rules referenced via `matches:` |
| `xpd.yml` beside `sgconfig.yml` | Library-scoped packs with `since`, `until`, `aliases`, and `members` |

## House style

House style rules report as `info` by default. Set `style = "strict"` to promote them to `warning` across `xpd check` and `xpd lsp`.

| Priority | File | Key |
| --- | --- | --- |
| 1 | Nearest `pyproject.toml` with `[tool.xpd]` | `style = "strict"` or `"default"` |
| 2 | `$XDG_CONFIG_HOME/xpd/config.toml` (`%APPDATA%\xpd\config.toml` on Windows) | Top-level `style = "strict"` or `"default"` |

```python title="script.py"
import pandas as pd

df = pd.read_csv("orders.csv")
df = df[df["price"] > 0]
df = df[df["qty"] >= 2]
df = df[df["city"] != "Oslo"]
```

```console
$ uvx xpd@latest check script.py --format text
script.py:4:1: info [pandas/filter-ladder] df is filtered three or more times in a row, each time into itself, so every line leaves a half-filtered frame under the final name. Write one chain, as in df = df.loc[lambda d: ...].loc[lambda d: ...].loc[lambda d: ...].
xpd: 1 issue, 1 more with --fix --unsafe-fixes
$ printf '[tool.xpd]\nstyle = "strict"\n' > pyproject.toml
$ uvx xpd@latest check script.py --format text
script.py:4:1: warning [pandas/filter-ladder] df is filtered three or more times in a row, each time into itself, so every line leaves a half-filtered frame under the final name. Write one chain, as in df = df.loc[lambda d: ...].loc[lambda d: ...].loc[lambda d: ...].
xpd: 1 issue, 1 more with --fix --unsafe-fixes
```

## Suppress an issue

Add `# ast-grep-ignore: <pack>/<rule>` on the line above (or inline after code) to silence one rule. Unused suppressions report as [`xpd/unused-suppression`](../../rules/xpd/unused-suppression/) unless `--rule` or `--severity` filtered the run.

## Exit status

| Exit code | Meaning |
| --- | --- |
| `0` | No issue at or above `--fail-on` severity remains after fixes |
| `1` | At least one issue at or above `--fail-on` severity remains (default: `error`) |
| `2` | Invalid configuration or unreadable file (other readable files are still checked) |
