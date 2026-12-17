---
title: Write a rule
description: Create and test a custom ast-grep rule for your project, or contribute a rule to one of xpd's built-in packs.
sidebar:
  order: 5
---

Add a `sgconfig.yml` and an [ast-grep](https://ast-grep.github.io/guide/rule-config.html) YAML rule file paired with a Markdown explanation so `xpd check` and `xpd lsp` run your project's custom rules alongside built-in packs.

```mermaid
flowchart LR
    A["sgconfig.yml + rules/<id>.yml"] --> B["Optional xpd.yml pack config"]
    B --> C["xpd check reports local/<id>"]
```

## Create a project rule

Place `sgconfig.yml` and `rules/no-print.yml` in the project root, then run `uvx xpd@latest check` on `app.py`.

```yaml title="sgconfig.yml"
ruleDirs:
  - rules
utilDirs:
  - utils
```

```yaml title="rules/no-print.yml"
id: no-print
language: python
severity: warning
message: Use the logger, so the output has a level and a time.
rule:
  pattern: print($X)
```

```text
.
├── sgconfig.yml          ruleDirs: rules, utilDirs: utils
├── xpd.yml               optional project packs
├── rules/no-print.yml    ast-grep rule definition
└── rules/no-print.md     explanation shown on editor hover
```

```python title="app.py"
import logging

print("loaded")
logging.info("loaded")
```

```sh
uvx xpd@latest check app.py --format text
```

## Scope rules to one library pack

Add a pack entry in `xpd.yml` so a rule runs only on files that import that library, and declare `fix:` with `metadata.fix: safe` or `unsafe` for automatic rewrites. See [`xpd check`](../../commands/check/#project-rules).

Assign categories on a pack with `--category` or in `xpd.yml` (`pack.yml` for built-in packs). The longest dotted module prefix wins, falling back to `defaultCategory` and then `workflow`.

An exact symbol path adds a category to that symbol. Indexed transformer classes can also appear in `features` based on their fit and transform methods. Assign a search wrapper to `evaluation` by its exact symbol path when it delegates transformation to a selected estimator. The wrapper stays out of feature discovery.

```yaml
defaultCategory: features
categoryPrefixes:
  mylib.datasets: data
  mylib.datasets.metrics: evaluation
  mylib.datasets.normalize: features
```

## Contribute a rule to xpd

Built-in packs live under `rules/<module>/` and compile into the binary at build time. Add a new pack folder to `website/src/packs.mjs` so the site lists it, mark expected sample lines with `# xpd: <rule-id>` under `samples/<module>/`, and verify with `cargo build` and `python3 .github/scripts/check_sample_marks.py`.

`find --exact` lists a rule beside a symbol only when one of the rule's patterns or regexes resolves to that symbol's path. A chain such as `np.ptp` or a regex that spells `zeros.brentq` resolves it. So does a bare name or `$X.name` paired with a match on its parent module. Replacement text and `not:` branches never link a rule. After adding or changing a rule, run `cargo xtask link-rules` to update the links stored in `indexes/<module>.json`.

```mermaid
flowchart TD
    Q1{"Message names one rewrite\nwith all inputs in matched code?"} -->|No| M["Manual fix (no fix:)"]
    Q1 -->|Yes| Q2{"Fixed code produces an equal value\nof the same type in all cases?"}
    Q2 -->|Yes| S["Safe fix (metadata.fix: safe)"]
    Q2 -->|No| U["Unsafe fix (metadata.fix: unsafe)"]
```

`xpd` re-parses every rewritten file with [LibCST](https://github.com/Instagram/LibCST) and drops any fix that produces invalid Python syntax.

| Rule or pack setting | Effect |
| --- | --- |
| `fix:` with `metadata.fix` | Declares an ast-grep rewrite as `safe` or `unsafe` |
| `aliases` and `members` in `pack.yml` | Limits fixes writing aliases like `pd.` or bare imports to files that bind them |
| `metadata.since` and `metadata.until` | Gates the rule by the library version in the project's virtual environment |
| `files` and `ignores` | Restricts matching paths with globs (`**/` matches at any depth) |
| `everyFile: true` in `pack.yml` | Runs the pack on every file without checking imports |
| `alsoImports` in `pack.yml` | Also runs the pack on files that import one of the listed modules, as `alsoImports: [xgboost, lightgbm]` |
| `packages` in `pack.yml` | Warns when the virtual environment has the library but lacks a companion package |

## Index a new library pack

Review the pinned wheel and tagged source before generating `indexes/<package>.json`. Add a row to [the preprocessing inventory](https://git.cafe/dynd/xpd/blob/main/indexes/coverage/preprocessing.json) with the release evidence, expected public names, and reasons for exclusions. Use real task phrases for representative discovery checks. Include an exclusion reason when the library has no model-input, target, grouping, or training-weight APIs.

Index generation checks the candidate before writing under `indexes/`. After rebuilding, run `cargo xtask check-preprocessing` to check exact lookup, categories, and task discovery through the bundled CLI. Then regenerate vectors and run the full discovery check.

```sh
uv venv /var/tmp/xpd-source/venv
uv pip install --python /var/tmp/xpd-source/venv/bin/python --no-deps scikit-lego==0.9.10
uv run --with griffe==2.4.1 cargo xtask index /var/tmp/xpd-source/venv/lib/python3.15/site-packages --package sklego
cargo build
cargo xtask check-preprocessing
target/debug/xpd find --write-vectors indexes/vectors.bin
cargo run --quiet -- find --check indexes/questions.json
```
