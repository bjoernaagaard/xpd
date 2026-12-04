---
title: Harden Python code
description: Find silent failures, fixed waits, retries, and unreliable tests, then verify every fix with the xpd enhance harden determinism gate.
sidebar:
  order: 8
---

Run `xpd enhance harden <paths>` to find silent failures, fixed waits, retries, and unreliable tests across a Python repository, and prove every fix against a recorded determinism gate.

```mermaid
flowchart LR
    Code["Python modules and tests"] --> Survey["Find silent fallbacks, waits, and flaky tests"]
    Survey --> Loop["start -> plan -> gate (runs check twice) -> finish"]
```

## What xpd enhance harden checks

| Group | Finding kinds | What it catches |
| --- | --- | --- |
| Silent failure and reliability errors | `dual-key-fallback`, `fallback-on-exception`, `rule-issue` | Dual-key fallbacks, silent fallback-on-exception paths, and error-severity lint findings |
| Fixed waits and retries | `sleep-or-retry` | `time.sleep`, `asyncio.sleep`, and retry wrappers hiding timing bugs |
| Disabled or unreliable tests | `disabled-test`, `flaky-test` | Skipped tests, test sleeps, reruns, suppressed health checks, and mock imports |

Every finding of this track is advice: a fix may name one, and no run or audit has to clear one. A kind blocks only after an oracle that can prove a finding wrong has labelled at least 30 of its findings and at least 90% were right, and no kind has reached that. Run `xpd enhance harden --questions` to inspect the six reliability questions. At every gate, `xpd` runs the first `--check` command twice and verifies that both exit status and stdout SHA-256 digest match.

## Walkthrough on a failing module

Save a module that hides a parse error behind a second parser, start a recorded run, fix it, and close the ledger.

```python title="loader.py"
def load_count(raw):
    try:
        return parse_count(raw)
    except Exception:
        return parse_count_v1(raw)


def parse_count(raw):
    return int(raw)


def parse_count_v1(raw):
    return int(raw.split("=")[1])
```

```console
$ git init -q && git add loader.py && git -c user.name=xpd -c user.email=xpd@example.com -c commit.gpgsign=false commit -qm start
$ xpd enhance harden start loader.py --check "python3 -m py_compile loader.py" --format json | jq -c '{findings: .run.was, next: .next.stage}'
{"findings":1,"next":"plan"}
$ xpd enhance harden loader.py --format json | jq -c '{findings: (.findings | length), advice: [.advice[].kind]}'
{"findings":0,"advice":["fallback-on-exception"]}
$ xpd enhance harden loader.py --format json | jq -c '{fixes: [{id: "propagate", title: "Let the parse error surface", findings: [.advice[].id]}]}' | xpd enhance harden plan - --format json | jq -c .next.stage
"fix"
$ sed -i -e '10,13d' -e '2,5c\    return parse_count(raw)' loader.py && git -c user.name=xpd -c user.email=xpd@example.com -c commit.gpgsign=false commit -qam "Let the parse error surface"
$ xpd enhance harden gate propagate --format json | jq -c '.run.rounds[0][0] | {outcome, fixed: (.fixed | length)}'
{"outcome":"kept","fixed":1}
$ xpd enhance harden finish --format json | jq -c .run.finished
xpd: 1 findings at the start, 0 now: 1 fixed, 0 added, 0 accepted, 0 left without a reason; lines 13 -> 6
true
```

## Run stages

1. Start from a clean commit with `xpd enhance harden start . --check "<project-check>"`.
2. List finding IDs with `xpd enhance harden . --format json`.
3. Record the fixes, each naming the findings it removes, with `xpd enhance harden plan plan.json`.
4. Approve interface changes with `xpd enhance harden approve <fix-id>`, commit one fix, and run `xpd enhance harden gate <fix-id>`.
5. Restore an abandoned edit before `xpd enhance harden drop <fix-id> --reason "<why>"`, check `xpd enhance harden status` after a break, and close the run with `xpd enhance harden finish`.

See the [command reference](../../commands/enhance/harden/) for every flag and subcommand.
