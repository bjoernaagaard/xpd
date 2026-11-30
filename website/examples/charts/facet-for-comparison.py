import plotly.graph_objects as go

Row = tuple[int, str, int]


def value_table(data: list[Row]) -> dict[str, list]:
    return {"columns": ["Week", "Bus route", "Late buses (%)"], "rows": [list(row) for row in data]}


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Late buses by route over four weeks", "x": 0.02, "xanchor": "left"},
        margin={"l": 72, "r": 32, "t": 84, "b": 64},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    return [
        (1, "Airport", 20),
        (1, "Crosstown", 7),
        (1, "Harbor", 12),
        (2, "Airport", 16),
        (2, "Crosstown", 10),
        (2, "Harbor", 11),
        (3, "Airport", 11),
        (3, "Crosstown", 14),
        (3, "Harbor", 13),
        (4, "Airport", 8),
        (4, "Crosstown", 17),
        (4, "Harbor", 12),
    ]


def _route_panels(data: list[Row], facet_column: int, x_column: int, x_title: str) -> go.Figure:
    panels = list(dict.fromkeys(row[facet_column] for row in data))
    fig = go.Figure()
    for index, panel in enumerate(panels):
        suffix = str(index + 1) if index else ""
        left = index / len(panels)
        right = (index + 1) / len(panels) - 0.06
        rows = [row for row in data if row[facet_column] == panel]
        x_values = [row[x_column] for row in rows]
        fig.add_scatter(
            x=x_values,
            y=[row[2] for row in rows],
            xaxis=f"x{suffix}",
            yaxis="y",
            mode="lines+markers" if x_column == 0 else "markers",
            marker={"color": "#226391", "size": 8},
            line={"color": "#226391"},
        )
        fig.update_layout(
            {
                f"xaxis{suffix}": {
                    "domain": [left, right],
                    "anchor": "y",
                    "tickvals": x_values,
                    "tickangle": 0,
                    "tickfont": {"size": 10},
                },
            }
        )
        fig.add_annotation(
            x=(left + right) / 2,
            y=1.03,
            xref="paper",
            yref="paper",
            text=f"Week {panel}" if facet_column == 0 else panel,
            showarrow=False,
        )
    fig.add_annotation(x=0.47, y=-0.20, xref="paper", yref="paper", text=x_title, showarrow=False)
    return _style_figure(fig, yaxis={"title": "Late buses (%)", "range": [0, 24], "dtick": 5})


def make_before(data: list[Row]) -> go.Figure:
    return _route_panels(data, 0, 1, "Bus route")


def make_after(data: list[Row]) -> go.Figure:
    return _route_panels(data, 1, 0, "Week")


EXAMPLE = {
    "source": "Illustrative data for a transit service review.",
    "question": "Which routes are getting more reliable over time?",
    "book": {
        "quote": "Coplot intervals must be chosen to compromise between two competing criteria",
        "page": 200,
    },
    "before": {
        "caption": (
            "A separate panel for each week makes readers jump between panels to "
            "reconstruct a route's trend."
        ),
        "summary": (
            "Airport late buses fall from 20 to 8 percent, while Crosstown rises from 7 "
            "to 17 percent."
        ),
    },
    "after": {
        "caption": (
            "A panel for each route keeps its weekly trend together, and identical "
            "vertical ranges support comparisons between routes."
        ),
        "summary": (
            "Airport late buses fall from 20 to 8 percent, while Crosstown rises from 7 "
            "to 17 percent."
        ),
    },
}
