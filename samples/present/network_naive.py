"""A network drawn with networkx positions and plotly defaults."""

# present: workflow=views kind=network
# present: defects=default-template,missing-source,missing-title
# present: require=network-form-by-task,traceable-network-layout,network-density-reduction
# present: forbid=hierarchy-display-form,thematic-map-context

import networkx as nx
import plotly.graph_objects as go  # xpd: default-template

EDGES = [("Ada", "Bo"), ("Bo", "Cy"), ("Cy", "Ada"), ("Cy", "Di")]


def figures():
    graph = nx.Graph(EDGES)
    position = nx.spring_layout(graph, seed=7)
    edge_x, edge_y = [], []
    for start, end in graph.edges():
        edge_x += [position[start][0], position[end][0], None]
        edge_y += [position[start][1], position[end][1], None]
    node_x = [position[node][0] for node in graph.nodes()]
    node_y = [position[node][1] for node in graph.nodes()]
    edges = go.Scatter(x=edge_x, y=edge_y, mode="lines")
    nodes = go.Scatter(
        x=node_x,
        y=node_y,
        mode="markers",
    )
    return {"team": go.Figure(data=[edges, nodes])}
