import plotly.graph_objects as go

TITLE = "Library loans by collection"
COLUMNS = ["Collection", "Level", "Loans"]


def load_data():
    return [
        ("Adult", "Collection", 420),
        ("Fiction", "Subset", 240),
        ("Nonfiction", "Subset", 180),
        ("Children", "Collection", 280),
        ("Picture books", "Subset", 190),
        ("Chapter books", "Subset", 90),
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
    rows = [(label, loans) for label, _, loans in data]
    return style_table(
        go.Figure(table_trace(["Collection", "Loans"], rows, ["left", "right"], [2, 1])),
        TITLE,
        height=300,
    )


def make_after(data) -> go.Figure:
    rows = [
        (f"<b>{label}</b>", f"<b>{loans}</b>")
        if level == "Collection"
        else (f"\u00a0\u00a0\u00a0\u00a0{label}", loans)
        for label, level, loans in data
    ]
    trace = table_trace(["Collection", "Loans"], rows, ["left", "right"], [2, 1])
    return style_table(go.Figure(trace), TITLE, height=300)


EXAMPLE = {
    "source": "Illustrative loan counts for two library collections and their subgroups.",
    "question": "Which rows belong to the Children collection?",
    "book": {"quote": "Row labels that are indented farther indicate subgroups", "page": 82},
    "before": {
        "caption": "Flat row labels give collection headings and subgroups the same weight "
        "and alignment.",
        "summary": "The Children collection has 280 loans, with 190 picture books and 90 "
        "chapter books.",
    },
    "after": {
        "caption": "Bold collection headings govern the indented categories "
        "directly beneath them.",
        "summary": "The Children collection has 280 loans, with 190 picture books and 90 "
        "chapter books.",
    },
}
