# Prove Plotly figures and keep chart rewrites local

Status. Accepted.

Plotly method rules use `holds` on a receiver name to avoid reporting the same method on an
unrelated object. The proof follows the nearest binding through assignments and checks the
arguments passed to a parameter at its call sites. A matching annotation can establish the type.
A binding with no matching value, such as a loop target or a name bound by `with`, ends the proof.
The pandas plotting accessor stands in for Plotly Express when the file selects Plotly as its
backend. Its positional arguments have different meanings because Plotly Express takes the
data frame as its first argument. The stand-in therefore requires named arguments.

Consequences. In `pie-chart`, `unlessHolds` preserves the single-pie message when the syntax
suggests several pies but the receiver's type cannot be proved. The corresponding `holds`
check gates the several-pie message, so a constructor gets one message. The two
`table-for-small-data` matchers count written values for a single trace because ast-grep cannot
count the rows of a run-time data frame or the traces of a constructed figure. The legend rule
uses written trace counts where available. For `px.line(color=...)`, the number of groups
depends on the data, and the rule leaves calls with `line_group` alone because several lines
can share one legend entry. For the case in `default-template` that detects an unset template,
there is no fix because the code gives no preference between setting a file-wide default and
setting a template on each figure.

Evidence. See `src/names.rs` and `pie-chart.yml`, `utils/px.yml`, `table-for-small-data.yml`,
`legend-instead-of-labels.yml` and `default-template.yml` under `rules/plotly/`.
