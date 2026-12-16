Print a deterministic structural map of Python modules, resolved direct importers, entrypoints, cleanup leads, and pandas pipelines of steps.

## Examples

```python title="clean.py"
def positive_total(values: list[int], offset: int) -> int:
    return sum(v for v in values if v > 0) + offset
```

```console
$ uvx xpd@latest map clean.py --format json | jq -c '{total_files, total_lines, total_statements}'
{"total_files":1,"total_lines":2,"total_statements":2}
```

## Pipelines

`pipelines` lists each pandas pipeline of steps: a function, or a statement at the top of a module, that passes one frame through other functions of the same module with `frame.pipe(step)` or `frame = step(frame)`, or through a chain of two or more `.assign(...)` calls. `xpd` reads the source without running it.

```console
$ uvx xpd@latest map samples/graph/steps_wrong_order.py --format json | jq -c '.pipelines[0] | {name, source, steps: [.steps[] | {name, reads, columns}]}'
{"name":"report","source":["quantity","revenue","shipping","unit_cost"],"steps":[{"name":"margin","reads":["revenue","total_cost"],"columns":["margin"]},{"name":"costs","reads":["quantity","unit_cost"],"columns":["total_cost"]},{"name":"costs_again","reads":["quantity","shipping","unit_cost"],"columns":["total_cost"]}]}
```

| Field | Contents |
| --- | --- |
| `name`, `file`, `line` | The function that runs the steps, or the name a module statement assigns its chain to |
| `steps[]` | `name`, `kind` (`function` or `link` for one `.assign(...)` call), `line`, the `reads` and `columns` (added) that the step names, and `computed` when it also uses names the code computes |
| `links[]` | `from`, `to` and the `columns` that a step reads from an earlier step |
| `source` | The columns the steps read that no earlier step adds, the `columns=` list to read |
| `source_complete` | False when a step computes column names, so `source` may miss some |
| `free` | Steps that share no column with another step, so they can run in any order |

[`xpd check`](../check/) reports steps whose order raises, under [`pandas/step-reads-later-column`](../../rules/pandas/step-reads-later-column/) and [`pandas/step-joins-existing-column`](../../rules/pandas/step-joins-existing-column/).

## Exit status

Exits `0` after printing the map, and `2` when `xpd` cannot read the target paths.
