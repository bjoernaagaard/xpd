Circular imports couple modules tightly and create brittle initialization order.

## What the rule reports

Reports strongly connected components in the workspace module import graph across Python, JavaScript/TypeScript, Go, and Rust.

## How to fix it

Extract the shared dependency into a leaf module imported by both sides, or invert the edge.
