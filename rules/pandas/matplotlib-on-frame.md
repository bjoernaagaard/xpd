Drawing frame columns with matplotlib or seaborn gives a chart that xpd's plotly rules cannot check. Rewrite the call to `plotly.express` (or set the pandas plotting backend to plotly and draw with `df.plot`).

```diff lang="python"
-plt.scatter(df["score"], df["cost"])
+px.scatter(df, x="score", y="cost")
```

## What the rule reports

The rule reports `plt.plot`, `plt.scatter` and `plt.bar` on two columns of one frame, `plt.hist` on one column, and `sns.scatterplot`, `sns.histplot` and `sns.boxplot` with `data=`. The plot accessor drew the same values with the plotly backend. `plt` and `sns` must come from the import of `matplotlib.pyplot` and of `seaborn`.

| Left alone | Reason |
| --- | --- |
| `sns.barplot` and `sns.lineplot` | seaborn draws the mean of each group, and plotly draws every row |
| `plt.barh` | it takes the labels first, and with plotly `df.plot.barh` takes the values as `x` |
The matplotlib column selectors must be string labels. Plotly chooses its own histogram bins, and its bin count parameter is `nbins`.


## How to fix it

`xpd check --fix --unsafe-fixes` rewrites the call to `px.scatter`, `px.line`, `px.bar`, `px.histogram`, or `px.box` and adds `import plotly.express as px`. Check the result, because an unsafe fix drops extra matplotlib or seaborn keyword arguments beyond `x`, `y`, `hue` (mapped to `color`), and `bins` (mapped to `nbins`). To use the pandas plot accessor instead, set `pd.options.plotting.backend = "plotly"` and call `df.plot.<kind>` by hand.
