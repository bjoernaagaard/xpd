import plotly.graph_objects as go

TITLE = "Estimated changes in crop yield"
COLUMNS = ["Predictor", "Estimate (kg/ha)", "Standard error (kg/ha)"]


def load_data():
    return [
        ("Irrigation per 10 mm", 32, 5),
        ("Nitrogen per 10 kg/ha", 18, 10),
        ("Earlier planting per week", 12, 7),
        ("Field slope per degree", -8, 3),
        ("Prior cover crop", 24, 8),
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


def make_before(data) -> go.Figure:
    rows = [(label, estimate) for label, estimate, _ in data]
    return style_table(go.Figure(table_trace(COLUMNS[:2], rows, ["left", "right"], [2, 1])), TITLE)


def make_after(data) -> go.Figure:
    critical_value = 1.99
    rows = [
        (
            label,
            estimate,
            error,
            f"{estimate - critical_value * error:.1f} to {estimate + critical_value * error:.1f}",
        )
        for label, estimate, error in data
    ]
    columns = [*COLUMNS, "95% CI (kg/ha)"]
    fig = go.Figure(
        table_trace(columns, rows, ["left", "right", "right", "right"], [2, 1.15, 1.45, 1.3])
    )
    table_note(
        fig,
        "CI means confidence interval (two-sided t interval).<br>"
        "Linear regression: 86 fields, 80 residual degrees of freedom, R² = 0.62.",
    )
    return style_table(fig, TITLE, height=300, bottom=63)


EXAMPLE = {
    "source": ("Illustrative linear regression estimates and standard errors from 86 crop fields."),
    "question": "Does the 95 percent confidence interval for nitrogen include zero?",
    "book": {"quote": "it is difficult to perform tests other than", "page": 240},
    "before": {
        "caption": "The coefficient column gives direction and size but no measure of uncertainty.",
        "summary": "The estimated nitrogen effect is 18 kg/ha per additional 10 kg/ha applied.",
    },
    "after": {
        "caption": "Standard errors and confidence intervals sit beside their coefficients. "
        "The note gives the model fit and degrees of freedom.",
        "summary": "The nitrogen estimate is 18 kg/ha with an interval from minus 1.9 to "
        "37.9 kg/ha.",
    },
}
