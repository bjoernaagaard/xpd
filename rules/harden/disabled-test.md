Skipped, todo, ignored, or exclusive (`.only`) tests let broken code pass silently.

## What the rule reports

Reports disabled or exclusive tests in JavaScript/TypeScript (`test.skip`, `test.only`, `test.todo`), Go (`t.Skip`), and Rust (`#[ignore]`). Python skips are reported by `python/test-skip`.

## How to fix it

Remove the skip or exclusive marker and fix the underlying test or implementation.
