"""A report page of two charts in the house style."""

# present: workflow=views kind=view
# present: defects=
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding,thematic-map-context

import pandas as pd
import plotly.express as px

SALES = pd.DataFrame({"month": [1, 2, 3], "sales_eur": [10.0, 12.0, 15.0], "returns_eur": [1.0, 0.8, 1.4]})
SOURCE = "Source: store ledger, 2026."
LABELS = {"month": "Month of 2026", "sales_eur": "Sales in thousand euro", "returns_eur": "Returns in thousand euro"}


def figures():
    sales = px.line(
        SALES, x="month", y="sales_eur", labels=LABELS, title="Sales rose every month", template="plotly_white+xgridoff"
    )
    returns = px.bar(
        SALES, x="month", y="returns_eur", labels=LABELS, title="Returns peaked in March", template="plotly_white+xgridoff"
    )
    for figure in (sales, returns):
        figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"sales": sales, "returns": returns}
