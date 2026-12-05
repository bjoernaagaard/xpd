Survey `charts`, `tables`, and `views` together, recommend which data presentation tracks have signal, and coordinate running any subset or all three without merging their gates.

| Track | Command | What it covers |
| --- | --- | --- |
| Charts | `xpd charts` | Single-panel statistical charts in Plotly, Matplotlib, Seaborn, pandas, and JavaScript or TypeScript Plotly |
| Tables | `xpd tables` | Presentation tables and data grids in Plotly `go.Table`, Dash AG Grid, and AG Grid React or Community |
| Views | `xpd views` | Multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies, flows, and report narrative |

## Examples

```console
$ xpd present --help
...
```

## Exit status

`0` when triage or coordination completes cleanly. `2` when xpd cannot read the repository or a durable workflow fails.
