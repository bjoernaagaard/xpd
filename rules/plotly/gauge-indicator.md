A gauge spends a whole dial on one number. Show the number with `mode="number+delta"`, or put a series of values in one small chart.

```diff lang="python"
-fig = go.Figure(go.Indicator(mode="gauge+number", value=270, gauge=dict(axis=dict(range=[0, 500]))))
+fig = go.Figure(go.Indicator(mode="number+delta", value=270, delta=dict(reference=250)))
```

## What the rule reports

The rule reports `go.Indicator` whose `mode` is a string that names `gauge`, such as `mode="gauge+number"`.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

"Maximize data density and the size of the data matrix, within reason" (page 168). The book
calls a graphic that "purveys Graphical Style rather than quantitative information" a duck
(page 116), and a gauge draws a dial around one number.

| `go.Indicator` | Shapes drawn | Labels drawn |
| --- | --- | --- |
| `mode="gauge+number"` | 8 | 7 |
| `mode="number"`, the default | 0 | 2 |

plotly draws the dial only when `mode` names it. The rule does not report a `gauge` argument
with the default mode, because it drew no shape. A gauge with `shape="bullet"` draws a bar and
is left alone. The unsafe fix adds `shape="bullet"` to the `gauge` setting so any configured
range or threshold stays in place. Switch to `mode="number+delta"` by hand when only the number
and delta are needed.
