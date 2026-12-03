"""A Sankey diagram in the house style, as `xpd views create` scaffolds it."""

# present: workflow=views kind=flow
# present: defects=
# present: require=flow-and-path-encoding,traceable-network-layout
# present: forbid=network-form-by-task,network-density-reduction,hierarchy-display-form,thematic-map-context

import plotly.graph_objects as go

SOURCE = "Source: grain board ledger, 2026."


def figures():
    sankey = go.Sankey(
        node={"label": ["Farm", "Mill", "Market"], "color": "#0F766E", "pad": 18, "thickness": 14},
        link={"source": [0, 0, 1], "target": [1, 2, 2], "value": [30, 20, 25], "color": "rgba(15, 118, 110, 0.3)"},
        valuesuffix=" tonnes",
    )
    figure = go.Figure(sankey)
    figure.update_layout(title="Most farm grain reaches market through the mill", template="plotly_white+xgridoff")
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.1, showarrow=False)
    return {"grain": figure}
