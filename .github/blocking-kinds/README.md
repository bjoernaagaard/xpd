# Labels for the kinds that may block

`labels.csv` holds one row for each finding that an oracle labelled: an oracle is a check that
can prove a finding wrong without a person's opinion, such as deleting a definition and asking
`ruff` and `git grep` whether anything still names it. The findings come from urllib3 at
`90afd7d8`, PUDL at `838aed4`, click at `08b803c` and attrs at `024bf01`. A row is kept only
while xpd still reports its finding.

`.github/scripts/check_blocking_gate.py` reads this file and `src/ledger/blocking_kinds.txt`.
A kind may be in `blocking_kinds.txt` only when its rows here number at least 30, come from at
least 2 repositories, are at least 90% `true`, and have a Wilson 95% lower bound of at least
75%. A `true` label means the oracle could not prove the finding wrong.

To let a kind block, label its findings with an oracle, add the rows, and add the kind to
`blocking_kinds.txt`. The gate fails the commit until the rows carry it.

`untangle unreferenced` has the rows to block: 36 labelled, all `true`. It is not in
`blocking_kinds.txt`, because what it still reports in a library is a public function that no
test or page names, and only the owner of the library can decide to delete one.
