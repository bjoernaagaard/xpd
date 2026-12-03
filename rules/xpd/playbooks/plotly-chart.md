# A plotly chart that passes the plotly pack and the chart review

A chart in the house style follows the plotly rules and the multi-book `xpd charts` catalog grounded in Tufte (2001), Cleveland (1994), and Wilke (2019). Default to the **Warm Editorial** `go.layout.Template` below (warm `#FFF7ED` parchment canvas, serif headline with muted subtitle, faint horizontal value-axis gridlines only, and a muted colorblind-safe palette) rather than Plotly's tinted stock theme or stark bare `"simple_white"`. Users expect you to proactively assist with visual styling: if the user has not chosen a theme or dislikes Warm Editorial or the other passing presets (Slate Dark `"plotly_dark+xgridoff"`, Soft Grid `"plotly_white+xgridoff"`, or Transparent host-matched `rgba(0,0,0,0)`), suggest alternatives and help tailor a custom non-tinted theme (canvas, typography, faint directional grid, and CVD-safe palette) for their report or app. Give titles a subtitle when context helps, label lines directly with range padding so labels never clip, format hover and tick values, and style `go.Table` with matching header and cell alignment and no heavy gray chrome.

## Theme selection and user assistance

Users expect you to help pick and tailor the visual theme rather than forcing bare `"simple_white"` or leaving them stuck with a look they dislike. Start with **Warm Editorial** when no style is specified. If the user dislikes Warm Editorial or any preset below, proactively suggest alternatives and help design a custom non-tinted theme (surface color, typography, faint directional gridlines, and a CVD-safe palette) that fits their report, app, or audience.

| Theme option | Best fit | Plotly setup |
| --- | --- | --- |
| **Warm Editorial** (house default) | Reports, notebooks, memos, PDFs | Custom `pio.templates["warm_editorial"]` with `#FFF7ED` surface, serif title, faint `#E7DDD2` y-only grid, and muted palette |
| **Slate Dark** | Dashboards, developer tools, dark UIs | `pio.templates.default = "plotly_dark+xgridoff"` with `#0F172A` surface and `#1E293B` y-only grid |
| **Soft Grid** | Clean light apps needing horizontal guides | `pio.templates.default = "plotly_white+xgridoff"` with `#F8FAFC` surface and `#E2E8F0` y-only grid |
| **Transparent (host-matched)** | Embedded Dash, Streamlit, or React cards | `paper_bgcolor="rgba(0,0,0,0)"`, `plot_bgcolor="rgba(0,0,0,0)"`, `xaxis_showgrid=False`, matched to host ink |

Check the `packages` inventory printed by `xpd charts`, `xpd tables`, and `xpd views` (`plotly`, `great-tables`, `dash`, `dash-ag-grid`, `matplotlib`, `seaborn`); if a fitting package is missing, ask the user whether to install it before falling back to manual code.

## Asks

- improve the charts I am generating
- improve my charts
- make my plotly figure better
- implement a plotly chart from scratch based on our ruleset derived from the book
- make a chart, a plot or a graph that follows the plotly rules
- review the charts of my dashboard against Tufte's book
- review a matplotlib or seaborn figure and redraw it in plotly

## Code

```python
"""A line chart of monthly revenue for each region, drawn with the Warm Editorial template.

Default to Warm Editorial (#FFF7ED parchment, serif title, faint horizontal y-only gridlines, and
a muted CVD-safe palette). Users expect proactive theme help: if they have not chosen a style or
dislike Warm Editorial or the other passing presets (Slate Dark "plotly_dark+xgridoff", Soft Grid
"plotly_white+xgridoff", Transparent host-matched rgba(0,0,0,0)), suggest options and tailor a
custom non-tinted template with them. Each line carries its name at its last point with explicit
axis padding so labels never collide with axes or ticks.
"""

import pandas as pd
import plotly.graph_objects as go
import plotly.io as pio

WARM_EDITORIAL_PALETTE = [
    "#0F766E",
    "#C2410C",
    "#1D4ED8",
    "#A16207",
    "#7E22CE",
    "#475569",
    "#0369A1",
    "#1C1917",
]

pio.templates["warm_editorial"] = go.layout.Template(
    layout=go.Layout(
        colorway=WARM_EDITORIAL_PALETTE,
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "size": 12, "color": "#1C1917"},
        title={
            "x": 0,
            "xanchor": "left",
            "font": {"family": "Georgia, 'Times New Roman', serif", "size": 17, "color": "#1C1917"},
            "subtitle": {"font": {"size": 12, "color": "#78716C"}},
        },
        paper_bgcolor="#FFF7ED",
        plot_bgcolor="#FFF7ED",
        hovermode="x unified",
        hoverlabel={"bgcolor": "#FFFBF5", "bordercolor": "#E7DDD2", "font": {"color": "#1C1917"}},
        xaxis={
            "showgrid": False,
            "showline": True,
            "linecolor": "#A8A29E",
            "tickcolor": "#A8A29E",
            "tickfont": {"color": "#78716C"},
            "automargin": True,
        },
        yaxis={
            "showgrid": True,
            "gridcolor": "#E7DDD2",
            "gridwidth": 1,
            "showline": False,
            "tickcolor": "#A8A29E",
            "tickfont": {"color": "#78716C"},
            "zeroline": False,
            "automargin": True,
        },
    )
)
pio.templates.default = "warm_editorial"


def revenue_chart(revenue: pd.DataFrame) -> go.Figure:
    fig = go.Figure()
    dashes = ("solid", "dash", "dot", "dashdot")
    for idx, (region, months) in enumerate(revenue.sort_values("month").groupby("region")):
        color = WARM_EDITORIAL_PALETTE[idx % len(WARM_EDITORIAL_PALETTE)]
        trace = go.Scatter(
            x=months["month"],
            y=months["revenue"],
            name=str(region),
            mode="lines",
            line={"width": 2.2, "color": color, "dash": dashes[idx % len(dashes)]},
            hovertemplate="%{y:.1f}M EUR<extra>%{fullData.name}</extra>",
        )
        fig.add_trace(trace)
        fig.add_annotation(
            x=months["month"].iloc[-1],
            y=float(months["revenue"].iloc[-1]),
            text=str(region),
            showarrow=False,
            xanchor="left",
            xshift=6,
            font={"color": color, "size": 12},
        )
    ymax = float(revenue["revenue"].max())
    return fig.update_layout(
        title={
            "text": "Monthly revenue by region",
            "subtitle": {"text": "Constant 2024 euro (millions)"},
        },
        xaxis_title="Month",
        yaxis_title="Revenue (million 2024 EUR)",
        yaxis_range=[0, ymax * 1.12],
        yaxis_tickformat=".0f",
        showlegend=False,
        margin={"l": 64, "r": 84, "t": 72, "b": 48},
    )


def summary_table(rows: list[tuple[str, float, float]]) -> go.Figure:
    """Minimal Warm Editorial go.Table with matching header and cell alignment and no gray chrome."""
    align = ["left", "right", "right"]
    table = go.Table(
        header={
            "values": ["Region", "Median revenue (M EUR)", "Orders"],
            "align": align,
            "fill": {"color": "#F5ECE2"},
            "line": {"color": "#D6C7B7", "width": 1},
            "font": {"color": "#1C1917", "size": 12},
            "height": 32,
        },
        cells={
            "values": list(zip(*rows, strict=True)),
            "align": align,
            "format": ["", ".2f", ",d"],
            "fill": {"color": "#FFF7ED"},
            "line": {"width": 0},
            "font": {"color": "#1C1917", "size": 12},
            "height": 28,
        },
    )
    return go.Figure(table).update_layout(
        height=32 + 28 * len(rows) + 40,
        margin={"l": 0, "r": 0, "t": 16, "b": 8},
    )
```

## Commands

1. `xpd present <paths> --format json` surveys `charts`, `tables`, `views`, and `animate` in parallel and recommends which tracks fit the files.
2. `xpd charts <file> --format json` reviews single-panel statistical charts; `xpd tables <file> --format json` reviews presentation tables and AG Grid; `xpd views <file> --format json` reviews multi-panel layouts, maps, networks, hierarchies, flows, and report narrative. To scaffold a report page from category and value columns, use `xpd views create start <spec.json>` with form `view` and task `layout-and-type`.
3. Pass `--adapter <adapter.py>` to `xpd charts`, `xpd tables`, or `xpd views` to measure rendered figures and tables across all 14 runtime facts in Rust.
4. `xpd charts start <paths> --check "<tests>" --adapter <adapter.py>` (or `xpd tables start` / `xpd views start`) starts a recorded review ledger so `plan`, `gate`, and `finish` verify every fix and every checklist item.
5. `xpd rules --rule plotly --format json` gives the documentation of each plotly rule, with the page of the book, the plotly code to write, and the review questions that the rule reports.
6. `xpd find "<chart form>" --kind rule` names the rule for a form, such as "small multiples" or "pie chart".

## Rules

- plotly/default-template
- plotly/legend-instead-of-labels
- plotly/axis-title-column-name
- plotly/bar-axis-without-zero
- plotly/area-axis-without-zero
- plotly/explicit-grid
- plotly/boxed-axis-frame
- plotly/redundant-color
- plotly/rainbow-colorscale
- plotly/pie-chart
- plotly/rotated-tick-labels
- plotly/all-caps-title
