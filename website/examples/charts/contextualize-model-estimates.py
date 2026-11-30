import plotly.graph_objects as go

TITLE = "Wait time by clinic"
COLUMNS = ["Clinic", "Observed mean (min)", "Adjusted mean (min)"]


def load_data():
    return [("Oak", 45, 38), ("Cedar", 37, 34), ("Birch", 33, 31), ("Elm", 28, 30), ("Ash", 24, 29)]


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


def table_note(fig, text, *, y=0, anchor="top", shift=-8):
    fig.add_annotation(
        text=text,
        x=0,
        y=y,
        xref="paper",
        yref="paper",
        xanchor="left",
        yanchor=anchor,
        yshift=shift,
        align="left",
        showarrow=False,
        font={"size": 12, "color": "#475569"},
    )


def make_before(data) -> go.Figure:
    rows = [(clinic, adjusted) for clinic, _, adjusted in data]
    return style_table(
        go.Figure(table_trace([COLUMNS[0], COLUMNS[2]], rows, ["left", "right"], [1, 2])), TITLE
    )


def make_after(data) -> go.Figure:
    fig = go.Figure(table_trace(COLUMNS, data, ["left", "right", "right"], [1, 2, 2]))
    table_note(fig, "Adjusted means use the same appointment-type mix for each clinic.")
    return style_table(fig, TITLE, height=282, bottom=44)


EXAMPLE = {
    "source": "Illustrative observed and appointment-type adjusted mean wait times for five "
    "clinics.",
    "question": "How much does adjustment change the mean wait at Oak?",
    "book": {"quote": "figure that is as close as possible to showing the raw data", "page": 348},
    "before": {
        "caption": "The adjusted means appear alone, so readers cannot see how far they "
        "moved from the observed minutes.",
        "summary": "Oak has an adjusted mean wait of 38 minutes.",
    },
    "after": {
        "caption": "Each clinic's observed mean sits beside its adjusted mean, in minutes "
        "on both sides.",
        "summary": "Oak has an observed mean of 45 minutes and an adjusted mean of 38 minutes.",
    },
}
