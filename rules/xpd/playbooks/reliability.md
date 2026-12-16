# Harden Python code and tests with the xpd harden rules

Find silent failures and verify that a check gives the same result on the same commit.

## Asks

- Harden flaky Python tests and fixed waits with the xpd harden rules
- Find unreliable tests, fixed waits and silent failures
- Check that a Python project gives the same result on each run

## Code

```python
def parse_port(value: str) -> int:
    try:
        return int(value)
    except ValueError as error:
        raise ValueError(f"Invalid port: {value!r}") from error
```

## Commands

1. **List**. Start from a clean tracked tree and note the commit. Run `xpd check . --rule harden --rule python --format json` to read the findings of the harden pack and of the Python rules, including the test rules below. Every harden finding is advice, which a fix may name and no run has to clear.
2. **Fix**. Review each proposed fix before writing it. Run `xpd check . --rule harden --fix --unsafe-fixes --review`.
3. **Compare**. Commit the fix and compare against the starting commit. Run `xpd audit . --since <commit> --fail-on-regression`.

## Rules

- python/test-rerun
- python/test-suppressed-health-check
- python/test-skip
