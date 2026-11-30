import itertools

import plotly.graph_objects as go


def load_data():
    """Return successive fill volumes in milliliters."""
    return [
        467,
        472,
        479,
        481,
        484,
        488,
        491,
        494,
        497,
        499,
        502,
        504,
        506,
        509,
        512,
        515,
        520,
        526,
        531,
        537,
    ]


def value_table(data):
    return {
        "columns": ["Bottle", "Fill volume (mL)"],
        "rows": [[index, volume] for index, volume in enumerate(data, start=1)],
    }


def _fill_volume_histogram(data, width, gap):
    edges = range(460, 541, width)
    bins = list(itertools.pairwise(edges))
    fig = go.Figure(
        go.Bar(
            x=[(lo + hi) / 2 for lo, hi in bins],
            y=[sum(lo <= volume < hi for volume in data) for lo, hi in bins],
            width=width * (1 - gap),
            marker={"color": "#347a9c", "line": {"color": "#ffffff", "width": 1}},
            customdata=bins,
            hovertemplate="%{customdata[0]} to %{customdata[1]} mL<br>%{y} bottles<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title_text="Bottle fill volumes",
        bargap=0,
        xaxis={"title": "Fill volume (mL)", "range": [460, 540], "dtick": 20},
        yaxis={"title": "Bottles", "range": [0, 9], "dtick": 2},
        margin={"l": 60, "r": 24, "t": 60, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    return _fill_volume_histogram(data, width=4, gap=0.45)


def make_after(data) -> go.Figure:
    return _fill_volume_histogram(data, width=16, gap=0)


EXAMPLE = {
    "source": "Illustrative fill volumes from 20 bottles on a production line.",
    "question": "Where are fill volumes most concentrated?",
    "book": {
        "quote": "It should be remembered that a histogram reduces the information in the",
        "page": 135,
    },
    "before": {
        "caption": (
            "Narrow bins leave many empty intervals, and gaps between neighboring bars make the "
            "distribution look more fragmented."
        ),
        "summary": (
            "The 20 bottles are split among twenty 4 mL bins with at most two bottles per bin."
        ),
    },
    "after": {
        "caption": "Five adjoining 16 mL bins show the concentration near 500 mL.",
        "summary": (
            "Six bottles fall from 492 to under 508 mL and five fall from 476 to under 492 mL."
        ),
    },
}
