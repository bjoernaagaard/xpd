# Labels for the kinds that may block

`labels.csv` holds one row for each finding that an oracle labelled: an oracle is a check that
can prove a finding wrong without a person's opinion, such as deleting a definition and asking
`ruff` and `git grep` whether anything still names it.

`tools/oracle_label.py` writes the rows of `optimize repeated-call` and `optimize repeated-mask`.
It checks out the repositories of `tools/oracle_corpus.toml` at their commits under
`~/.cache/xpd-oracle`, runs `xpd optimize` there, and labels each finding with Python's `ast`:
a finding is false when the reported lines hold no matching expression, when control flow keeps
the expressions apart, when a name they read is written between them, or when they call a
function whose result changes. Run `python3 tools/oracle_label.py --xpd target/release/xpd
--write` after a change to either kind, and `--check` to prove the rows still match what xpd
reports. The other rows come from urllib3 at `90afd7d8`, PUDL at `838aed4`, click at `08b803c`
and attrs at `024bf01`, labelled by hand with the oracle named in each row. The `untangle
unreferenced` rows of OpenBB at `97d575e` and superset at `0637845` come from a script that
applies the same oracle to every Python finding: the label is false when `git grep -w` finds the
name on any line outside the definition, or when `ruff --select F821` finds a new undefined name
in the file once the definition is deleted. OpenBB has 116 Python findings, all labelled. superset
has 142 findings, and only its 84 Python findings are labelled, since `ruff` cannot check the 58
JS and TS ones. httpx has no `untangle unreferenced` finding.

## Dev and held-out repositories

Each `[[repo]]` of `tools/oracle_corpus.toml` has a `split`. The detectors were tuned against the
`dev` repositories, `pudl`, `urllib3`, `click` and `attrs`. The `heldout` repositories, `OpenBB`,
`superset` and `httpx`, measure whether a kind still holds on code it was not tuned on. Every
`repo` in `labels.csv` must appear in the corpus with `split` `dev` or `heldout`, or the gate fails.
Each `name` must appear once in the corpus. A second entry with the same `name` fails the gate
rather than replacing the earlier `split`.

`.github/scripts/check_blocking_gate.py` reads this file, `tools/oracle_corpus.toml` and
`src/ledger/blocking_kinds.txt`. A kind may be in `blocking_kinds.txt` only when its rows clear
both bars. A `true` label means the oracle could not prove the finding wrong. Every `label` must be
`true` or `false`, or the gate fails and leaves the row out of every count. A finding is its `workflow`,
`kind`, `repo`, `commit` and `place`. The `why` column is free text, so rewording it, adding
spaces, or adding or removing backticks never makes a new finding.

`optimize repeated-call` and `optimize repeated-mask` can report several expressions on one line,
so a `true` row of these kinds also holds the expression its `why` names, compared by its Python
syntax tree. Two expressions on one line therefore count twice. The `why` of such a `true` row must
match `` ^`([^`]+)` matches on lines \d+(?:, \d+)*$ ``, exactly as `tools/oracle_label.py` writes it.
The quoted code must parse as one Python expression, or be the exact 60-character cut of
`ast.unparse(first)[:60]`: 60 characters, no leading space, starting with a letter or `_`, and
holding an open `(`. Any other `true` row, such as `same finding`, a closing backtick moved past
`matches`, a short fragment that does not parse, or a cut subscript with no `(`, fails the gate. A
cut that holds no `(` is written out whole from the labelled commit instead, as row 1113 is. A `false` row of these kinds
names no expression, so it must be the only row at its place.
A repeated finding counts once and fails the gate for a promoted kind.

| Bar | Rows | Labels | Repositories | Precision | Wilson 95% lower bound |
| --- | --- | --- | --- | --- | --- |
| Overall | all | at least 30 | at least 2 | at least 90% | at least 75% |
| Held-out | `heldout` repositories only | at least 10 | at least 2 | at least 90% | at least 75% |

| Kind | True | Labelled | Repositories | Held-out true | Held-out labelled | Held-out repositories | Blocks |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `optimize repeated-call` | 594 | 616 | 6 | 488 | 510 | OpenBB, superset | yes |
| `optimize repeated-mask` | 50 | 51 | 3 | 31 | 31 | OpenBB, superset | yes |
| `untangle unreferenced` | 222 | 236 | 5 | 186 | 200 | OpenBB, superset | yes |
| `data-prep no-inplace` | 39 | 39 | 3 | 36 | 36 | OpenBB, superset | advice-only (overall 100.0% / 91.0% LB, held-out 100.0% / 90.4% LB; pending promotion approval) |
| `data-prep silent-dtype-coercion` | 83 | 83 | 3 | 65 | 65 | OpenBB, superset | advice-only (overall 100.0% / 95.6% LB, held-out 100.0% / 94.4% LB; pending promotion approval) |
| `data-prep merge-without-validate` | 110 | 139 | 3 | 10 | 10 | OpenBB, superset | no (overall 79.1% / 71.6% LB, held-out 100.0% / 72.2% LB; below both bars) |

No `harden` kind has an oracle that can prove a finding wrong without running the tests, so
every `harden` finding stays advice. At the corpus commits, `flaky-test` has 67 findings in 5
repositories, `sleep-or-retry` 10, `disabled-test` 3 and `dual-key-fallback` 2.
