Create a new view from a declared spec as a durable Duroxide run. You declare what the view must say, the reader task, the data file, and the column roles. xpd routes the task to a form (small multiples, an equal-area choropleth map, a treemap, a Sankey flow diagram, a node-link network for associations, and a report page (form `view`, task `layout-and-type`)), scaffolds the file in the Warm Editorial house style, renders and measures every revision, and closes the run only when each mechanical finding is gone or accepted and each scoped review question is answered against the measured revision.

| Stage | Command | What xpd does |
| --- | --- | --- |
| Forms | `xpd views create forms` | Prints each form with its reader tasks and column roles |
| Start | `xpd views create start <spec.json>` | Validates the spec, routes the task, scaffolds the file, renders and measures it |
| Route | `xpd views create route <run> --form <form>` | Chooses the form when more than one fits the declared columns |
| Render | `xpd views create render <run>` | Measures the edited file again and writes a new page and screenshot |
| Answer | `xpd views create answer <run> <answers.json>` | Records answers that cite measured facts, and reasons for accepted findings |
| Finish | `xpd views create finish <run>` | Closes the run when the file matches its last render and nothing is open |
| Status | `xpd views create status <run>` | Prints the run, what is open, and the next command |

The [`xpd views` guide](../../../guides/views/) shows a whole create run.

## Example

```console
$ xpd views create --help
...
```
