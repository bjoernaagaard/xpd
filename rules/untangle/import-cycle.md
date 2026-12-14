Circular imports couple modules tightly and create brittle initialization order.

## What the rule reports

Reports strongly connected components in the workspace module import graph across Python, JavaScript/TypeScript, Go, and Rust. In Rust, a child module that uses its ancestor's items (`use super::TTL` in `mcp/surfaces.rs`) sits inside the module that declares it, so that use adds no edge. A use of a sibling through `crate::mcp::root` still does.

## How to fix it

Extract the shared dependency into a leaf module imported by both sides, or invert the edge.
