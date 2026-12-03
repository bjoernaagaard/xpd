"""A Sankey diagram drawn with plotly defaults."""

# present: workflow=views kind=flow
# present: defects=missing-source,missing-title
# present: require=flow-and-path-encoding,traceable-network-layout
# present: forbid=network-form-by-task,network-density-reduction,hierarchy-display-form,thematic-map-context

import plotly.graph_objects as go


def figures():
    sankey = go.Sankey(
        node={"label": ["Farm", "Mill", "Market"]},
        link={"source": [0, 0, 1], "target": [1, 2, 2], "value": [30, 20, 25]},
    )
    return {"grain": go.Figure(sankey)}
