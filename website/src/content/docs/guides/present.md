---
title: Coordinate charts, tables, views, and animations with xpd present
description: Triage a repository across xpd charts, xpd tables, xpd views, and xpd animate and coordinate multi-track presentation reviews without merging their gates.
sidebar:
  order: 1
---

Run `xpd present <paths>` to survey all four data visualization and presentation tracks in parallel, check any recorded ledger debt, and see which tracks have artifacts or findings in the selected files.

| Track | Command | What it owns |
| --- | --- | --- |
| Charts | [`xpd charts`](../charts/) | Single-panel statistical charts across Plotly, Matplotlib, Seaborn, pandas, and JavaScript or TypeScript Plotly |
| Tables | [`xpd tables`](../tables/) | Presentation tables and data grids in Plotly `go.Table`, Dash AG Grid, and AG Grid React or Community |
| Views | [`xpd views`](../views/) | Multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies, flows, and report narrative |
| Animate | [`xpd animate`](../animate/) | Editable `ManimGX` motion explainers, previews, and final renders |

## Triage a project

```python title="summary.py"
import plotly.graph_objects as go


def region_table():
    return go.Figure(
        go.Table(
            header={"values": ["region_name", "TOTAL_REVENUE"]},
            cells={"values": [["North", "South"], [12.3456, 8.9]]},
        )
    )
```

```console
$ xpd present summary.py --format text
xpd present: recommended tracks: tables, views
  [RECOMMENDED] tables   (xpd tables) — 2 static findings and 43 checklist items across presentation tables, AG Grid formatting, alignment, borders, ordering, and grouping
  [RECOMMENDED] views    (xpd views) — 0 static findings; 34 checklist items for detected artifacts across multi-panel layouts, dashboards, geospatial maps, networks, hierarchies, flows, and report narrative
  [optional] charts   (xpd charts) — 0 detected artifacts; optional when authoring single-panel statistical charts, scales, distributions, color safety, and uncertainty
  [optional] animate  (xpd animate) — 0 ManimGX scenes detected; optional when creating ManimGX motion explainers, previews, and final renders
Start recommended: xpd present start summary.py --workflows tables,views
Or start all four: xpd present start summary.py --all
```

## Durable multi-track coordination

Use `xpd present start`, `select`, `advance`, `status`, and `resume` to track progress across selected tracks while each track keeps its own isolated review ledger or render run.

1. Run `xpd present start <paths>` to scan all four tracks and record a durable coordination run.
2. Run `xpd present select <run> --workflows charts,tables` (or `--all`) to lock the tracks for the session.
3. Work through the active track using its own command (`xpd charts start`, `xpd tables start`, `xpd views start`, or `xpd animate start`).
4. Run `xpd present advance <run>` (with optional `--skip` or `--note`) after each track completes to move to the next track. `advance` refuses a track whose recorded ledger is still running, so finish the ledger first or pass `--skip` with `--note`.

A selected track with no chart, table, or view in the files points at `xpd <track> create start <spec.json>`, which scaffolds a new one from a declared spec. See [Create a chart from a spec](../charts/#create-a-chart-from-a-spec).
