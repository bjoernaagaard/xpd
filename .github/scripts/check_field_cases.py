"""Replay field reports with real CLI edits in a disposable project."""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

from _gate_lib import drop_git_environment, git, write

SOURCE = """import dspy
import pandas as pd

class Runner(dspy.Module):
    def __init__(self):
        self.predict = dspy.Predict("a -> b")
        self.bridge = BridgeRuntime()

    def run(self, value):
        self.predict.forward(a=value)
        return self.bridge.forward(value)

def render(spec):
    if spec.get("three_d") or spec.get("pattern") or spec.get("animate"):
        return min(spec["x"]), max(spec["x"])
    return [(x,y) for x,y in zip(spec["cats"],spec["values"],strict=True)]

def rows(cols):
    return [{"value": str(row["x"])} for row in pd.DataFrame(cols).to_dict("records")]

def labels(months):
    rows = []
    for record in months.to_dict("records"):
        zone = str(record["zone"])
        rows.append(
            (
                zone,
                float(record["price"]),
            )
        )
    return rows

def scored(df: pd.DataFrame):
    return min(df["x"]), [x*y for x,y in zip(df["x"],df["y"])]
"""

BUFFERS = """def make_buffer(length):
    return [0] * length
def buffers(n):
    return [make_buffer(n), make_buffer(n)]
def collect_buffers(n):
    return [make_buffer(2) for _ in range(n)]
for build in (buffers, collect_buffers):
    left,right=build(2)
    left[0]=9
    assert right[0]==0
"""


def main():
    drop_git_environment()
    binary = Path(sys.argv[1]).resolve()
    errors = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)

        def run(*args):
            result = subprocess.run(
                [binary, *args, "--format", "json"],
                cwd=root,
                capture_output=True,
                text=True,
                check=False,
            )
            if result.returncode not in (0, 1):
                sys.exit(result.stderr)
            return json.loads(result.stdout)

        write(root / "cases.py", SOURCE)
        write(root / "buffers.py", BUFFERS)
        write(
            root / "scale.py",
            "from sklearn.model_selection import train_test_split, cross_val_score\nfrom sklearn.preprocessing import StandardScaler\nscaler=StandardScaler()\nX_scaled=scaler.fit_transform(X)\ntrain_test_split(X_scaled)\nX_imp=imputer.fit_transform(X)\ncross_val_score(model,X_imp,y)\n",
        )
        write(root / "catalog.yml", "tool: py/data_facts.py\n")
        write(root / "py/data_facts.py", "".join(f"COLUMN_{i} = {i}\n" for i in range(12)))
        write(root / "py/other.py", "def measure_groups(data):\n    return data\n")
        git(root, "init", "-q")
        git(root, "add", ".")
        git(root, "commit", "-qm", "fixture")
        comparison = run("audit", "py", "--since", "HEAD")["check"]
        if comparison["new"] or comparison["resolved"]:
            errors.append(f"external catalog reference differs in snapshot {comparison}")
        if run("audit", "scale.py", "--since", "HEAD")["regression"]:
            errors.append("identical revision reported regression")
        if not run("check", "scale.py", "--rule", "sklearn/scaler-fit-before-split")["issues"]:
            errors.append("missing scaler before CV")
        write(
            root / "groups.py",
            """def flatten(groups: list[list[int]]) -> list[int]:
    return [point for group in groups for point in group]

def filtered(groups):
    return [point for group in groups for point in group if point > 0]

for groups, expected in [([], []), ([[], []], []), ([[3, 3], [], [-1, 2]], [3, 3, -1, 2])]:
    assert flatten(groups) == expected
assert filtered([[1, -1], [], [2]]) == [1, 2]
""",
        )
        write(
            root / "pyproject.toml",
            '[project]\nname="test"\ndependencies=["pandas","matplotlib"]\n',
        )
        for package in ("pandas-2.2", "matplotlib-3.10"):
            (root / f".venv/lib/python3.13/site-packages/{package}.dist-info").mkdir(parents=True)
        rendered = subprocess.check_output(
            [binary, "check", ".", "--rule", "pandas/missing-plotly", "--format", "text"],
            cwd=root,
            text=True,
        )
        if "info [pandas/missing-plotly] [plan]" not in rendered:
            errors.append("missing rendered plan")
        run(
            "check",
            "groups.py",
            "--rule",
            "python/comprehension-two-fors",
            "--fix",
            "--unsafe-fixes",
        )
        expanded = (root / "groups.py").read_text()
        if "points.extend(group)" not in expanded:
            errors.append(f"expected bulk append for flatten {expanded}")
        subprocess.run([sys.executable, "groups.py"], cwd=root, check=True)
        rules = [
            "dspy/direct-forward-call",
            "pandas/builtin-on-column",
            "pandas/zip-over-columns",
            "pandas/row-loop",
            "python/dual-key-fallback",
        ]
        flags = [v for rule in rules for v in ("--rule", rule)]
        reports = run("check", "cases.py", *flags)["issues"]
        for rule, count in zip(rules, [1, 1, 1, 0, 0], strict=True):
            actual = sum(f"{i['package']}/{i['rule']}" == rule for i in reports)
            if actual != count:
                errors.append(f"{rule} {actual} expected {count}")
        run("check", "cases.py", *flags, "--fix", "--unsafe-fixes")
        fixed = (root / "cases.py").read_text()
        expected = (
            "self.predict(a=value)",
            "self.bridge.forward(value)",
            'spec.get("pattern")',
            'min(spec["x"])',
        )
        errors.extend(f"lost {code}" for code in expected if code not in fixed)
        run("check", "buffers.py", "--rule", "optimize", "--fix", "--unsafe-fixes")
        if subprocess.run([sys.executable, "buffers.py"], cwd=root, check=False).returncode:
            errors.append("aliased mutable results")
        packages = [
            r
            for r in run("catalog", "--builtin")
            if r["package"] == "pandas"
            and r["rule"].startswith("missing-")
            and r["severity"] == "info"
        ]
        if len(packages) != 4 or any(r["remediation"] != "plan" for r in packages):
            errors.append("missing package plans")
    if errors:
        sys.exit("field cases: " + ", ".join(errors))


if __name__ == "__main__":
    main()
