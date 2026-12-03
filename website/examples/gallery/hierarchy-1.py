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
        ("Building", "Roof", 180),
        ("Building", "Lighting", 120),
        ("Grounds", "Paths", 60),
        ("Grounds", "Trees", 40),
    ]


def value_table(data):
    return {"columns": ["Program", "Project", "Budget ($000)"], "rows": [list(row) for row in data]}


def make_before(data):
    labels = [project for _, project, _ in data]
    amounts = [amount for _, _, amount in data]
    fig = go.Figure(
        go.Treemap(
            labels=labels,
            parents=[""] * len(data),
            values=amounts,
            text=["FY 2025"] * len(data),
            textinfo="label+value+text",
            marker_colors=["#F5E6D3"] * len(data),
        )
    )
    fig.update_layout(template="warm_editorial", title_text="Capital projects ($000)")
    return fig


def make_after(data):
    programs = list(dict.fromkeys(program for program, _, _ in data))
    totals = [sum(amount for group, _, amount in data if group == program) for program in programs]
    labels = programs + [project for _, project, _ in data]
    fig = go.Figure(
        go.Treemap(
            labels=labels,
            parents=[""] * len(programs) + [group for group, _, _ in data],
            values=totals + [amount for _, _, amount in data],
            branchvalues="total",
            texttemplate="%{label}<br>$%{value}k",
            marker_colors=["#F5E6D3"] * len(labels),
            marker_line={"width": 2, "color": CANVAS},
            textfont={"color": INK},
        )
    )
    fig.update_layout(
        template="warm_editorial", title_text="Building projects take 75% of the capital budget"
    )
    fig.add_annotation(
        text="FY 2025 · Illustrative capital plan",
        x=0,
        y=-0.08,
        xref="paper",
        yref="paper",
        xanchor="left",
        showarrow=False,
    )
    return fig


EXAMPLE = {
    "kind": "hierarchy",
    "source": "Illustrative municipal capital plan for fiscal year 2025.",
    "before": {"summary": "Four projects share a $400,000 budget."},
    "after": {"summary": "Building projects receive $300,000 of the $400,000 budget."},
    "principles": {
        "hierarchy-display-form": {
            "question": "Which projects belong to each program?",
            "book": {"quote": "In a treemap", "page": 108},
            "before": {"caption": "Four separate tiles hide program membership."},
            "after": {
                "caption": "Each program encloses its projects, with area proportional to budget."
            },
        },
        "align-commentary-with-display": {
            "question": "Which program accounts for most spending?",
            "book": {"quote": "the same order they appear in the table.", "page": 102},
            "before": {
                "caption": "The heading names the topic without explaining the largest allocation."
            },
            "after": {
                "caption": "The headline states the share spent on buildings directly above the tiles."
            },
        },
        "show-derived-comparisons": {
            "question": "How much of the budget goes to buildings?",
            "book": {
                "quote": "accompany such judgments with appropriate numerical measures.",
                "page": 257,
            },
            "before": {
                "caption": "Readers must add the two building allocations and divide by the total."
            },
            "after": {"caption": "The headline gives the calculated share of 75 percent."},
        },
        "uniform-notes-to-caption": {
            "question": "Which year does the budget cover?",
            "book": {"quote": "while still retaining all the data", "page": 103, "line": 3949},
            "before": {"caption": "Each tile repeats the same fiscal year."},
            "after": {"caption": "One note below the treemap gives the year for all projects."},
        },
    },
}
