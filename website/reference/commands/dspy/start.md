Use `xpd dspy start` during a [recorded DSPy review](../../dspy/#recorded-stages).

Commit the selected paths and any optional zero-LLM Python adapter. Add project checks with repeated `--check` options, `--all-modules` to cover every surveyed DSPy file, and optional `--bench` latency baselines.

## Example

```console
$ xpd dspy start --help | head -n 1
Start a run: record the commit it starts from, the paths, line count, checks and optional benchmark of the project
```
