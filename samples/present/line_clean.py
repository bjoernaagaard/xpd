"""A line chart in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=line
# present: defects=
# present: require=repeat-cycle,reference-curves

import pandas as pd
import plotly.express as px

SALES = pd.DataFrame(
    {
        "month": [1, 2, 3, 1, 2, 3],
        "store": ["Oslo", "Oslo", "Oslo", "Bergen", "Bergen", "Bergen"],
        "sales_eur": [10.0, 12.0, 15.0, 8.0, 7.0, 9.0],
    }
)
SOURCE = "Source: store ledger, 2026."


def figures():
    figure = px.line(
        SALES,
        x="month",
        y="sales_eur",
        color="store",
        labels={"month": "Month of 2026", "sales_eur": "Sales in thousand euro"},
        title="Oslo sales grew while Bergen stayed flat",
        template="plotly_white+xgridoff",
    )
    figure.update_layout(showlegend=False)
    for store, rows in SALES.groupby("store"):
        last = rows.iloc[-1]
        figure.add_annotation(x=last["month"], y=last["sales_eur"], text=store, xanchor="left", showarrow=False)
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"sales": figure}
