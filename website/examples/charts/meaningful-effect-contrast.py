import plotly.graph_objects as go

TITLE = "Distance and courier time"
COLUMNS = ["Area", "Minutes per km", "Observed minimum (km)", "Observed maximum (km)"]


def load_data():
    return [
        ("Central", 2.4, 1, 9),
        ("East", 1.8, 2, 14),
        ("North", 2.1, 1, 13),
        ("South", 1.6, 2, 17),
        ("West", 2.0, 1, 11),
    ]


def value_table(data):
    return {"columns": COLUMNS, "rows": [list(row) for row in data]}


def table_trace(columns, rows, align, widths, *, row_height=28, header_height=34, fill="#ffffff"):
    return go.Table(
        columnwidth=widths,
        header={
            "values": [f"<b>{column}</b>" for column in columns],
            "align": align,
            "height": header_height,
            "fill": {"color": "#eef2f6"},
            "line": {"width": 0},
            "font": {"color": "#1f2937", "size": 13},
        },
        cells={
            "values": list(zip(*rows, strict=True)),
            "align": align,
            "height": row_height,
            "fill": {"color": fill},
            "line": {"width": 0},
            "font": {"color": "#1f2937", "size": 13},
        },
    )


def style_table(fig, title, *, height=280, top=60, bottom=16):
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": title, "x": 0.04, "xanchor": "left"},
        height=height,
        margin={"l": 24, "r": 24, "t": top, "b": bottom},
    )
    return fig


def make_before(data) -> go.Figure:
    increments = [1, 3, 2, 5, 4]
    rows = [
        (area, f"{slope * km:.1f}")
        for (area, slope, _, _), km in zip(data, increments, strict=True)
    ]
    return style_table(
        go.Figure(table_trace(["Area", "Added time (min)"], rows, ["left", "right"], [1, 2])), TITLE
    )


def make_after(data) -> go.Figure:
    rows = [(area, f"{low} to {high}", f"{slope * (7 - 2):.1f}") for area, slope, low, high in data]
    fig = go.Figure(
        table_trace(
            ["Area", "Observed range (km)", "Added time, 2 to 7 km (min)"],
            rows,
            ["left", "right", "right"],
            [1, 1.5, 2],
        )
    )
    return style_table(fig, TITLE)


EXAMPLE = {
    "source": "Illustrative courier distance ranges and model slopes for five areas.",
    "question": "Where does the same five kilometer increase add the most courier time?",
    "book": {"quote": "applying it to a contrast of specified size", "page": 402},
    "before": {
        "caption": "Each estimate uses a different distance increase, and the table gives "
        "no increments.",
        "summary": "The unlabelled contrasts give 2.4 minutes for Central and 8.0 for South.",
    },
    "after": {
        "caption": "Every estimate uses the move from 2 to 7 km, which fits the observed "
        "range in each area.",
        "summary": "Moving from 2 to 7 km adds 12.0 minutes in Central and 8.0 in South.",
    },
}
