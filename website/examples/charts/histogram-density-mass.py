import plotly.graph_objects as go


def load_data():
    """Return bin limits in minutes and observed call counts."""
    return [(0, 2, 6), (2, 4, 6), (4, 8, 6), (8, 12, 4), (12, 20, 2)]


def value_table(data):
    total = sum(count for _, _, count in data)
    return {
        "columns": [
            "Lower limit (min)",
            "Upper limit (min)",
            "Calls",
            "Probability density (per min)",
        ],
        "rows": [[lo, hi, count, count / ((hi - lo) * total)] for lo, hi, count in data],
    }


def _call_duration_histogram(data, heights, yaxis_title):
    lower, upper, counts = zip(*data, strict=True)
    fig = go.Figure(
        go.Bar(
            x=[(lo + hi) / 2 for lo, hi in zip(lower, upper, strict=True)],
            width=[hi - lo for lo, hi in zip(lower, upper, strict=True)],
            y=heights,
            marker={"color": "#347a9c", "line": {"color": "#ffffff", "width": 1}},
            customdata=list(zip(lower, upper, counts, strict=True)),
            hovertemplate=(
                "%{customdata[0]} to %{customdata[1]} min<br>%{customdata[2]} calls<extra></extra>"
            ),
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title_text="Support call duration",
        bargap=0,
        xaxis={"title": "Duration (minutes)", "dtick": 4},
        yaxis={"title": yaxis_title, "rangemode": "tozero"},
        margin={"l": 78, "r": 24, "t": 60, "b": 62},
    )
    return fig


def make_before(data) -> go.Figure:
    return _call_duration_histogram(data, [count for _, _, count in data], "Calls")


def make_after(data) -> go.Figure:
    total = sum(count for _, _, count in data)
    density = [count / ((hi - lo) * total) for lo, hi, count in data]
    return _call_duration_histogram(data, density, "Probability density (per minute)")


EXAMPLE = {
    "source": "Illustrative durations for 24 support calls grouped into five intervals.",
    "question": "What share of calls falls in each duration interval?",
    "book": {"quote": "area under the curve equals 1.", "page": 62},
    "before": {
        "caption": (
            "Raw count heights give wider bins more area even when they contain the same number "
            "of calls."
        ),
        "summary": (
            "The intervals from 2 to 4 and 4 to 8 minutes each contain six calls, but the "
            "second bar has twice the area."
        ),
    },
    "after": {
        "caption": (
            "Dividing by bin width and total calls makes bar area equal the share of calls in "
            "the bin."
        ),
        "summary": (
            "The two intervals each cover 25 percent of the total area, with heights of 0.125 "
            "and 0.0625 per minute."
        ),
    },
}
