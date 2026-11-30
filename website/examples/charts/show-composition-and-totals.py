import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Canal", 90, 60),
        ("Central", 150, 50),
        ("Harbor", 60, 40),
        ("Ridge", 144, 36),
        ("South", 70, 70),
    ]


def value_table(data):
    return {
        "columns": ["Station", "Day shift", "Night shift"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    stations, days, nights = zip(*data, strict=True)
    totals = [day + night for day, night in zip(days, nights, strict=True)]
    fig = go.Figure()
    for label, counts, color in (
        ("Day shift", days, "#25638a"),
        ("Night shift", nights, "#a3cee0"),
    ):
        fig.add_bar(
            y=stations,
            x=[100 * count / total for count, total in zip(counts, totals, strict=True)],
            orientation="h",
            name=label,
            marker_color=color,
            hovertemplate="%{y}: %{x:.0f}%<extra>%{fullData.name}</extra>",
        )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Emergency calls by station and shift",
        barmode="stack",
        xaxis={"title": "Share of calls", "ticksuffix": "%", "range": [0, 100]},
        yaxis={"autorange": "reversed"},
        legend={"orientation": "h", "y": 1.02},
        margin={"l": 90, "r": 25, "t": 84, "b": 62},
    )
    return fig


def make_after(data) -> go.Figure:
    ranked = sorted(data, key=lambda row: row[1] + row[2], reverse=True)
    stations, days, nights = zip(*ranked, strict=True)
    totals = [day + night for day, night in zip(days, nights, strict=True)]
    fig = go.Figure()
    for axis, values in (("x", totals), ("x2", days), ("x3", nights)):
        fig.add_bar(
            x=values,
            y=stations,
            xaxis=axis,
            orientation="h",
            marker_color="#25638a",
            text=values,
            textposition="outside",
            cliponaxis=False,
            hoverinfo="skip",
        )
    scale = {"range": [0, 230], "tickvals": [0, 100, 200], "anchor": "y"}
    fig.update_layout(
        template="simple_white",
        font=FONT,
        showlegend=False,
        title="Emergency calls by station and shift",
        xaxis={**scale, "domain": [0, 0.28], "title": "All calls"},
        xaxis2={**scale, "domain": [0.36, 0.64], "title": "Day shift"},
        xaxis3={**scale, "domain": [0.72, 1], "title": "Night shift"},
        yaxis={"autorange": "reversed", "categoryorder": "array", "categoryarray": stations},
        margin={"l": 88, "r": 30, "t": 58, "b": 62},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative day and night emergency call counts at five stations for one month.",
    "question": "Which station handled the most calls, and which handled the most at night?",
    "book": {"quote": "include the absolute numbers for each category total", "page": 54},
    "before": {
        "caption": "Every stack has the same total length. Shares alone hide differences in call volume across stations.",
        "summary": "South has the largest night share at 50 percent, and Ridge has the largest day share at 80 percent.",
    },
    "after": {
        "caption": "Three aligned bar panels show totals and each shift with the same zero baseline and scale.",
        "summary": "Central handled the most calls at 200, and South handled the most night calls at 70.",
    },
}
