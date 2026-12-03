"""A table drawn with plotly defaults."""

# present: workflow=tables kind=table
# present: defects=table-missing-source,table-missing-title,table-number-alignment,table-raw-header,table-unformatted-numbers
# present: require=right-numbers

import pandas as pd
import plotly.graph_objects as go

REVENUE = pd.DataFrame({"region": ["West", "North", "East"], "revenue_eur": [3.14159, 6.4, 4.2052]})


def figures():
    table = go.Table(
        header={"values": list(REVENUE.columns)},
        cells={"values": [REVENUE[column] for column in REVENUE.columns]},
    )
    return {"revenue": go.Figure(table)}
