Run `xpd optimize` to find CPU, memory, and I/O work that the result does not need, and gate every change on real workload measurements.

| Group | Finding kinds |
| --- | --- |
| Performance rules | `rule-issue` |
| Repeated work | `repeated-call`, `repeated-mask`, `redundant-key-check`, `loop-invariant-call` |
| Oversized intermediates and scans | `matrix-reduced`, `materialized-for-one`, `linear-scan-in-loop` |

Go and Rust source can surface repeated scans in loops and collections built to read one item.

Two kinds block a recorded run and `xpd audit --strict-clean`: `repeated-call` and `repeated-mask`. An oracle that can prove a finding wrong labelled their findings in open-source repositories, and at least 90% of each kind were right. Every other finding of this track is advice: a fix may name one, and no run or audit has to clear one.

Run `xpd optimize --questions` to read the questions and the facts that inform them. The supported fix goals are `faster` and `both`.

Pass a representative workload with `xpd optimize start --bench` to time the whole command. Use `--adapter perf.py` on a list or start to measure individual workloads. The adapter defines `workloads()`, which returns a mapping from names to zero-argument callables. A shell adapter emits a JSON object with a `workloads` array where each workload holds `name`, `median_ms`, `peak_bytes`, and `functions` (`file`, `name`, `line`, `cpu_ms`, `cumulative_cpu_ms`, `cpu_share`, and `calls`, using project-relative paths and fractional shares). A gate judges each workload on its own: no workload may get slower, and a fix with the goal `faster` must make at least one workload at least 2% faster with timings that do not overlap. A run calls `workloads()` once at `start` and once at each `gate`.

## Recorded run

```mermaid
stateDiagram-v2
    [*] --> start: xpd optimize start --check --bench --adapter
    start --> plan: xpd optimize plan (findings, goals, answered)
    plan --> gate: edit and commit
    gate --> plan: kept (checks pass, <= findings, goal met)
    gate --> drop: failed gate
    drop --> plan
    plan --> [*]: xpd optimize finish (all items settled)
```

1. **Start**: record the current commit, paths, project checks, and workload from a clean tracked tree with `xpd optimize start . --check "your-project-check" --bench "your-workload"` or `--adapter perf.py`. One of the two is required.
2. **List**: read the stable ID of each finding and each hotspot with `xpd optimize . --format json`.
3. **Plan**: record the ordered fixes, each naming the findings it removes, using `xpd optimize plan plan.json`.
4. **Approve**: record approval for an interface change with `xpd optimize approve fix-id`.
5. **Gate**: commit one fix and run `xpd optimize gate fix-id`. When a benchmark is set on `start`, every fix must cut median time by at least 2% with non-overlapping intervals (`after.max_ms < before.min_ms`).
6. **Drop**: return to the run's current commit and record a reason with `xpd optimize drop fix-id --reason "reason"`.
7. **Status**: show the current run, its recorded answers, and the next stage with `xpd optimize status`.
8. **Finish**: compare against the starting commit with `xpd optimize finish`. An open fix causes exit 1. Advice that is left needs no reason.

## Pytest capture ranking and workload comparison

Pass `--pytest-capture MANIFEST` to inspect recorded pytest JUnit XML and optional `pytest --durations=0` or `pytest --hypothesis-show-statistics` text logs without executing pytest or importing project code. A version 1 manifest is UTF-8 JSON with paths relative to the manifest directory:

```json
{
  "version": 1,
  "revision": "<full-40-char-git-sha>",
  "mode": "serial",
  "junit": {"path": "run.xml", "sha256": "<sha256>"},
  "log": {"path": "run.txt", "sha256": "<sha256>"}
}
```

- **Ranking (`--group-by module --packet N`):** Unions measured pytest modules with static optimize findings in both `--format json` and `--format text`. Timed modules sort first by unrounded JUnit seconds descending then canonical name ascending. In `serial` mode, output reports wall share and unattributed time, while `parallel` and `unknown` modes report worker-time totals with null share. Suppressed log durations (`hidden_durations_count`) and missing phases stay explicit instead of fabricating zero.
- **Durable comparison (`start` / `finish`):** `xpd optimize start PATH --pytest-capture BASE` persists the verified baseline snapshot atomically in the ledger and requires `BASE.revision` to match the baseline commit. `xpd optimize finish --pytest-capture AFTER` compares exact `(classname, name, outcome)` multisets, reconciles unique `test_estimator_passes_sklearn_checks` constructor updates, and inspects changed `tests/`, `conftest.py`, and pytest/Hypothesis config blobs via Git tree diff.
- **Approval boundary and limits:** Missing cases, new skips, failures, errors, ambiguous matches, and invalid captures hard-block finish and cannot be acknowledged (there is no force bypass flag). Changed constructors or test/config blobs print a canonical `comparison_digest` and require `xpd optimize finish --ack-workload DIGEST --reason TEXT` after human diff review, recording `reviewed_workload_change` (never `unchanged_workload`). Comparison verifies exact test IDs, outcomes, and Git tree diffs on test and configuration files. Review the changed test diff directly when prompted.
- **Benchmark samples and legacy logs:** Fresh `xpd optimize start --bench` and `--adapter` runs retain ordered `samples_ms` (excluding warmup) and structured `timing_verdicts` (`kept`, `insufficient_speedup`, `inconclusive_overlap`, `regressed`). Legacy ledgers without `samples_ms` remain readable and explicitly report raw samples unavailable.

## Example

```console
$ xpd optimize --questions --format json | jq -c '{facts: (.facts | length), questions: (.questions | length)}'
{"facts":9,"questions":10}
```

## Exit status

A successful list or recorded stage exits 0. A rejected gate, open fix, or blocked/unacknowledged pytest workload comparison exits 1. Invalid manifests, digest mismatches, or bad CLI flags exit 2.
