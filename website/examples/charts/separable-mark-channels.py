import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Cedar", 12, 4),
        ("Elm", 8, 6),
        ("Harbor", 10, 5),
        ("Park", 6, 8),
        ("River", 7, 7),
        ("Union", 5, 9),
    ]


def value_table(data):
    return {
        "columns": ["Clinic", "Staffed exam rooms", "Clinicians on duty"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    clinics, rooms, clinicians = zip(*data, strict=True)
    fig = go.Figure()
    for index, (_, room_count, clinician_count) in enumerate(data):
        fig.add_shape(
            type="rect",
            x0=index - room_count / 32,
            x1=index + room_count / 32,
            y0=0,
            y1=clinician_count,
            fillcolor="#4389aa",
            line={"width": 0},
        )
    fig.add_scatter(
        x=list(range(len(clinics))),
        y=[count / 2 for count in clinicians],
        mode="markers",
        marker={"size": 36, "opacity": 0},
        text=clinics,
        customdata=list(zip(rooms, clinicians, strict=True)),
        hovertemplate="%{text}: %{customdata[0]} rooms, %{customdata[1]} clinicians<extra></extra>",
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title={
            "text": "Clinic capacity and staffing",
            "subtitle": {"text": "Width shows exam rooms. Height shows clinicians."},
        },
        xaxis={"tickvals": list(range(len(clinics))), "ticktext": clinics, "range": [-0.55, 5.55]},
        yaxis={"title": "Clinicians on duty", "range": [0, 10], "dtick": 2},
        margin={"l": 80, "r": 28, "t": 86, "b": 55},
    )
    return fig


def make_after(data) -> go.Figure:
    clinics, rooms, clinicians = zip(*data, strict=True)
    fig = go.Figure()
    for axis, counts in (("x", rooms), ("x2", clinicians)):
        fig.add_scatter(
            x=counts,
            y=clinics,
            xaxis=axis,
            mode="markers+text",
            marker={"size": 9, "color": "#24688c"},
            text=counts,
            textposition="middle right",
            hoverinfo="skip",
        )
    scale = {"range": [0, 14], "dtick": 4, "anchor": "y"}
    fig.update_layout(
        template="simple_white",
        font=FONT,
        showlegend=False,
        title="Clinic capacity and staffing",
        xaxis={**scale, "domain": [0, 0.45], "title": "Staffed exam rooms"},
        xaxis2={**scale, "domain": [0.55, 1], "title": "Clinicians on duty"},
        yaxis={"autorange": "reversed", "categoryorder": "array", "categoryarray": clinics},
        margin={"l": 84, "r": 28, "t": 60, "b": 66},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative room and staffing counts for six clinics on one shift.",
    "question": "Which clinics have the most rooms and which have the most clinicians on duty?",
    "book": {"quote": "You must consider a continuum of potential interactions", "page": 106},
    "before": {
        "caption": "Width and height combine into rectangle area. Cedar and Park look similarly large even though they lead on different measures.",
        "summary": "Cedar has 12 rooms and 4 clinicians, while Park has 6 rooms and 8 clinicians.",
    },
    "after": {
        "caption": "Adjacent dot plots share the clinic rows. Each quantity has its own aligned position and value label.",
        "summary": "Cedar has 12 rooms and 4 clinicians, while Park has 6 rooms and 8 clinicians.",
    },
}
