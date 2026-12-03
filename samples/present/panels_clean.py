"""Small multiples in the house style, as `xpd views create` scaffolds them."""

# present: workflow=views kind=panels
# present: defects=
# present: require=dashboard-single-screen,table-topical-groups
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding,thematic-map-context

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
        facet_col="store",
        labels={"month": "Month of 2026", "sales_eur": "Sales in thousand euro", "store": "Store"},
        title="Oslo sales grew while Bergen stayed flat",
        template="plotly_white+xgridoff",
    )
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"sales": figure}
