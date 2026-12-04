"""Measure how accurately xpd charts, tables and views apply their rules to labeled figures.

Each file in samples/present draws one figure and states its truth in `# present:` comments:
the workflow that reviews it, the figure kind, the defects it really has, and the questions that
must and must not be scoped to it. Naive files carry their defects and clean twins carry none.

The check reviews every file and counts five kinds of error: a figure classified as the wrong
kind, a labeled defect not reported, a reported defect that is not labeled, a required question
missing or a forbidden question scoped, and a review that crashed. It prints each error, the
totals and the review time. Create fixtures live in create/<workflow>/<expected kind>/<form>.json.
Each must scaffold its named form and pass the same static review with no findings. The review
and create corpora have separate error ceilings.
"""

# ruff: noqa: INP001

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from pathlib import Path

CORPUS = Path("samples/present")
MARK = "# present:"
ERROR_KINDS = ("kind", "missed", "false", "scoping", "tool")
MAX_WORKERS = min(8, os.cpu_count() or 4)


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


def review(command: list[str], path: Path, label: Label, cwd: Path | None = None) -> Result:
    started = time.perf_counter()
    completed = subprocess.run(  # noqa: S603
        [*command, label.workflow, str(path), "--format", "json"],
        cwd=cwd,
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
    for kind in sorted(label.defects - reported):
        result.errors.append(("missed", f"{kind} not reported"))
    for kind in sorted(reported - label.defects):
        result.errors.append(("false", f"{kind} reported on a figure without it"))

    scoped = {item["question"] for item in report["checklist"]}
    for name in sorted(label.require - scoped):
        result.errors.append(("scoping", f"question {name} not scoped"))
    for name in sorted(label.forbid & scoped):
        result.errors.append(("scoping", f"question {name} scoped to a {label.kind}"))
    return result


def isolated_env(root: Path) -> dict[str, str]:
    """Return the environment for git and xpd runs inside the temporary repository at root.

    A hook run from a worktree exports that worktree's GIT_DIR, and `git init` with it set
    writes core.bare = true into the shared config of the real repository, so every GIT_
    variable is dropped.
    """
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    env["XDG_STATE_HOME"] = str(root / ".state")
    return env


def check_create_spec(command: list[str], path: Path, root: Path) -> list[str]:
    workflow = path.parent.parent.name
    spec = json.loads(path.read_text())
    shutil.copyfile(path, root / path.name)
    shutil.copyfile(path.parent / spec["data"], root / spec["data"])
    env = isolated_env(root)
    subprocess.run(["git", "init", "--quiet"], cwd=root, env=env, check=True)  # noqa: S607

    def create(*arguments: str) -> str:
        completed = subprocess.run(  # noqa: S603
            [*command, workflow, "create", *arguments, "--format", "json"],
            cwd=root,
            env=env,
            check=True,
            capture_output=True,
            text=True,
        )
        return completed.stdout

    state = json.loads(create("start", path.name))
    if state["stage"] == "routing":
        state = json.loads(create("route", state["run"], "--form", path.stem))
    if state.get("form") != path.stem:
        return [f"expected form {path.stem}, selected {state.get('form')}"]
    scaffold = root / spec["output"]
    if not scaffold.is_file():
        return [f"missing scaffold {spec['output']}: {state.get('error', '')}"]
    label = Label(workflow, path.parent.name, set(), set(), set())
    return [detail for _, detail in review(command, scaffold, label, root).errors]


def check_create_corpus(command: list[str], expected: set[tuple[str, str]]) -> int:
    started = time.perf_counter()
    if "/" in command[0]:
        command = [str(Path(command[0]).resolve()), *command[1:]]
    elif command == ["cargo", "run", "--quiet", "--"]:
        command = [*command[:-1], "--manifest-path", str(Path("Cargo.toml").resolve()), "--"]

    paths = sorted((CORPUS / "create").glob("*/*/*.json"))
    covered = {(path.parent.parent.name, path.stem) for path in paths}

    def run_one(path: Path) -> tuple[Path, list[str]]:
        try:
            with tempfile.TemporaryDirectory() as directory:
                return path, check_create_spec(command, path, Path(directory))
        except subprocess.CalledProcessError as error:
            return path, [(error.stderr or "").strip() or str(error)]
        except (OSError, ValueError, KeyError) as error:
            return path, [str(error)]

    with ThreadPoolExecutor(max_workers=MAX_WORKERS) as pool:
        outcomes = list(pool.map(run_one, paths))
    errors = 0
    for path, details in outcomes:
        for detail in details:
            sys.stdout.write(f"{path}: {detail}\n")
        errors += len(details)
    for workflow, form in sorted(expected - covered):
        sys.stdout.write(f"{workflow}: missing create fixture for {form}\n")
        errors += 1
    sys.stdout.write(
        f"Create accuracy: {errors} errors on {len(paths)} specs; "
        f"total {time.perf_counter() - started:.2f} s\n"
    )
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "command", nargs="*", default=["cargo", "run", "--quiet", "--"], help="the xpd command"
    )
    parser.add_argument(
        "--max-errors", type=int, default=0, help="highest total error count that passes"
    )
    parser.add_argument("--max-create-errors", type=int, default=0, help="create error ceiling")
    args = parser.parse_args()

    paths = sorted(CORPUS.glob("*.py"))
    labels = [parse_label(path) for path in paths]
    with ThreadPoolExecutor(max_workers=MAX_WORKERS) as pool:
        results = list(
            pool.map(
                lambda item: review(args.command, item[0], item[1]),
                zip(paths, labels, strict=True),
            )
        )
    for result in results:
        for error_kind, detail in result.errors:
            sys.stdout.write(f"{result.path}: {error_kind}: {detail}\n")

    totals = dict.fromkeys(ERROR_KINDS, 0)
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
    expected = {(label.workflow, label.kind) for label in labels}
    create_errors = check_create_corpus(args.command, expected)
    if create_errors > args.max_create_errors:
        sys.stderr.write(
            f"{create_errors} create errors exceed the ceiling of {args.max_create_errors}\n"
        )
    if total > args.max_errors:
        sys.stderr.write(f"{total} errors exceed the ceiling of {args.max_errors}\n")
        return 1
    return int(create_errors > args.max_create_errors)


if __name__ == "__main__":
    sys.exit(main())
