# Read pandas pipelines of steps in the static core

Status. Accepted.

xpd 10 deleted the step reader with the workflow crates, though it reads Python source and runs nothing. `src/steps.rs` restores it from `66b126055^` and exposes it only through `xpd map` (`pipelines[]`, CLI JSON and MCP) and `xpd check`. The `pipelines[]` fields keep the names of the deleted `graph.rs::to_json`, so xpo and the `pandas-pipeline` playbook can pass them through. No `xpd graph` or `xpd data-prep` command returns.

`pandas/step-reads-later-column` reports a read only when a later step adds the column with `join`. `join` raises on a column that exists, so the input frame cannot have it. A column that a later step adds with `assign` may come from the input, and the rule leaves that read alone.

Consequences. The Hamilton node reader (`nodes.rs`) and the warnings of the old reader (repeated formulas, a write to the given frame, a read from the frame before a chain, a stale docstring tree) did not return. Each needs its own rule and sample rows first. Both rules carry a refactor brief, because the fix moves or drops a step, and xpd cannot choose which.

Evidence. See `src/steps.rs`, `src/map.rs`, `samples/graph/steps_wrong_order.py` and `samples/pandas/step-order.py`. On the five `samples/graph/` files, `pipelines[]` equals `read.graph.pipelines` of `xpd 9.2.0 data-prep`, value for value.
