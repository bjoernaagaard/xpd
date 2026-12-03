import plotly.graph_objects as go
import plotly.io as pio

INK = "#1C1917"
MUTED = "#57534E"
WARM_EDITORIAL_PALETTE = [
    "#0F766E",
    "#C2410C",
    "#1D4ED8",
    "#A16207",
    "#7E22CE",
    "#475569",
    "#0369A1",
    "#1C1917",
]
CANVAS = "#FFF7ED"
RULE = "#E7DDD2"

pio.templates["warm_editorial"] = go.layout.Template(
    layout=go.Layout(
        colorway=WARM_EDITORIAL_PALETTE,
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "size": 13, "color": INK},
        title={
            "x": 0,
            "xanchor": "left",
            "font": {"family": "Georgia, 'Times New Roman', serif", "size": 18, "color": INK},
        },
        paper_bgcolor=CANVAS,
        plot_bgcolor=CANVAS,
        xaxis={
            "showgrid": False,
            "showline": True,
            "linecolor": "#A8A29E",
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "automargin": True,
        },
        yaxis={
            "showgrid": True,
            "gridcolor": RULE,
            "gridwidth": 1,
            "showline": False,
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "zeroline": False,
            "automargin": True,
        },
    )
)


def load_data():
    return [
        (20, 3.2),
        (21, 3.6),
        (22, 4.1),
        (23, 4.6),
        (24, 4.9),
        (25, 5.6),
        (26, 5.3),
        (27, 4.7),
        (28, 4.1),
    ]


def clock_label(hour):
    return f"{hour % 24:02d}:00"


def make_before(data):
    hours, readings = zip(*data, strict=True)
    clock = [hour % 24 for hour in hours]
    fig = go.Figure(go.Scatter(x=clock, y=readings, mode="lines+markers", name="Cargo"))
    fig.add_scatter(
        x=[0, 23],
        y=[5.5, 3.4],
        mode="lines",
        name="Linear estimate",
        line={"dash": "dot", "color": MUTED},
    )
    fig.add_annotation(x=1, y=5.6, text="Peak 5.6 °C", showarrow=False)
    fig.update_layout(
        template="warm_editorial",
        title="Overnight cargo temperature",
        xaxis_title="Clock time",
        yaxis_title="Temperature (°C)",
        xaxis_tickvals=sorted(clock),
        xaxis_ticktext=[clock_label(h) for h in sorted(clock)],
        xaxis_tickangle=-45,
    )
    return fig


def make_after(data):
    hours, readings = zip(*data, strict=True)
    fig = go.Figure(go.Scatter(x=hours, y=readings, mode="lines+markers"))
    fig.add_hrect(y0=2, y1=5, fillcolor="#D9E8DE", line_width=0, layer="below")
    fig.add_annotation(x=20.2, y=2.3, text="Target 2–5 °C", showarrow=False, xanchor="left")
    fig.add_annotation(x=25, y=5.6, text="Peak 5.6 °C", showarrow=True, ax=30, ay=-25)
    ticks = [20, 22, 24, 26, 28]
    fig.update_layout(
        template="warm_editorial",
        title="Cargo warmed above target after midnight",
        xaxis_title="Time on the overnight route",
        yaxis_title="Temperature (°C)",
        xaxis_tickvals=ticks,
        xaxis_ticktext=[clock_label(h) for h in ticks],
        yaxis_range=[1.8, 6.5],
        showlegend=False,
    )
    return fig


EXAMPLE = {
    "kind": "line",
    "source": "Illustrative overnight temperature log for a refrigerated delivery van.",
    "before": {"summary": "Clock times wrap at midnight during the delivery."},
    "after": {"summary": "The cargo warmed above the 5 °C limit between midnight and 02:00."},
    "principles": {
        "craft": {
            "question": "What was the highest reading?",
            "book": {
                "quote": "with the technical details of production done with care",
                "page": 177,
                "line": 7115,
            },
            "before": {"caption": "The peak label sits on the marker and line."},
            "after": {"caption": "A short leader places the peak label in open space."},
        },
        "horizontal-type": {
            "question": "When were measurements taken?",
            "book": {"quote": "words run from left to right", "page": 183, "line": 7970},
            "before": {"caption": "Tilted time labels require reading at an angle."},
            "after": {"caption": "Two-hour labels read horizontally."},
        },
        "reference-region-marking": {
            "question": "When was the cargo outside its target range?",
            "book": {"quote": "works even better to mark entire reference regions.", "page": 229},
            "before": {
                "caption": "The temperature line gives no reference for the acceptable range."
            },
            "after": {"caption": "A shaded band marks the target from 2 to 5 °C."},
        },
        "fit-shape-and-support": {
            "question": "What path do the readings support?",
            "book": {
                "quote": "visually expressing the stupendous extrapolation beyond all previous experience",
                "page": 45,
            },
            "before": {
                "caption": "A straight estimate crosses daytime hours with no measurements."
            },
            "after": {"caption": "The line joins adjacent hourly readings only."},
        },
        "repeat-cycle": {
            "question": "What happened as the clock passed midnight?",
            "book": {"quote": "parts of the cycle should be repeated", "page": 100, "line": 3859},
            "before": {
                "caption": "The clock resets to zero and the line doubles back across the day."
            },
            "after": {
                "caption": "The overnight axis continues from 22:00 through midnight to 04:00."
            },
        },
    },
}
