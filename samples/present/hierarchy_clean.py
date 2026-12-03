"""A treemap in the house style, as `xpd views create` scaffolds it."""

# present: workflow=views kind=hierarchy
# present: defects=
# present: require=hierarchy-display-form
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,flow-and-path-encoding,thematic-map-context

import pandas as pd
import plotly.express as px

STAFF = pd.DataFrame(
    {"division": ["Sales", "Sales", "Tech"], "team": ["North", "South", "Data"], "headcount": [12, 8, 15]}
)
SOURCE = "Source: HR register, 2026."


def figures():
    figure = px.treemap(
        STAFF,
        path=["division", "team"],
        values="headcount",
        title="Tech is now the largest division by headcount",
        template="plotly_white+xgridoff",
    )
    figure.update_traces(branchvalues="total", textinfo="label+value")
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.1, showarrow=False)
    return {"staff": figure}
