# Harden Python code and tests with xpd harden

Find silent failures and verify that a check gives the same result on the same commit.

## Asks

- Harden flaky Python tests and fixed waits with xpd harden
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

1. **Start**. Record the current commit, paths and project checks. Start from a clean tracked tree. Run `xpd harden start . --check "your-project-check"`.
2. **List**. Read the findings and the advice with the bare command. Use JSON to get stable finding IDs. Every finding of this track is advice, which a fix may name and no run has to clear. Run `xpd harden . --format json`.
3. **Plan**. Record an ordered list of fixes. Name the finding IDs each fix removes. Run `xpd harden plan plan.json`.
4. **Approve**. Record approval for a fix that changes what callers or users see. Run `xpd harden approve fix-id`.
5. **Gate**. Commit the fix and run its gate. The gate checks the project, compares findings and records its verdict. Run `xpd harden gate fix-id`.
6. **Drop**. Return to the run’s current commit and record a reason for dropping the fix. Run `xpd harden drop fix-id --reason "reason"`.
7. **Status**. Show the current run, its recorded answers and the next stage. Run `xpd harden status`.
8. **Finish**. Compare against the starting commit. An open fix causes a failure. Advice that is left needs no reason. Run `xpd harden finish`.

## Rules

- python/test-rerun
- python/test-sleep
- python/test-suppressed-health-check
- python/test-skip
