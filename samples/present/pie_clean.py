"""Shares of a whole as sorted percentage bars, the form `xpd charts create` uses for a pie."""

# present: workflow=charts kind=bar
# present: defects=
# present: require=bar-erase,order

import pandas as pd
import plotly.express as px

REVENUE = pd.DataFrame({"region": ["West", "North", "East", "South"], "revenue_eur": [3.1, 6.4, 4.2, 2.0]})
SOURCE = "Source: finance ledger, 2026."


def figures():
    share = REVENUE.assign(share_pct=100 * REVENUE["revenue_eur"] / REVENUE["revenue_eur"].sum())
    figure = px.bar(
        share.sort_values("share_pct"),
        x="share_pct",
        y="region",
        orientation="h",
        text_auto=".0f",
        labels={"share_pct": "Share of revenue in percent", "region": ""},
        title="North brings in two fifths of all revenue",
        template="plotly_white+xgridoff",
    )
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"share": figure}
