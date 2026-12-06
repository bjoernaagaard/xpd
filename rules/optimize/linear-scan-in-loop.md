Repeated linear membership checks (`in list`, `Array.includes`, `slices.Contains`, `.iter().any(...)`) or repeated DataFrame filters inside a loop turn linear passes into quadratic runtime.

## What the rule reports

Reports linear scans inside loops in Python, JavaScript/TypeScript, Go, and Rust.

## How to fix it

Build a `set`, `dict`, `Map`, or indexed lookup once before the loop.
