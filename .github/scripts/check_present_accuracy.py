"""Measure how accurately xpd charts, tables and views apply their rules to labeled figures.

Each file in samples/present draws one figure and states its truth in `# present:` comments:
the workflow that reviews it, the figure kind, the defects it really has, and the questions that
must and must not be scoped to it. Naive files carry their defects and clean twins carry none.

The check reviews every file and counts five kinds of error: a figure classified as the wrong
kind, a labeled defect not reported, a reported defect that is not labeled, a required question
missing or a forbidden question scoped, and a review that crashed. It prints each error, the
totals and the review time, and exits 1 when the total exceeds --max-errors.
"""

# ruff: noqa: INP001

import argparse
import json
import statistics
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path

CORPUS = Path("samples/present")
MARK = "# present:"
ERROR_KINDS = ("kind", "missed", "false", "scoping", "tool")


@dataclass
class Label:
    workflow: str
    kind: str
    defects: set[str]
    require: set[str]
    forbid: set[str]


@dataclass
class Result:
    path: Path
    seconds: float
    errors: list[tuple[str, str]] = field(default_factory=list)


def parse_label(path: Path) -> Label:
    fields: dict[str, str] = {}
    for line in path.read_text().splitlines():
        if line.startswith(MARK):
            for pair in line.removeprefix(MARK).split():
                key, _, value = pair.partition("=")
                fields[key] = value

    def names(key: str) -> set[str]:
        return {name for name in fields.get(key, "").split(",") if name}

    return Label(
        workflow=fields["workflow"],
        kind=fields["kind"],
        defects=names("defects"),
        require=names("require"),
        forbid=names("forbid"),
    )


def review(command: list[str], path: Path, label: Label) -> Result:
    started = time.perf_counter()
    completed = subprocess.run(  # noqa: S603
        [*command, label.workflow, str(path), "--format", "json"],
        check=False,
        capture_output=True,
        text=True,
    )
    result = Result(path=path, seconds=time.perf_counter() - started)
    if completed.returncode not in (0, 1):
        result.errors.append(
            ("tool", f"exit code {completed.returncode}: {completed.stderr.strip()[:200]}")
        )
        return result
    try:
        report = json.loads(completed.stdout)
    except json.JSONDecodeError as error:
        result.errors.append(("tool", f"output is not JSON: {error}"))
        return result

    kinds = sorted({figure["kind"] for figure in report["read"]["figures"]})
    if kinds != [label.kind]:
        result.errors.append(
            ("kind", f"classified as {kinds or 'no figure'}, labeled {label.kind}")
        )

    reported = {finding["kind"] for finding in report["findings"]}
    result.errors.extend(
        ("missed", f"{kind} not reported") for kind in sorted(label.defects - reported)
    )
    result.errors.extend(
        ("false", f"{kind} reported on a figure without it")
        for kind in sorted(reported - label.defects)
    )

    scoped = {item["question"] for item in report["checklist"]}
    result.errors.extend(
        ("scoping", f"question {name} not scoped") for name in sorted(label.require - scoped)
    )
    result.errors.extend(
        ("scoping", f"question {name} scoped to a {label.kind}")
        for name in sorted(label.forbid & scoped)
    )
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "command", nargs="*", default=["cargo", "run", "--quiet", "--"], help="the xpd command"
    )
    parser.add_argument(
        "--max-errors", type=int, default=0, help="highest total error count that passes"
    )
    args = parser.parse_args()

    results = [
        review(args.command, path, parse_label(path)) for path in sorted(CORPUS.glob("*.py"))
    ]
    for result in results:
        for error_kind, detail in result.errors:
            sys.stdout.write(f"{result.path}: {error_kind}: {detail}\n")

    totals = {error_kind: 0 for error_kind in ERROR_KINDS}
    for result in results:
        for error_kind, _ in result.errors:
            totals[error_kind] += 1
    total = sum(totals.values())
    seconds = [result.seconds for result in results]
    breakdown = ", ".join(f"{error_kind} {count}" for error_kind, count in totals.items())
    sys.stdout.write(
        f"Present accuracy: {total} errors on {len(results)} figures ({breakdown}); "
        f"review median {statistics.median(seconds):.3f} s, total {sum(seconds):.2f} s\n"
    )
    if total > args.max_errors:
        sys.stderr.write(f"{total} errors exceed the ceiling of {args.max_errors}\n")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
