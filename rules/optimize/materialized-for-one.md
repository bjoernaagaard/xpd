Sorting or materializing an entire sequence just to index element `0` or `-1` performs unnecessary O(n log n) work or allocation.

## What the rule reports

Reports `sorted(x)[0]`, `sorted(x)[-1]`, and equivalent JS/TS/Go/Rust sort-or-collect-then-index patterns.

## How to fix it

Replace `sorted(x)[0]` with `min(x)` and `sorted(x)[-1]` with `max(x)` (or iterator `.next()` / single-pass scan in JS, Go, or Rust).
