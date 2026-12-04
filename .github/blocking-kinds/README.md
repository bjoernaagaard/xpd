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
and attrs at `024bf01`, labelled by hand with the oracle named in each row.

`.github/scripts/check_blocking_gate.py` reads this file and `src/ledger/blocking_kinds.txt`.
A kind may be in `blocking_kinds.txt` only when its rows here number at least 30, come from at
least 2 repositories, are at least 90% `true`, and have a Wilson 95% lower bound of at least
75%. A `true` label means the oracle could not prove the finding wrong.

| Kind | True | Labelled | Repositories | Blocks |
| --- | --- | --- | --- | --- |
| `optimize repeated-call` | 602 | 626 | 6 | yes |
| `optimize repeated-mask` | 50 | 51 | 3 | yes |
| `untangle unreferenced` | 36 | 36 | 3 | yes |

No `harden` kind has an oracle that can prove a finding wrong without running the tests, so
every `harden` finding stays advice. At the corpus commits, `flaky-test` has 67 findings in 5
repositories, `sleep-or-retry` 10, `disabled-test` 3 and `dual-key-fallback` 2.
