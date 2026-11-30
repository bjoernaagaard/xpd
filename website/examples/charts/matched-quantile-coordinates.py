import plotly.graph_objects as go


def load_data():
    """Return service times for shifts with different sample sizes."""
    return [
        ("Morning", 8),
        ("Morning", 12),
        ("Morning", 16),
        ("Morning", 20),
        ("Morning", 24),
        ("Evening", 8),
        ("Evening", 10),
        ("Evening", 12),
        ("Evening", 14),
        ("Evening", 16),
        ("Evening", 18),
        ("Evening", 20),
        ("Evening", 22),
        ("Evening", 24),
    ]


def value_table(data):
    return {"columns": ["Shift", "Service time (minutes)"], "rows": [list(row) for row in data]}


def _service_quantile_figure(morning, evening, morning_p, evening_p, subtitle):
    fig = go.Figure(
        go.Scatter(
            x=morning,
            y=evening,
            mode="markers",
            marker={"color": "#22628a", "size": 9},
            customdata=list(zip(morning_p, evening_p, strict=True)),
            hovertemplate=(
                "Morning %{x} min at %{customdata[0]:.0%}<br>"
                "Evening %{y} min at %{customdata[1]:.0%}<extra></extra>"
            ),
        )
    )
    fig.add_shape(type="line", x0=6, x1=26, y0=6, y1=26, line={"color": "#9ca3af", "dash": "dot"})
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Service time quantiles by shift", "subtitle": {"text": subtitle}},
        xaxis={"title": "Morning service time (minutes)", "range": [6, 26], "dtick": 4},
        yaxis={
            "title": "Evening service time (minutes)",
            "range": [6, 26],
            "dtick": 4,
            "scaleanchor": "x",
        },
        margin={"l": 68, "r": 24, "t": 78, "b": 62},
    )
    return fig


def _service_samples(data):
    return [
        sorted(minutes for group, minutes in data if group == shift)
        for shift in ("Morning", "Evening")
    ]


def _interpolated_service_quantile(sample, probability):
    position = probability * (len(sample) - 1)
    left = min(int(position), len(sample) - 2)
    return sample[left] + (position - left) * (sample[left + 1] - sample[left])


def make_before(data) -> go.Figure:
    morning, evening = _service_samples(data)
    ranks = list(range(len(morning)))
    morning_p = [rank / (len(morning) - 1) for rank in ranks]
    evening_p = [rank / (len(evening) - 1) for rank in ranks]
    return _service_quantile_figure(
        morning,
        evening[: len(morning)],
        morning_p,
        evening_p,
        "Matched by rank",
    )


def make_after(data) -> go.Figure:
    morning, evening = _service_samples(data)
    probabilities = [rank / (len(evening) - 1) for rank in range(len(evening))]
    morning_quantiles = [
        _interpolated_service_quantile(morning, probability) for probability in probabilities
    ]
    return _service_quantile_figure(
        morning_quantiles,
        evening,
        probabilities,
        probabilities,
        "Matched by percentile",
    )


EXAMPLE = {
    "source": "Illustrative service times for five morning jobs and nine evening jobs.",
    "question": "Are evening service times longer at comparable percentiles?",
    "book": {"quote": "typically must be computed by interpolation.", "page": 144},
    "before": {
        "caption": (
            "Matching ranks pairs different percentiles because the shifts have different "
            "sample sizes."
        ),
        "summary": (
            "The morning median of 16 minutes is paired with the evening 25th percentile of 12 "
            "minutes."
        ),
    },
    "after": {
        "caption": (
            "Linear interpolation supplies morning quantiles at the same probabilities as the "
            "evening quantiles."
        ),
        "summary": (
            "Both medians are 16 minutes and all nine matched pairs lie on the equality line."
        ),
    },
}
