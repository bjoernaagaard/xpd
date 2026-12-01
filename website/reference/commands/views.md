Use `xpd views` when you build, revise, or review multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies, flows, and page-level narrative presentation. It checks small multiples, compound panel colors, equal-area choropleths, headlines, captions, provenance, and multi-figure coherence against the 69 view principles in `rules/xpd/present.yml`. See the [view review guide](../../guides/views/) and [view gallery](../../guides/view-examples/).

## Examples

```console
$ xpd views --questions --format json | jq '{workflow, questions: (.questions | length), findings: (.findings | length)}'
{
  "workflow": "views",
  "questions": 69,
  "findings": 27
}
```

## Exit status

| Exit code | Meaning |
| --- | --- |
| `0` | Ledger printed or run stage succeeded |
| `1` | Gate rejected a change or `finish` blocked on open fixes, remaining findings, or unanswered checklist items |
