"""A stacked area chart in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=area
# present: defects=
# present: require=scale-choice,lines

import pandas as pd
import plotly.express as px

UNITS = pd.DataFrame(
    {
        "month": [1, 2, 3, 1, 2, 3],
        "product": ["Tea", "Tea", "Tea", "Coffee", "Coffee", "Coffee"],
        "units_sold": [5, 6, 7, 9, 8, 10],
    }
)
SOURCE = "Source: till receipts, 2026."


def figures():
    figure = px.area(
        UNITS,
        x="month",
        y="units_sold",
        color="product",
        labels={"month": "Month of 2026", "units_sold": "Units sold"},
        title="Coffee still sells more units than tea",
        template="plotly_white+xgridoff",
    )
    figure.update_layout(showlegend=False)
    for product, rows in UNITS.groupby("product"):
        last = rows.iloc[-1]
        figure.add_annotation(x=last["month"], y=last["units_sold"], text=product, xanchor="left", showarrow=False)
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"units": figure}
