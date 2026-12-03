"""A bar chart in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=bar
# present: defects=
# present: require=bar-erase,order

import pandas as pd
import plotly.express as px

REVENUE = pd.DataFrame({"region": ["West", "North", "East", "South"], "revenue_eur": [3.1, 6.4, 4.2, 2.0]})
SOURCE = "Source: finance ledger, 2026."


def figures():
    figure = px.bar(
        REVENUE.sort_values("revenue_eur"),
        x="revenue_eur",
        y="region",
        orientation="h",
        labels={"revenue_eur": "Revenue in million euro", "region": ""},
        title="North earns twice the revenue of West",
        template="plotly_white+xgridoff",
    )
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"revenue": figure}
