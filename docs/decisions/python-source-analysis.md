# Resolve Python names before linking pipeline and Hamilton steps

Status. Accepted.

The import lookup can accept references after a sole module-level import without walking lexical scopes. If another binding exists, the lookup checks statement order and scope. A free name is resolved when a function runs, so a later reassignment can defeat an earlier import. Following a parameter through calls visits each binding once to avoid cycles when a function passes the parameter to itself.

The dataflow graph reads functions run as pipeline steps separately from Hamilton nodes unless the module also imports Hamilton. Python binds repeated definitions to the last definition. Hamilton applies a function decorated with `@mutate` to the named nodes and creates no separate node for the function. Hamilton's config decorators use the name up to the last double underscore, and a trailing underscore on an external input can deliberately distinguish it from a similarly named node.

Consequences. A function used as a step in another pipeline is represented by that step. A column joined by a later step is absent at the start, so an earlier read is reported. The comparison for repeated formulas sorts terms of addition and multiplication so that reordered numeric terms can match.

Evidence. See `src/names.rs`, `src/graph.rs`, `src/nodes.rs` and `src/steps.rs`.
