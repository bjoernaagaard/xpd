Run a read-only static lint health and `--since` regression audit.

## Examples

```python title="clean.py"
def positive_total(values: list[int], offset: int) -> int:
    return sum(v for v in values if v > 0) + offset
```

```console
$ uvx xpd@latest audit clean.py --strict-clean --format json | jq -c '{schema_version, strict_clean, issues: .totals.check_issues}'
{"schema_version":1,"strict_clean":true,"issues":0}
```

## Exit status

Exits `0` when the audit passes, `1` when `--strict-clean` or `--fail-on-regression` triggers, and `2` when `xpd` cannot run.
