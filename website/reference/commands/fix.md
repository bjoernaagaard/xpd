Run `xpd fix` to apply the fixes of Ruff, xpd and ty to Python files in one pass and then format the changed files with Ruff. The checkers always run in that order, so each sees the code the previous one fixed. Directories respect `.gitignore`, and the default path is the current directory.

```mermaid
flowchart LR
    Files["Target files or folders"] --> Ruff["Ruff fixes"]
    Ruff --> Xpd["xpd fixes"]
    Xpd --> Ty["ty fixes"]
    Ty --> Format["Ruff format of changed files"]
    Format --> Report["Report changed files and remaining issues"]
```

## Example

`--check` reports what each selected checker would fix, without writing anything.

```console
$ xpd fix samples/bad.py --tools xpd --check --format json
{"changed_files":0,"tools":[{"changed_files":0,"fixed":0,"remaining":5,"status":"completed","tool":"xpd"}]}
```

## Options

| Flag | Behavior |
| --- | --- |
| `--tools ruff,xpd,ty` | Select the checkers. They always run in Ruff, xpd, ty order |
| `--unsafe-fixes` | Include fixes that may change behavior |
| `--workspace` | Apply xpd workspace codemods across local callers. Requires `--unsafe-fixes` |
| `--no-format` | Skip Ruff formatting of the files a fix changed |
| `--check` | Report any selected checker's issues with exit code 1, without writing fixes or formatting |
| `--fail-on error` | Exit 1 after applying fixes when a remaining issue meets this severity (`error`, `warning`, `info` or `hint`) |
| `--format text` | Output format. Text on a terminal and JSON otherwise |
| `-j`, `--jobs` | Maximum worker threads |

A checker that is not installed is reported as skipped and does not fail the run.

## Exit status

| Exit code | Meaning |
| --- | --- |
| `0` | Every selected checker ran, and no remaining issue meets `--fail-on` |
| `1` | A remaining issue meets `--fail-on` (default: `error`), `--check` found an issue, or a checker failed to run |
| `2` | Invalid arguments, such as `--workspace` without `--unsafe-fixes` |
