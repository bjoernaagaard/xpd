import plotly.graph_objects as go

TITLE = "Household water consumption by district"
COLUMNS = ["District", "Mean daily consumption (L)", "Households"]


def load_data():
    return [
        ("South", 328, 124),
        ("East", 312, 112),
        ("West", 304, 110),
        ("North", 295, 106),
        ("Harbor", 276, 97),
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


def consumption_table(data):
    rows = [
        (f"{district} [a]" if district == "Harbor" else district, liters, count)
        for district, liters, count in data
    ]
    return go.Figure(table_trace(COLUMNS, rows, ["left", "right", "right"], [1, 2.3, 1]))


def make_before(data) -> go.Figure:
    fig = consumption_table(data)
    table_note(
        fig,
        "Occupied households with a working meter in July. Shared meters excluded.<br>"
        "[a] Harbor covers July 8 to 31 due to a meter outage.",
    )
    return style_table(fig, TITLE, height=310, bottom=65)


def make_after(data) -> go.Figure:
    fig = consumption_table(data)
    table_note(
        fig,
        "Occupied households with a working meter in July. Shared meters excluded.",
        y=1,
        anchor="bottom",
        shift=7,
    )
    table_note(fig, "[a] Harbor covers July 8 to 31 due to a meter outage.")
    return style_table(fig, TITLE, height=310, top=82, bottom=43)


EXAMPLE = {
    "source": "Illustrative July water meter readings for five districts.",
    "question": "Which households are included, and why does Harbor cover fewer days?",
    "book": {"quote": "universe qualification is identical for all tables.", "page": 40},
    "before": {
        "caption": "The note below the table mixes the inclusion rule for all districts "
        "with the Harbor exception.",
        "summary": "Harbor averaged 276 liters per day across 97 households during its "
        "shortened reporting period.",
    },
    "after": {
        "caption": "A headnote gives the inclusion rule above the readings. The Harbor "
        "exception stays keyed to its row.",
        "summary": "Harbor averaged 276 liters per day across 97 households during its "
        "shortened reporting period.",
    },
}
