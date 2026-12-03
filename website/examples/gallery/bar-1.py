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
        (0, 3.8),
        (2, 3.7),
        (4, 3.6),
        (6, 3.4),
        (8, 3.2),
        (10, 2.8),
        (12, 3.3),
        (14, 3.5),
        (16, 3.6),
    ]


def make_before(data):
    stations, crest = zip(*data, strict=True)
    colors = [
        "#6e5773",
        "#a87b91",
        "#d18178",
        "#78758f",
        "#729d89",
        "#91a49d",
        "#8d844a",
        "#c5a669",
        "#6984a1",
    ]
    fig = go.Figure(
        go.Bar(
            x=stations,
            y=crest,
            name="Wall",
            marker_color=colors,
            marker_pattern_shape="/",
            showlegend=False,
        )
    )
    for label, level, color in [("Observed", 2.6, "#bb0000"), ("Forecast", 3.0, "#008000")]:
        fig.add_trace(
            go.Scatter(
                x=stations, y=[level] * len(stations), mode="lines", name=label, line_color=color
            )
        )
    fig.add_trace(
        go.Indicator(
            mode="gauge+number",
            value=min(crest),
            title_text="Lowest crest (m)",
            domain=dict(x=[0.78, 1], y=[0.24, 0.80]),
            gauge_axis_range=[0, 4],
        )
    )
    fig.update_layout(
        template="simple_white",
        title_text="Flood wall survey",
        xaxis=dict(domain=[0, 0.68], title="Distance along wall (m)"),
        yaxis=dict(title="Height (m)", showgrid=True, gridwidth=3, gridcolor="#555555"),
        legend=dict(orientation="h", y=-0.2),
    )
    return fig


def make_after(data):
    stations, crest = zip(*data, strict=True)
    colors = [WARM_EDITORIAL_PALETTE[1] if h < 3 else "#B9B0A6" for h in crest]
    fig = go.Figure(go.Bar(x=stations, y=crest, marker_color=colors, width=1.6))
    for label, level, dash in [("Observed", 2.6, "dot"), ("Forecast", 3.0, "dash")]:
        fig.add_hline(y=level, line_color=INK, line_dash=dash, line_width=1)
        fig.add_annotation(
            x=16.95,
            y=level,
            text=f"{label} {level:.1f} m",
            xanchor="left",
            yshift=6 if label == "Forecast" else -7,
            showarrow=False,
        )
    fig.add_annotation(x=10, y=2.8, text="2.8 m crest", ax=0, ay=-56)
    fig.update_layout(
        template="warm_editorial",
        title_text="Forecast water clears the crest at 10 m",
        xaxis=dict(title="Distance along wall (m)", range=[-1, 21]),
        yaxis=dict(
            title="Height (m)", range=[0, 5.2], scaleanchor="x", scaleratio=1, constrain="domain"
        ),
        height=380,
        showlegend=False,
    )
    return fig


EXAMPLE = {
    "kind": "bar",
    "source": "Illustrative survey of a flood wall at two-metre intervals. Heights and water levels use the same local datum.",
    "before": {
        "summary": "At ten metres along the wall the crest stands below the forecast water level."
    },
    "after": {
        "summary": "At ten metres along the wall the crest stands below the forecast water level."
    },
    "principles": {
        "active-visual-emphasis": {
            "question": "Which section needs attention before the water rises?",
            "book": {"quote": "and not what to read in terms of content.", "page": 182},
            "before": {
                "caption": "Nine colors give ordinary wall sections the same emphasis as the low point."
            },
            "after": {
                "caption": "One rust bar and a crest label pick out the section below forecast water."
            },
        },
        "color-deficient": {
            "question": "Which line represents forecast water?",
            "book": {
                "quote": "colors, if used, are chosen so that the color-deficient",
                "page": 183,
                "line": 7986,
            },
            "before": {
                "caption": "The original solid red and green lines rely on hue. The page adds dashes to show the distinction."
            },
            "after": {
                "caption": "Different dash patterns and names beside the lines distinguish measured and forecast water."
            },
        },
        "duck": {
            "question": "Does the dial help locate the lowest crest?",
            "book": {
                "quote": "When a graphic is taken over by decorative forms",
                "page": 118,
                "line": 4588,
            },
            "before": {
                "caption": "A dial repeats the minimum height while heavy grid lines and hatching compete with the wall profile."
            },
            "after": {
                "caption": "A single label points to the minimum on the profile and replaces the dial."
            },
        },
        "too-many-colors": {
            "question": "Do wall colors identify sections with a shared risk?",
            "book": {
                "quote": "Use direct labeling instead of colors when you need to distinguish between more than about eight categorical items",
                "page": 234,
            },
            "before": {
                "caption": "Each station has its own hue even though there are only two risk states."
            },
            "after": {
                "caption": "Neutral bars mark sections above forecast water and rust marks the breach risk."
            },
        },
        "equal-geometric-axis-units": {
            "question": "How steep are the changes in crest height?",
            "book": {"quote": "the grid spacings for the two axes should be equal", "page": 15},
            "before": {
                "caption": "The stretched vertical scale exaggerates height changes relative to station spacing."
            },
            "after": {
                "caption": "Equal physical lengths per metre on both axes preserve the wall profile."
            },
        },
    },
}
