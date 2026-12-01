import plotly.graph_objects as go

YEARS = list(range(2012, 2024))
NOTE = (
    "Ridership fell by more than half in 2020 when offices closed, and it has recovered "
    "each year since, but it was still about a tenth below the 2019 peak in 2023 because "
    "many riders now travel to work three days a week."
)


def load_data():
    riders = [61, 63, 66, 68, 71, 73, 76, 78, 35, 49, 62, 70]
    return list(zip(YEARS, riders, strict=True))


def value_table(data):
    return {"columns": ["Year", "Riders (millions)"], "rows": [list(row) for row in data]}


def _wrap(text, width):
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + 1 + len(word) > width:
            lines.append(line)
            line = word
        else:
            line = f"{line} {word}".strip()
    return "<br>".join([*lines, line])


def _ridership(data, note, bottom) -> go.Figure:
    years, riders = zip(*data, strict=True)
    fig = go.Figure(go.Scatter(x=years, y=riders, mode="lines+markers", line={"color": "#246487"}))
    fig.add_annotation(
        x=0,
        y=-0.2,
        xref="paper",
        yref="paper",
        xanchor="left",
        yanchor="top",
        align="left",
        text=note,
        showarrow=False,
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Yearly riders on the city rail network", "x": 0.02},
        xaxis={"dtick": 1, "tickangle": 0},
        yaxis={"title": "Riders (millions)", "rangemode": "tozero"},
        showlegend=False,
        width=1150,
        height=460,
        margin={"l": 64, "r": 24, "t": 72, "b": bottom},
    )
    return fig


def make_before(data) -> go.Figure:
    return _ridership(data, NOTE, 96)


def make_after(data) -> go.Figure:
    return _ridership(data, _wrap(NOTE, 66), 150)


EXAMPLE = {
    "source": "Illustrative yearly ridership for a city rail network.",
    "question": "Has ridership recovered to its level before 2020?",
    "book": {
        "quote": "The average line length should be 45-90 characters (including spaces).",
        "page": 6,
    },
    "before": {
        "caption": "The note under the chart runs as one line of more than 200 characters "
        "across the full width of the figure.",
        "summary": "Riders fell from 78 million in 2019 to 35 million in 2020 and reached "
        "70 million in 2023.",
    },
    "after": {
        "caption": "The same note is broken into lines of at most 66 characters.",
        "summary": "Riders fell from 78 million in 2019 to 35 million in 2020 and reached "
        "70 million in 2023.",
    },
}
