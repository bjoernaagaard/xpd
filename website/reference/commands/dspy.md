Use `xpd dspy` to review DSPy 3.5 modules, typed signatures, adapters, concurrency, caching, and optimizer configurations with a recorded Duroxide ledger.

Run `xpd dspy <paths> --limit 0 --format json` to list `read.modules`, `read.signatures`, `read.facts`, `findings`, and `checklist`. Pass `--all-modules` to include review checklist items for every surveyed DSPy file, `--group-by module` or `--packet N` for context-budgeted review packets, and `--questions` to inspect the catalog without surveying files.

```console
$ xpd dspy --questions --format json | jq -c '{facts:(.facts|length),questions:(.questions|length)}'
{"facts":5,"questions":6}
```

## Recorded stages

| Command | Result |
| --- | --- |
| [`xpd dspy start`](start/) | Record committed paths, optional `--adapter`, `--all-modules`, baseline project checks, and latency benchmarks. |
| `xpd dspy <paths>` | List modules, signatures, findings, facts, and checklist items. |
| [`xpd dspy plan`](plan/) | Record fixes, accepted findings, and reasoned checklist verdicts. |
| [`xpd dspy approve`](approve/) | Approve an interface change. |
| [`xpd dspy gate`](gate/) | Re-survey, run baseline checks, and gate latency regressions. |
| [`xpd dspy drop`](drop/) | Record an abandoned fix after restoring the last kept commit. |
| [`xpd dspy status`](status/) | Read the active run state and next stage. |
| [`xpd dspy finish`](finish/) | Close the run once fixes, findings, and checklist items are settled. |

## Zero-LLM runtime adapter

Pass `--adapter adapter.py` to inspect instantiated `dspy.Module` objects without calling any language model. Define `programs()` returning a mapping of program names to `dspy.Module` instances. The runner inspects `named_predictors()`, verifies `predictor.lm is None`, records signature field types and instruction character counts, and reports the active adapter and interpreter factory.

## Exit status

A successful list or stage exits 0. A rejected gate or blocked finish exits 1. Invalid input and adapter errors exit 2.
