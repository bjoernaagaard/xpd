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
    return [("Central", 18.5), ("East", 24.0), ("Harbor", 42.5), ("West", 15.0)]


def make_before(data):
    branches, amounts = zip(*data, strict=True)
    fig = go.Figure(
        go.Pie(
            labels=branches,
            values=amounts,
            sort=False,
            textinfo="label",
            domain=dict(x=[0, 0.41]),
            showlegend=False,
        )
    )
    fig.add_trace(go.Bar(x=branches, y=amounts, name="Grant", marker_color="#999999"))
    fig.add_trace(
        go.Scatter(
            x=branches,
            y=amounts,
            mode="markers",
            marker=dict(size=amounts, sizemode="diameter", color="#595959"),
        )
    )
    fig.update_layout(
        template="simple_white",
        title_text="Share and size of branch grants",
        xaxis_domain=[0.51, 1],
        yaxis_range=[12, 49],
        yaxis_title="Grant ($000)",
        showlegend=False,
    )
    return fig


def make_after(data):
    branches, amounts = zip(*sorted(data, key=lambda row: -row[1]), strict=True)
    total = sum(amounts)
    fig = go.Figure(go.Bar(x=branches, y=amounts, marker_color=WARM_EDITORIAL_PALETTE[0]))
    for branch, amount in zip(branches, amounts, strict=True):
        fig.add_annotation(
            x=branch,
            y=amount,
            text=f"${amount:g}k<br>{100 * amount / total:g}%",
            yshift=18,
            showarrow=False,
        )
    fig.update_layout(
        template="warm_editorial",
        title_text=f"Branch grants total ${total:g},000",
        yaxis_title="Grant ($000)",
        yaxis_range=[0, 54],
    )
    return fig


EXAMPLE = {
    "kind": "pie",
    "source": "Illustrative municipal ledger of annual library operating grants.",
    "before": {"summary": "Harbor received $42,500 of the $100,000 in grants."},
    "after": {"summary": "Harbor received $42,500 of the $100,000 in grants."},
    "principles": {
        "data-positioned-labels": {
            "question": "What exact grant did Harbor receive?",
            "book": {
                "quote": "the coordinate labels are far from the data measures",
                "page": 151,
                "line": 5768,
            },
            "before": {
                "caption": "The bars and circles leave the reader to estimate amounts on the axis."
            },
            "after": {"caption": "A label above each bar gives its grant in thousands of dollars."},
        },
        "lie-factor": {
            "question": "How much larger is the Harbor grant than the West grant?",
            "book": {
                "quote": "the graphic might be doing a reasonable job",
                "page": 61,
                "line": 1535,
            },
            "before": {
                "caption": "The bars start at twelve thousand dollars and the circle diameters grow with the amounts. Both exaggerate the gap."
            },
            "after": {
                "caption": "Bar heights start at zero and measure the grant on one linear scale."
            },
        },
        "meaningful-id-order": {
            "question": "Which branch ranks second in grant funding?",
            "book": {
                "quote": "to name things (like an identification number) and to reflect an ordering",
                "page": 150,
                "line": 5758,
            },
            "before": {
                "caption": "Alphabetical order puts Central first and separates the two smallest grants."
            },
            "after": {"caption": "Descending order places East second behind Harbor."},
        },
        "pie": {
            "question": "Which branch has the largest share?",
            "book": {
                "quote": "Tables are clearly the best way to show exact numerical values",
                "page": 178,
                "line": 7166,
            },
            "before": {
                "caption": "Wedges force readers to compare angles and match them to the grant bars."
            },
            "after": {"caption": "Ranked bars share a baseline and carry their percentage labels."},
        },
        "show-composition-and-totals": {
            "question": "How large is the pool behind the branch shares?",
            "book": {"quote": "include the absolute numbers for each category total", "page": 54},
            "before": {
                "caption": "The pie fills its circle regardless of the total amount available."
            },
            "after": {
                "caption": "The heading gives the total pool and each bar pairs the branch amount with its share."
            },
        },
    },
}
