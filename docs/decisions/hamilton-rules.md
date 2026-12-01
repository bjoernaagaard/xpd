# Match the write to a Hamilton input before checking its scope

Status. Accepted.

`node-mutates-input` matches the write before it checks the surrounding function. For a direct write, the pattern binds the receiver as `$P` before the `inside` condition checks that it is a parameter. This also lets the rule report the line that mutates the shared input.

Consequences. A rewrite needs to add a copy in a separate statement at the start of the function or where an alias is bound. The match at the write cannot place that copy, so the rule offers guidance for a manual change.

Evidence. See `rules/hamilton/node-mutates-input.yml` and `rules/hamilton/node-mutates-input.md`.
