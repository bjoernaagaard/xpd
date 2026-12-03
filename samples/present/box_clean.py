"""A box plot in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=box
# present: defects=
# present: require=quartile-plot,sparse-violin

import pandas as pd
import plotly.express as px

WAITS = pd.DataFrame(
    {"clinic": ["North"] * 5 + ["South"] * 5, "wait_minutes": [3, 5, 8, 12, 21, 6, 9, 14, 15, 34]}
)
SOURCE = "Source: clinic booking log, 2026."


def figures():
    figure = px.box(
        WAITS,
        x="clinic",
        y="wait_minutes",
        points="all",
        labels={"clinic": "Clinic", "wait_minutes": "Wait in minutes"},
        title="South patients wait longer, with one long outlier",
        template="plotly_white+xgridoff",
    )
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"waits": figure}
