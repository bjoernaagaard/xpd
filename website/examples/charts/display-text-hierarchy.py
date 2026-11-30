import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 22),
        ("Feb", 21),
        ("Mar", 20),
        ("Apr", 17),
        ("May", 18),
        ("Jun", 16),
    ]


def value_table(data):
    return {
        "columns": ["Month", "Median repair time (hours)"],
        "rows": [list(row) for row in data],
    }


def _repair_time_chart(data) -> go.Figure:
    periods, values = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(x=periods, y=values, mode="lines+markers", line={"color": "#246487"})
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Equipment repair time", "x": 0.08},
        xaxis={"title": "Month", "tickmode": "array", "tickvals": list(periods), "tickangle": 0},
        yaxis_title="Median time (hours)",
        margin={"l": 68, "r": 28, "t": 80, "b": 65},
    )
    return fig


def _add_repair_note(fig, text, y, size):
    fig.add_annotation(
        x=0,
        y=y,
        xref="paper",
        yref="paper",
        xanchor="left",
        yanchor="middle",
        text=text,
        showarrow=False,
        font={"size": size},
    )


def make_before(data) -> go.Figure:
    fig = _repair_time_chart(data)
    fig.update_layout(title_font_size=16, margin={"l": 68, "r": 28, "t": 110, "b": 105})
    _add_repair_note(fig, "<b>Reopened tickets are excluded.</b>", 1.12, 16)
    _add_repair_note(fig, "<b>Field service, first half of 2026</b>", -0.28, 16)
    return fig


def make_after(data) -> go.Figure:
    fig = _repair_time_chart(data)
    fig.update_layout(
        title_font_size=21,
        title_subtitle={"text": "Field service, first half of 2026", "font": {"size": 14}},
        margin={"l": 68, "r": 28, "t": 88, "b": 105},
    )
    _add_repair_note(fig, "Reopened tickets are excluded.", -0.25, 12)
    return fig


EXAMPLE = {
    "source": "Illustrative monthly repair times for a field service team.",
    "question": "What period does the chart cover, and which tickets does it include?",
    "book": {"quote": "the spatial separation between the title and subtitle", "page": 132},
    "before": {
        "caption": (
            "A bold exclusion note sits beside the title while the reporting period is separated "
            "from it below the chart."
        ),
        "summary": "The median repair time fell from 22 hours in January to 16 in June.",
    },
    "after": {
        "caption": (
            "The reporting period sits under the title. The smaller exclusion note follows the "
            "chart."
        ),
        "summary": "The median repair time fell from 22 hours in January to 16 in June.",
    },
}
