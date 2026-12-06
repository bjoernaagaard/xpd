Tests that depend on current wall-clock time or unseeded random generators can pass locally and fail unpredictably later.

## What the rule reports

Reports unseeded random calls, wall-clock reads, and rerun decorators in Python test files without an explicit seed.

## How to fix it

Pass a fixed seed or inject a deterministic clock fixture.
