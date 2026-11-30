import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 400, 440),
        ("Feb", 500, 475),
        ("Mar", 600, 660),
        ("Apr", 500, 600),
        ("May", 400, 420),
        ("Jun", 600, 540),
    ]


def value_table(data):
    return {
        "columns": ["Month", "Calls in 2025", "Calls in 2026"],
        "rows": [list(row) for row in data],
    }


def _call_volume_change_chart(data) -> go.Figure:
    months, prior_calls, current_calls = zip(*data, strict=True)
    changes = [
        (current - prior) / prior for prior, current in zip(prior_calls, current_calls, strict=True)
    ]
    fig = go.Figure(
        go.Bar(
            x=months,
            y=changes,
            marker_color="#246487",
            hovertemplate="%{x}: %{y:+.0%}<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Help desk call volume", "x": 0.08},
        yaxis={"title": "Change in calls", "tickformat": ".0%", "range": [-0.15, 0.25]},
        margin={"l": 76, "r": 28, "t": 84, "b": 48},
    )
    return fig


def make_before(data) -> go.Figure:
    return _call_volume_change_chart(data)


def make_after(data) -> go.Figure:
    fig = _call_volume_change_chart(data)
    fig.update_layout(title_subtitle_text="Each month in 2026 compared with the same month in 2025")
    fig.update_yaxes(title_text="Change from 2025")
    return fig


EXAMPLE = {
    "source": "Illustrative monthly call counts from a help desk in 2025 and 2026.",
    "question": "What period is the 20 percent increase in April measured against?",
    "book": {"quote": "Positive or negative amounts relative to the reference values", "page": 103},
    "before": {
        "caption": (
            "The chart gives percentage changes without saying which period supplied the "
            "denominator."
        ),
        "summary": "The April bar shows a 20 percent increase.",
    },
    "after": {
        "caption": "The subtitle names the same month in 2025 as the denominator for each change.",
        "summary": "April call volume increased 20 percent, from 500 in 2025 to 600 in 2026.",
    },
}
