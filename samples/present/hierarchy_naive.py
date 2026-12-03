"""A treemap drawn with plotly defaults."""

# present: workflow=views kind=hierarchy
# present: defects=missing-source,missing-title
# present: require=hierarchy-display-form
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,flow-and-path-encoding,thematic-map-context

import pandas as pd
import plotly.express as px

STAFF = pd.DataFrame(
    {"division": ["Sales", "Sales", "Tech"], "team": ["North", "South", "Data"], "headcount": [12, 8, 15]}
)


def figures():
    return {"staff": px.treemap(STAFF, path=["division", "team"], values="headcount")}
