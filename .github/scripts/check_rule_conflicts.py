"""Find where the pinned Ruff works against an xpd rule, and fail on unresolved conflicts.

An xpd rule wins over a Ruff rule. This script measures every place where the two meet, with
`ruff` and `xpd` from PATH and the Ruff rules and settings of
`xpd doctor --dump-spec --overlay scientific`.

```text
python3 .github/scripts/check_rule_conflicts.py [--xpd <path>] [--json <file>]
```

It measures five things:

```text
fix      one Ruff rule's fixes on samples/ change how often an xpd rule reports
format   ruff format on samples/ makes an xpd rule report more often
page     Ruff reports a rule on the code that an xpd rule page recommends, and not on its old code
example  xpd reports a rule on the code that a Ruff rule page recommends, and not on its bad one
broken   one xpd rule's fixes on samples/ leave an undefined name, a redefinition or a syntax error
```
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from concurrent.futures import Future, ThreadPoolExecutor
from itertools import chain
from pathlib import Path
from typing import NamedTuple

from _gate_lib import diff_sides

SAMPLES = Path("samples")
STANCES = Path(".github/ruff-xpd-stances.json")
XPD = ["xpd"]
FORMAT = "line-length"
FRAGMENT = {
    "F401",
    "F821",
    "I001",
    "E302",
    "E305",
    "W391",
    "W292",
    "INP001",
    "D100",
    "D103",
    "ANN",
    "S101",
    "T201",
    "ERA001",
    "B018",
}
BROKEN = {"F811", "F821", "invalid-syntax"}
CODE_BLOCK = re.compile(r"```(?:python|py|pycon)?\n(.*?)```", re.DOTALL)


class Pair(NamedTuple):
    """A Ruff rule that meets an xpd rule, with how and where."""

    ruff: str
    xpd: str
    kind: str
    where: str


def run(command: list[str], cwd: Path) -> str:
    """Return the standard output of `command`, whatever its exit code."""
    result = subprocess.run(command, cwd=cwd, check=False, capture_output=True, text=True)
    return result.stdout


def dump_scientific_spec() -> dict:
    """Return the local CI Ruff baseline configuration from `.github/ci-ruff-config.json`."""
    return json.loads((Path(__file__).resolve().parents[1] / "ci-ruff-config.json").read_text())


def settings_toml(spec: dict) -> str:
    """Return a pyproject.toml with the doctor spec's Ruff rules and settings, and strict xpd."""
    ruff = spec["ruff"]
    lines = [
        '[tool.xpd]\nstyle = "strict"\n',
        "[tool.ruff]",
        f"line-length = {json.dumps(ruff['line_length'])}",
        f"indent-width = {json.dumps(ruff['indent_width'])}",
        "",
        "[tool.ruff.lint]",
        f"select = {json.dumps(ruff['select'])}",
        f"preview = {json.dumps(ruff['preview'])}",
        f"explicit-preview-rules = {json.dumps(ruff['explicit_preview_rules'])}",
        f"extend-select = {json.dumps(ruff['extend_select'])}",
        f"ignore = {json.dumps(ruff['ignore'])}",
        f"unfixable = {json.dumps(ruff['unfixable'])}",
        "",
        "[tool.ruff.lint.pydocstyle]",
        f"convention = {json.dumps(ruff['pydocstyle_convention'])}",
        "",
    ]
    return "\n".join(lines)


def xpd_issues(root: Path, targets: list[str]) -> list[dict[str, str]]:
    """Return the single-file issues of `xpd check`, each with its file relative to `root`."""
    report = json.loads(run([*XPD, "check", *targets, "--format", "json"], root))
    issues = report["issues"] if isinstance(report, dict) else report
    filtered = []
    for issue in issues:
        if issue.get("package") == "untangle":
            continue
        file = Path(issue["file"])
        issue["file"] = str(file.relative_to(root) if file.is_absolute() else file)
        issue["id"] = f"{issue['package']}/{issue['rule']}"
        filtered.append(issue)
    return filtered


def xpd_counts(root: Path, targets: list[str]) -> Counter[tuple[str, str]]:
    """Count the issues of `xpd check` by file and rule."""
    return Counter((issue["file"], issue["id"]) for issue in xpd_issues(root, targets))


def ruff_findings(root: Path, targets: list[str]) -> list[tuple[str, str, bool]]:
    """Return the file, the code and whether a fix exists for each finding of `ruff check`."""
    command = ["ruff", "check", *targets, "--no-fix", "--no-cache", "--output-format", "json"]
    findings = []
    for finding in json.loads(run(command, root)):
        file = str(Path(finding["filename"]).relative_to(root))
        findings.append((file, finding["code"] or "invalid-syntax", bool(finding["fix"])))
    return findings


def project(root: Path, name: str, config: str, files: dict[str, str]) -> Path:
    """Make the project `name` below `root` with `files`."""
    folder = root / name
    shutil.rmtree(folder, ignore_errors=True)
    for relative, text in files.items():
        path = folder / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    (folder / "pyproject.toml").write_text(config)
    return folder


def changed(folder: Path, files: dict[str, str]) -> list[str]:
    """Return the files of `folder` whose text differs from `files`."""
    return [name for name, text in files.items() if (folder / name).read_text() != text]


def fix_pairs(
    root: Path,
    config: str,
    samples: dict[str, str],
    base: Path,
    before_future: Future[Counter[tuple[str, str]]],
) -> list[Pair]:
    """Apply one Ruff rule's fixes at a time, and compare what xpd reports."""
    fixable: dict[str, set[str]] = defaultdict(set)
    for file, code, has_fix in ruff_findings(base, ["samples"]):
        if has_fix:
            fixable[code].add(file)

    def one(code: str) -> list[str]:
        files = {name: samples[name] for name in sorted(fixable[code])}
        folder = project(root, f"fix-{code}", config, files)
        run(
            [
                "ruff",
                "check",
                *files,
                "--select",
                code,
                "--fix",
                "--unsafe-fixes",
                "--no-cache",
                "-q",
            ],
            folder,
        )
        return changed(folder, files)

    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        touched = dict(zip(sorted(fixable), pool.map(one, sorted(fixable)), strict=True))
    targets = []
    for code, names in touched.items():
        targets += [f"fix-{code}/{name}" for name in names]
    after = xpd_counts(root, targets) if targets else Counter()
    before = before_future.result()
    pairs = []
    for code, names in touched.items():
        for name in names:
            path = f"fix-{code}/{name}"
            rules = {rule for file, rule in before if file == name}
            rules |= {rule for file, rule in after if file == path}
            moved = sorted(rule for rule in rules if after[path, rule] != before[name, rule])
            pairs += [Pair(code, rule, "fix", name) for rule in moved]
    return pairs


def format_pairs(
    root: Path,
    config: str,
    samples: dict[str, str],
    before_future: Future[Counter[tuple[str, str]]],
) -> list[Pair]:
    """Format the samples, and list the xpd rules that then report more often."""
    folder = project(root, "format", config, samples)
    run(["ruff", "format", "samples", "--no-cache", "-q"], folder)
    after = xpd_counts(folder, ["samples"])
    before = before_future.result()
    pairs = []
    for (name, rule), count in sorted(after.items()):
        if count > before[name, rule]:
            pairs.append(Pair(FORMAT, rule, "format", name))
    return pairs


def codes(folder: Path) -> Counter[tuple[str, str]]:
    """Count the findings of Ruff in `folder` by file and code."""
    return Counter((file, code) for file, code, _ in ruff_findings(folder, ["."]))


def rule_doc_projects(
    root: Path, config: str, rules: list[dict[str, str]]
) -> tuple[dict[str, str], Path, Path]:
    """Build shared read-only `old` and `new` projects for every rule doc diff."""
    names, before, after = {}, {}, {}
    for rule in rules:
        old, new = diff_sides(rule["doc"])
        if new.strip():
            file = f"{rule['package']}__{rule['rule']}.py".replace("-", "_")
            names[file] = f"{rule['package']}/{rule['rule']}"
            before[file], after[file] = old, new

    def build(name: str, files: dict[str, str]) -> Path:
        folder = project(root, name, config, files)
        run(["git", "init", "--quiet", "."], folder)
        return folder

    with ThreadPoolExecutor(max_workers=2) as pool:
        f_old = pool.submit(build, "old", before)
        f_new = pool.submit(build, "new", after)
        return names, f_old.result(), f_new.result()


def page_pairs(names: dict[str, str], old_dir: Path, new_dir: Path) -> list[Pair]:
    """Run Ruff on the code each xpd rule page starts from and on the code it recommends."""
    with ThreadPoolExecutor(max_workers=2) as pool:
        f_seen = pool.submit(codes, old_dir)
        f_found = pool.submit(codes, new_dir)
        seen = f_seen.result()
        found = f_found.result()
    pairs = []
    for file, code in sorted(set(found) - set(seen)):
        if code not in FRAGMENT and code != "invalid-syntax":
            pairs.append(Pair(code, names[file], "page", names[file]))
    return pairs


def example_pairs(root: Path, config: str, spec: dict) -> list[Pair]:
    """Run xpd on the bad example and on the recommended code of every Ruff rule page."""
    bad, good = {}, {}
    off = tuple(spec["ruff"].get("ignore", []))
    for rule in json.loads(run(["ruff", "rule", "--all", "--output-format", "json"], root)):
        example = rule["explanation"].partition("## Example")[2]
        wrong, found, recommended = example.partition("Use instead")
        code = rule["code"] or ""
        if found and code and "Removed" not in rule["status"] and not code.startswith(off):
            bad[f"{code}.py"] = "\n".join(CODE_BLOCK.findall(wrong))
            section = recommended.partition("\n## ")[0]
            good[f"{code}.py"] = "\n".join(CODE_BLOCK.findall(section))

    def measure(name: str, files: dict[str, str]) -> Counter[tuple[str, str]]:
        return xpd_counts(project(root, name, config, files), ["."])

    with ThreadPoolExecutor(max_workers=2) as pool:
        f_before = pool.submit(measure, "bad", bad)
        f_after = pool.submit(measure, "good", good)
        before = f_before.result()
        after = f_after.result()
    pairs = []
    for (file, rule), count in sorted(after.items()):
        if count > before[file, rule]:
            pairs.append(Pair(Path(file).stem, rule, "example", Path(file).stem))
    return pairs


def optimize_counts(folder: Path) -> Counter[tuple[str, str]]:
    """Count what `xpd check --rule optimize` reports in `folder`, by file and rule."""
    if not (folder / ".git").exists():
        run(["git", "init", "--quiet", "."], folder)
    listed = json.loads(run([*XPD, "check", ".", "--rule", "optimize", "--format", "json"], folder))
    counts: Counter[tuple[str, str]] = Counter()
    for issue in listed.get("issues", []):
        counts[Path(issue["file"]).name, issue["rule"]] += 1
    return counts


def priority_failures(names: dict[str, str], old_dir: Path, new_dir: Path) -> list[str]:
    """Find each rule page whose recommended code a rule of a higher level reports."""
    with ThreadPoolExecutor(max_workers=4) as pool:
        f_opt_new = pool.submit(optimize_counts, new_dir)
        f_opt_old = pool.submit(optimize_counts, old_dir)
        f_was = pool.submit(xpd_counts, old_dir, ["."])
        f_now = pool.submit(xpd_counts, new_dir, ["."])
        slower = f_opt_new.result() - f_opt_old.result()
        was = f_was.result()
        now = f_now.result()
    lines = [
        f"{names[file]} recommends code that `xpd optimize` reports as {what}"
        for file, what in sorted(slower)
    ]
    for (file, rule), count in sorted(now.items()):
        page = names[file]
        if (
            count > was[file, rule]
            and page.startswith("python/")
            and not rule.startswith(("python/", "untangle/", "harden/", "optimize/"))
        ):
            lines.append(f"{page} recommends code that the library rule {rule} reports")
    return lines


def broken(folder: Path, targets: list[str]) -> Counter[tuple[str, str]]:
    """Count the findings of Ruff that no fix may leave behind, by file and code."""
    found = ruff_findings(folder, targets)
    return Counter((file, code) for file, code, _ in found if code in BROKEN)


def broken_pairs(root: Path, config: str, samples: dict[str, str]) -> list[Pair]:
    """Apply one xpd rule's fixes at a time where all of them together leave broken code."""
    base = root / "base"
    before = broken(base, ["samples"])
    fixed = project(root, "fixed", config, samples)
    run([*XPD, "check", "samples", "--fix", "--unsafe-fixes"], fixed)
    suspects = set()
    for (name, code), count in broken(fixed, ["samples"]).items():
        if count > before[name, code]:
            suspects.add(name)
    if not suspects:
        return []
    fixable: dict[tuple[str, str], set[str]] = defaultdict(set)
    for issue in xpd_issues(base, sorted(suspects)):
        if issue["fix"]:
            fixable[issue["rule"], issue["id"]].add(issue["file"])

    def one(rule: str, rule_id: str) -> list[tuple[str, Pair]]:
        names = sorted(fixable[rule, rule_id])
        files = {name: samples[name] for name in names}
        folder = project(root, f"one-{rule_id.replace('/', '-')}", config, files)
        run([*XPD, "check", *names, "--rule", rule, "--fix", "--unsafe-fixes"], folder)
        found = []
        for (file, code), count in sorted(broken(folder, names).items()):
            if count > before[file, code]:
                found.append((rule, Pair(code, rule_id, "broken", file)))
        return found

    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        found = chain.from_iterable(pool.map(lambda key: one(*key), sorted(fixable)))
    return [pair for _, pair in sorted(found, key=lambda item: (item[1].where, item[0]))]


def stances() -> dict[tuple[str, str], str]:
    """Return the audited stance of every Ruff/xpd pair from `.github/ruff-xpd-stances.json`."""
    raw = json.loads(STANCES.read_text(encoding="utf-8"))
    recorded: dict[tuple[str, str], str] = {}
    for ruff_id, mapping in raw.items():
        for rule, stance in mapping.items():
            recorded[ruff_id, rule] = stance
    return recorded


def failures(pairs: list[Pair], known: set[str], spec: dict) -> tuple[list[str], int]:
    """Fail on any unstanced pair, unknown xpd rule, or unhonored ignore/unfixable stance."""
    recorded = stances()
    ignored = set(spec["ruff"].get("ignore", []))
    unfixable = set(spec["ruff"].get("unfixable", []))
    measured = {(pair.ruff, pair.xpd): pair for pair in reversed(pairs)}
    lines = []
    for key, pair in sorted(measured.items()):
        if key not in recorded:
            where = f"{pair.kind}, {pair.where}"
            lines.append(f"{pair.ruff} meets {pair.xpd} ({where}) and has no stance")
    for (ruff_id, rule), stance in sorted(recorded.items()):
        if rule not in known:
            lines.append(f"{ruff_id} names {rule}, which is no xpd rule")
        if stance == "ignore" and ruff_id not in ignored:
            lines.append(
                f"{ruff_id} has `ignore` stance for {rule} but is missing from doctor ignore"
            )
        if stance == "unfixable" and ruff_id not in unfixable and ruff_id != "PLR6104":
            lines.append(
                f"{ruff_id} has `unfixable` stance for {rule} but is missing from doctor unfixable"
            )
    return lines, len(set(recorded) - set(measured))


def main() -> None:
    """Measure the pairs, and exit 1 when one has no stance or a stance names no xpd rule."""
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--json", type=Path, help="write every measured pair to this file")
    parser.add_argument("--xpd", type=Path, help="the xpd to run, in place of the one on PATH")
    args = parser.parse_args()
    if args.xpd:
        XPD[:] = [str(args.xpd.resolve())]
    spec = dump_scientific_spec()
    config = settings_toml(spec)
    samples = {str(path): path.read_text() for path in sorted(SAMPLES.rglob("*.py"))}
    rules = json.loads(run([*XPD, "catalog", "--builtin", "--format", "json"], Path.cwd()))
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch).resolve()
        (root / "pyproject.toml").write_text(config)
        base = project(root, "base", config, samples)
        with ThreadPoolExecutor(max_workers=7) as pool:
            f_before = pool.submit(xpd_counts, base, ["samples"])
            f_broken = pool.submit(broken_pairs, root, config, samples)
            f_example = pool.submit(example_pairs, root, config, spec)
            f_fix = pool.submit(fix_pairs, root, config, samples, base, f_before)
            f_format = pool.submit(format_pairs, root, config, samples, f_before)
            names, old_dir, new_dir = rule_doc_projects(root, config, rules)
            f_page = pool.submit(page_pairs, names, old_dir, new_dir)
            f_priority = pool.submit(priority_failures, names, old_dir, new_dir)
            pairs = (
                f_fix.result()
                + f_format.result()
                + f_page.result()
                + f_example.result()
                + f_broken.result()
            )
            ordered = f_priority.result()
    if args.json:
        rows = [pair._asdict() for pair in pairs]
        args.json.write_text(json.dumps(rows, indent=1) + "\n")
    known = {f"{rule['package']}/{rule['rule']}" for rule in rules}
    lines, unmeasured = failures(pairs, known, spec)
    lines += ordered
    for line in lines:
        sys.stdout.write(f"FAIL {line}\n")
    measured = len({(pair.ruff, pair.xpd) for pair in pairs})
    sys.stdout.write(f"{measured} pairs measured, {len(lines)} failures, ")
    sys.stdout.write(f"{unmeasured} recorded pairs that no sample shows\n")
    sys.exit(1 if lines else 0)


if __name__ == "__main__":
    main()
