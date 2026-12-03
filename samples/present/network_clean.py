"""A network in the house style, with hidden axes and named nodes."""

# present: workflow=views kind=network
# present: defects=
# present: require=network-form-by-task,traceable-network-layout,network-density-reduction
# present: forbid=hierarchy-display-form,thematic-map-context

import networkx as nx
import plotly.graph_objects as go

EDGES = [("Ada", "Bo"), ("Bo", "Cy"), ("Cy", "Ada"), ("Cy", "Di")]
SOURCE = "Source: project commit log, 2026."


def figures():
    graph = nx.Graph(EDGES)
    position = nx.spring_layout(graph, seed=7)
    edge_x, edge_y = [], []
    for start, end in graph.edges():
        edge_x += [position[start][0], position[end][0], None]
        edge_y += [position[start][1], position[end][1], None]
    node_x = [position[node][0] for node in graph.nodes()]
    node_y = [position[node][1] for node in graph.nodes()]
    edges = go.Scatter(x=edge_x, y=edge_y, mode="lines", line={"width": 1, "color": "#A8A29E"}, hoverinfo="skip")
    nodes = go.Scatter(
        x=node_x,
        y=node_y,
        mode="markers+text",
        text=list(graph.nodes()),
        textposition="top center",
    )
    figure = go.Figure(data=[edges, nodes])
    figure.update_layout(
        title="Cy links the only outside contributor to the core team",
        template="plotly_white+xgridoff",
        showlegend=False,
    )
    figure.update_xaxes(visible=False)
    figure.update_yaxes(visible=False)
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.1, showarrow=False)
    return {"team": figure}
