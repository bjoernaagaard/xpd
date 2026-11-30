import plotly.graph_objects as go

TITLE = "Meals served by program"
COLUMNS = ["Program", "Site", "Meals"]


def load_data():
    return [
        ("School", "Maple", 140),
        ("School", "Oak", 120),
        ("School", "Pine", 160),
        ("Community", "Cedar", 80),
        ("Community", "Elm", 100),
        ("Community", "Willow", 110),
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
    return style_table(
        go.Figure(table_trace(COLUMNS, data, ["left", "left", "right"], [1, 1, 1])),
        TITLE,
        height=300,
    )


def make_after(data) -> go.Figure:
    rows = []
    for program in dict.fromkeys(row[0] for row in data):
        group = [row for row in data if row[0] == program]
        rows.extend(group)
        rows.append((f"<b>{program} subtotal</b>", "", f"<b>{sum(row[2] for row in group):,}</b>"))
    rows.append(("<b>All programs</b>", "", f"<b>{sum(row[2] for row in data):,}</b>"))
    trace = table_trace(COLUMNS, rows, ["left", "left", "right"], [1.6, 1, 1])
    return style_table(go.Figure(trace), TITLE, height=380)


EXAMPLE = {
    "source": "Illustrative meal counts from six sites in two programs.",
    "question": "How many meals did each program serve, and what was the combined total?",
    "book": {"quote": "Major totals, in most instances, are virtually essential", "page": 128},
    "before": {
        "caption": "Only site counts are visible. Readers must add rows to compare "
        "programs or find the overall number.",
        "summary": "The six site counts range from 80 meals at Cedar to 160 at Pine.",
    },
    "after": {
        "caption": "Each group ends with a bold labeled subtotal. The overall total "
        "occupies the last row.",
        "summary": "School sites served 420 meals, community sites served 290, and all "
        "sites served 710.",
    },
}
