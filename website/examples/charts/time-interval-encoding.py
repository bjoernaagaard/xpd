import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Canal", "2026-07-02", "2026-07-05"),
        ("Cedar", "2026-07-02", "2026-07-11"),
        ("Harbor", "2026-07-04", "2026-07-08"),
        ("Ridge", "2026-07-08", None),
        ("South", "2026-07-10", "2026-07-15"),
    ]


def value_table(data):
    return {
        "columns": ["Site", "Closed from", "Reopened on"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    sites, starts, ends = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=starts,
            y=sites,
            mode="markers",
            marker={"size": 10, "color": "#24688c"},
            customdata=[end or "Still closed" for end in ends],
            hovertemplate="%{y}<br>Closed %{x|%b %d}<br>Reopened: %{customdata}<extra></extra>",
        )
    )
    return _closure_layout(fig)


def make_after(data) -> go.Figure:
    fig = go.Figure()
    cutoff = "2026-07-16"
    for site, start, end in data:
        fig.add_scatter(
            x=[start, end or cutoff],
            y=[site, site],
            mode="lines+markers",
            marker={"symbol": ["circle", "circle" if end else "triangle-right"], "size": [7, 9]},
            line={"color": "#24688c", "width": 3},
            hoverinfo="skip",
        )
        if end is None:
            fig.add_annotation(
                x=cutoff, y=site, xshift=10, xanchor="left", text="Still closed", showarrow=False
            )
    return _closure_layout(fig)


def _closure_layout(fig):
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Footpath closures during July maintenance",
        showlegend=False,
        xaxis={
            "type": "date",
            "range": ["2026-07-01", "2026-07-21"],
            "tick0": "2026-07-02",
            "dtick": 345600000,
            "tickformat": "%b %d",
        },
        yaxis={
            "autorange": "reversed",
            "categoryorder": "array",
            "categoryarray": ["Canal", "Cedar", "Harbor", "Ridge", "South"],
        },
        margin={"l": 77, "r": 26, "t": 58, "b": 52},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative footpath closure and reopening dates as of July 16, 2026.",
    "question": "Which path stayed closed longer, Canal or Cedar, and was Ridge still closed?",
    "book": {
        "quote": "undefined parts and different granularities are indicated visually",
        "page": 260,
    },
    "before": {
        "caption": "Points mark closure starts only. Canal and Cedar appear identical unless the reader checks the reopening dates in the hover labels.",
        "summary": "Canal and Cedar both closed on July 2.",
    },
    "after": {
        "caption": "Each line spans the closure. A right-pointing marker shows that Ridge remained closed at the reporting cutoff.",
        "summary": "Canal reopened after 3 days and Cedar after 9 days. Ridge was still closed on July 16.",
    },
}
