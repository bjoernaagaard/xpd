"""Fail when a finding kind may block without the oracle labels that carry it.

`src/ledger/blocking_kinds.txt` names the kinds that may stop a recorded run or
`xpd audit --strict-clean`. Each needs rows in `.github/blocking-kinds/labels.csv`: at least 30
from at least 2 repositories, at least 90% true, and a Wilson 95% lower bound of at least 75%.
No kind may decide for itself, so only `src/ledger.rs` may define `fn blocks(self)`.
"""

import collections
import csv
import math
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
TABLE = ROOT / "src/ledger/blocking_kinds.txt"
LABELS = ROOT / ".github/blocking-kinds/labels.csv"
MIN_LABELS, MIN_REPOSITORIES, MIN_PRECISION, MIN_LOWER_BOUND = 30, 2, 0.90, 0.75


def wilson_lower_bound(right: int, total: int, z: float = 1.96) -> float:
    if total == 0:
        return 0.0
    share = right / total
    centre = share + z * z / (2 * total)
    spread = z * math.sqrt(share * (1 - share) / total + z * z / (4 * total * total))
    return (centre - spread) / (1 + z * z / total)


def main() -> int:
    labels = collections.defaultdict(collections.Counter)
    repositories = collections.defaultdict(set)
    with LABELS.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file):
            key = (row["workflow"], row["kind"])
            labels[key][row["label"]] += 1
            repositories[key].add(row["repo"])
    errors = []
    kinds = [
        tuple(line.split(" ", 1))
        for line in TABLE.read_text(encoding="utf-8").splitlines()
        if line.strip() and not line.startswith("#")
    ]
    for key in kinds:
        if len(key) != 2 or " " in key[1]:
            errors.append(f"blocking_kinds.txt: `{' '.join(key)}` is not `<workflow> <kind>`")
            continue
        right, wrong = labels[key]["true"], labels[key]["false"]
        total = right + wrong
        precision = right / total if total else 0.0
        lower = wilson_lower_bound(right, total)
        reasons = []
        if total < MIN_LABELS:
            reasons.append(f"{total} oracle labels, needs {MIN_LABELS}")
        if len(repositories[key]) < MIN_REPOSITORIES:
            reasons.append(f"labels from {len(repositories[key])} repositories, needs {MIN_REPOSITORIES}")
        if precision < MIN_PRECISION:
            reasons.append(f"precision {precision:.0%}, needs {MIN_PRECISION:.0%}")
        if lower < MIN_LOWER_BOUND:
            reasons.append(f"Wilson lower bound {lower:.0%}, needs {MIN_LOWER_BOUND:.0%}")
        if reasons:
            errors.append(f"`{key[0]} {key[1]}` blocks without proof: " + "; ".join(reasons))
    for path in sorted((ROOT / "src").rglob("*.rs")):
        if path != ROOT / "src/ledger.rs" and re.search(
            r"fn blocks\(self\)", path.read_text(encoding="utf-8")
        ):
            errors.append(f"{path.relative_to(ROOT)}: a kind decides for itself whether it blocks")
    for error in errors:
        print(f"blocking gate: {error}", file=sys.stderr)
    print(f"blocking gate: {len(kinds)} blocking kinds, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
