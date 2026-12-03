# Shared gallery examples

Use one Python file per figure pair. Start with `hierarchy-1.py`. Define
`load_data()`, `make_before(data)` and `make_after(data)`. An optional
`value_table(data)` returns a dictionary with column headers and rows.

Assign a literal dictionary to `EXAMPLE`. Give the pair a figure `kind`,
a data `source`, and a `summary` under both `before` and `after`. Under
`principles`, key each entry by its CLI principle ID. Each entry supplies
a `question`, a `book` with its exact `quote` and positive integer `page`,
and a `caption` under both `before` and `after`.

Choose one to five principles from the same workflow. Remove their old
files from `../charts/` in the same commit. The catalog checks ownership
across both directories. Each principle keeps its gallery card and URL.

The before must trigger every member finding kind that its workflow can report
(`xpd <workflow> --questions` lists them under `findings`) and fail each applicable
principle's predicate. The after must clear those findings, pass all predicates
and satisfy the gallery's other review checks. Member exemptions apply to the
pair. For a judgment principle, describe the visible defect and its correction
in the two captions.

Run the full site check from the repository root with `mise run docs`.
After that build, regenerate just the gallery example containing a principle
with the command below. This replaces local generated gallery output with
the selection. Run the full build again to restore the complete site.

```sh
node website/scripts/chart-examples.mjs --id hierarchy-display-form --xpd target/debug/xpd --python website/.mcp-venv/bin/python
```
