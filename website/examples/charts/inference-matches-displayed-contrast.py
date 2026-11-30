from statistics import mean, stdev

import plotly.graph_objects as go


def load_data():
    """Return paired handling times in seconds by employee."""
    return [
        ("A", 50, 46),
        ("B", 62, 59),
        ("C", 44, 38),
        ("D", 71, 66),
        ("E", 56, 54),
    ]


def value_table(data):
    return {
        "columns": [
            "Employee",
            "Old workflow (seconds)",
            "New workflow (seconds)",
            "Seconds saved",
        ],
        "rows": [[name, old, new, old - new] for name, old, new in data],
    }


def _handling_time_figure(labels, samples, title, axis_title):
    centers = [mean(sample) for sample in samples]
    margins = [2.776 * stdev(sample) / len(sample) ** 0.5 for sample in samples]
    fig = go.Figure(
        go.Scatter(
            x=centers,
            y=labels,
            mode="markers",
            marker={"color": "#22628a", "size": 10},
            error_x={"array": margins, "color": "#22628a", "width": 5},
            customdata=margins,
            hovertemplate="%{y}<br>%{x:.1f} s ± %{customdata:.1f} s<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": title, "subtitle": {"text": "Means with 95% confidence intervals"}},
        xaxis_title=axis_title,
        yaxis_autorange="reversed",
        margin={"l": 120, "r": 24, "t": 78, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    _, old, new = zip(*data, strict=True)
    return _handling_time_figure(
        ["Old workflow", "New workflow"],
        [old, new],
        "Task handling time by workflow",
        "Time (seconds)",
    )


def make_after(data) -> go.Figure:
    names = [name for name, _, _ in data]
    seconds_saved = [old - new for _, old, new in data]
    fig = _handling_time_figure(
        ["Paired mean (95% CI)"],
        [seconds_saved],
        "Paired time savings",
        "Seconds saved with the new workflow",
    )
    fig.add_trace(
        go.Scatter(
            x=seconds_saved,
            y=[f"Employee {name}" for name in names],
            mode="markers",
            marker={"color": "#64748b", "size": 8},
            hovertemplate="%{y}<br>%{x} s saved<extra></extra>",
        )
    )
    fig.update_layout(showlegend=False)
    fig.update_xaxes(range=[-0.5, 7])
    fig.add_vline(x=0, line_color="#9ca3af", line_dash="dot")
    return fig


EXAMPLE = {
    "source": "Illustrative handling times for five employees who each tried both workflows.",
    "question": "How much faster is the new workflow when the same employees use both?",
    "book": {
        "quote": "either present the confidence intervals, or conduct the tests yourself",
        "page": 241,
    },
    "before": {
        "caption": (
            "The separate intervals show how precisely each workflow mean is estimated. "
            "Employee pairing matters when estimating the difference."
        ),
        "summary": "The old workflow averaged 56.6 seconds and the new one averaged 52.6 seconds.",
    },
    "after": {
        "caption": (
            "An interval around the mean of the paired savings shows the precision of the "
            "comparison directly."
        ),
        "summary": (
            "The new workflow saved an average of 4.0 seconds, with a 95 percent confidence "
            "interval of 2.0 to 6.0 seconds."
        ),
    },
}
