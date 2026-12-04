Run `xpd enhance harden` to find silent failures, fixed waits, retries, and unreliable tests, and verify every fix against a reliability checklist and determinism gate. See the [hardening guide](../../../guides/harden/) for a full walkthrough.

| Group | Finding kinds |
| --- | --- |
| Silent failure and reliability errors | `dual-key-fallback`, `fallback-on-exception`, `rule-issue` |
| Fixed waits and retries | `sleep-or-retry` |
| Disabled or unreliable tests | `disabled-test`, `flaky-test` |

The kinds of the first group count toward a recorded run and `xpd audit --strict-clean`. xpd lists `sleep-or-retry`, `disabled-test` and `flaky-test` as advice, which no run has to clear.

Go and Rust source can surface fixed waits and skipped tests.

Each module with a finding, including test files, gets six checklist items. Run `xpd enhance harden --questions` to read the questions and the facts that inform them. Set `goal` to `design` for a checklist fix.

At each gate, xpd repeats the first check after the checks pass. The exit status and the SHA-256 digest of stdout must agree with the first execution.

## Recorded run

1. **Start**: record the current commit, paths, and project checks from a clean tracked tree with `xpd enhance harden start . --check "your-project-check"`.
2. **List**: read stable finding IDs and checklist item IDs with `xpd enhance harden . --format json`.
3. **Plan**: record ordered fixes, accepted findings, and checklist verdicts (`pass`, `na`, or `accepted`) with reasons using `xpd enhance harden plan plan.json`.
4. **Approve**: record approval for an interface change with `xpd enhance harden approve fix-id`.
5. **Gate**: commit one fix and run `xpd enhance harden gate fix-id`. A `design` fix must edit a file that owns a cited checklist item.
6. **Drop**: return to the run's current commit and record a reason with `xpd enhance harden drop fix-id --reason "reason"`.
7. **Status**: show the current run, its recorded answers, and the next stage with `xpd enhance harden status`.
8. **Finish**: compare against the starting commit with `xpd enhance harden finish`. An open fix, a new finding without an accepted reason, or an unanswered checklist item causes exit 1.

## Example

Remove a silent fallback so that the real parse error reaches the caller.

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
$ xpd enhance harden loader.py --format json | jq -c '{kinds: [.findings[].kind], items: (.checklist | length)}'
{"kinds":["fallback-on-exception"],"items":6}
$ printf '%s\n' '{"fixes":[{"id":"propagate","title":"Let the parse error surface","goal":"design","questions":["loader.py/fails-loudly"]}]}' | xpd enhance harden plan - --format json | jq -c .next.stage
"fix"
$ sed -i -e '10,13d' -e '2,5c\    return parse_count(raw)' loader.py && git -c user.name=xpd -c user.email=xpd@example.com -c commit.gpgsign=false commit -qam "Let the parse error surface"
$ xpd enhance harden gate propagate --format json | jq -c '.run.answered["loader.py/fails-loudly"].verdict'
"fixed"
$ xpd enhance harden finish --format json | jq -c .run.finished
xpd: 1 findings at the start, 0 now: 1 fixed, 0 added, 0 accepted, 0 left without a reason; lines 13 -> 6
true
```

## Exit status

A successful list or recorded stage exits 0. A rejected gate or a finish blocked by findings or checklist items exits 1. Invalid input exits 2.
