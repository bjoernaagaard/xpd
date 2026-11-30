import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Electrical", "Wiring", 95),
        ("Mechanical", "Brakes", 96),
        ("Electrical", "Lighting", 89),
        ("Mechanical", "Steering", 90),
        ("Electrical", "Battery", 92),
        ("Mechanical", "Suspension", 93),
    ]


def value_table(data):
    return {
        "columns": ["Inspection type", "Inspection", "Passed (%)"],
        "rows": [list(row) for row in data],
    }


def _inspection_results(data, *, group_types):
    fig = go.Figure()
    types, inspections, rates = zip(*data, strict=True)
    positions = list(range(len(data)))
    if group_types:
        positions = [0, 1, 2, 4, 5, 6]
    fig.add_bar(
        x=rates,
        y=positions,
        orientation="h",
        text=[f"{rate}%" for rate in rates],
        textposition="outside",
        cliponaxis=False,
        customdata=list(zip(inspections, types, strict=True)),
        hovertemplate="%{customdata[0]} (%{customdata[1]}): %{x}%<extra></extra>",
        marker_color="#377b9e",
    )
    if group_types:
        for label, position in (("Electrical", -0.85), ("Mechanical", 3.15)):
            fig.add_annotation(
                x=0,
                xref="paper",
                y=position,
                text=f"<b>{label}</b>",
                showarrow=False,
                xanchor="right",
                xshift=-8,
            )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Workshop inspection pass rates",
        xaxis={
            "title": "Pass rate",
            "range": [0, 108],
            "tickvals": [0, 25, 50, 75, 100],
            "ticksuffix": "%",
        },
        yaxis={
            "tickvals": positions,
            "ticktext": inspections,
            "range": [max(positions) + 0.6, -1.35 if group_types else -0.6],
            "ticks": "",
            "showline": False,
        },
        height=420,
        margin={"l": 110, "r": 28, "t": 60, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    return _inspection_results(data, group_types=False)


def make_after(data) -> go.Figure:
    ranked = sorted(data, key=lambda row: (row[0], -row[2]))
    return _inspection_results(ranked, group_types=True)


EXAMPLE = {
    "source": "Illustrative pass rates for six vehicle inspection checks at a workshop.",
    "question": "Which electrical and mechanical checks each have the lowest pass rate?",
    "book": {"quote": "a nonoptimal diagram may group irrelevant information together,", "page": 6},
    "before": {
        "caption": "Electrical and mechanical checks alternate in one list. Equal spacing gives no visual cue to membership.",
        "summary": "Lighting passed at 89 percent and steering at 90 percent.",
    },
    "after": {
        "caption": "Headings and a gap group the checks by inspection type. Descending order makes the lowest rate easy to find within each group.",
        "summary": "Lighting scored lowest among electrical checks at 89 percent, and steering scored lowest among mechanical checks at 90 percent.",
    },
}
