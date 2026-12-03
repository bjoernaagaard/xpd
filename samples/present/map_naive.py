"""A choropleth drawn with plotly defaults."""

# present: workflow=views kind=map
# present: defects=default-template,missing-source,missing-title,non-equal-area-choropleth
# present: require=choropleth-rates-not-counts,map-class-breaks,thematic-map-context
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding

import pandas as pd
import plotly.express as px  # xpd: default-template

POPULATION = pd.DataFrame({"iso3": ["NOR", "SWE", "FIN"], "population": [5.5, 10.5, 5.6]})


def figures():
    return {"population": px.choropleth(POPULATION, locations="iso3", color="population")}  # xpd: mercator-choropleth
