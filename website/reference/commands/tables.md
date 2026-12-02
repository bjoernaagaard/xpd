Use `xpd tables` when you build, revise, or review presentation tables and data grids in Python (great-tables `GT`, pandas `Styler`, Plotly `go.Table`, Dash AG Grid) or JavaScript and TypeScript (`ag-grid-react`, `ag-grid-community`, Plotly table traces). It checks vertical rules, zebra striping, number formatting, decimal alignment, topical row grouping, raw headers, zero-versus-missing clarity, titles and source notes, spanners, totals, and cell padding against the 45 tabular principles in `rules/xpd/present.yml`. See the [table review guide](../../guides/tables/) and [table gallery](../../guides/table-examples/).

## Examples

```console
$ xpd tables --questions --format json | jq '{workflow, questions: (.questions | length), findings: (.findings | length)}'
{
  "workflow": "tables",
  "questions": 45,
  "findings": 14
}
```

## Create from a spec

`xpd tables create start <spec.json>` makes a new table from a declared spec as a durable run that routes the reader task to a form, scaffolds the file, renders and measures it, and asks the scoped review questions. See [`xpd tables create`](./create/).

## Exit status

| Exit code | Meaning |
| --- | --- |
| `0` | Ledger printed or run stage succeeded |
| `1` | Gate rejected a change or `finish` blocked on open fixes, remaining findings, or unanswered checklist items |
