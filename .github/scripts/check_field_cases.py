"""Replay field reports with real CLI edits in a disposable project."""

import json
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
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


RENAME_BOUNDARIES = {
    "lambda default": "reader = lambda x, load=load: load(x)\nassert reader(2) == 3",
    "outer iterable": "assert [load for load in [load(2)]] == [3]",
    "class namespace": "class Reader:\n    load = staticmethod(load)\nassert Reader.load(2) == 3",
    "conditional binding": "if True:\n    load_orders = None\nassert load(2) == 3",
    "builtin read": "assert open is not load and load(2) == 3",
    "plain prose": "assert load(2) == 3",
    "config target": "assert load(2) == 3",
    "notebook": "assert load(2) == 3",
    "batch collision": "from pkg.orders import save\nassert (load(2), save(2)) == (3, 1)",
}


def _check_rename_boundary(binary: Path, label: str, body: str) -> list[str]:
    errors: list[str] = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        files = {
            "pyproject.toml": '[project]\nname="example"\nversion="1"\n',
            "pkg/__init__.py": "",
            "pkg/orders.py": "def load(x):\n    return x + 1\n",
            "pkg/client.py": f"from pkg.orders import load\n{body}\n",
        }
        if label == "batch collision":
            files["pkg/orders.py"] += "\ndef save(x):\n    return x - 1\n"
        if label == "plain prose":
            files["README.md"] = "Use this package to load orders.\n"
        if label == "config target":
            files["conf/train.yaml"] = "_target_: pkg.orders.load\n"
        if label == "notebook":
            files["notes/demo.ipynb"] = json.dumps(
                {"cells": [{"cell_type": "code", "source": ["from pkg.orders import load"]}]}
            )
        for path, text in files.items():
            write(root / path, text)
        subprocess.run([sys.executable, "-B", "-m", "pkg.client"], cwd=root, check=True)
        rule = "python/generic-verb-name"
        plans = json.loads(
            subprocess.check_output(
                [binary, "plan", ".", "--rule", rule, "--format", "json"], cwd=root
            )
        )["plans"]
        if len(plans) != (2 if label == "batch collision" else 1):
            errors.append(f"{label}: missing rename plans")
            return errors
        target = "open" if label == "builtin read" else "load_orders"
        answers = [
            {
                "plan_id": p["plan_id"],
                "file_sha256": p["file_sha256"],
                "params": {"new_name": target},
            }
            for p in plans
        ]
        result = subprocess.run(
            [binary, "check", ".", "--apply-plan", "-", "--rule", rule, "--format", "json"],
            check=False,
            cwd=root,
            input=json.dumps({"answers": answers}),
            text=True,
            capture_output=True,
        )
        if result.returncode:
            if label == "plain prose" or any((root / p).read_text() != t for p, t in files.items()):
                errors.append(f"{label}: unexpected refusal or partial writes: {result.stderr}")
        elif label in {
            "batch collision",
            "config target",
            "notebook",
            "builtin read",
            "conditional binding",
        }:
            errors.append(f"{label}: unsafe rename accepted")
        elif subprocess.run(
            [sys.executable, "-B", "-m", "pkg.client"],
            cwd=root,
            capture_output=True,
            check=False,
        ).returncode:
            errors.append(f"{label}: caller behavior changed")
    return errors


def _check_shared_import(binary: Path) -> list[str]:
    errors: list[str] = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        write(root / "pkg/_impl.py", "def total(): return 100\ndef price(): return 3\n")
        write(
            root / "pkg/__init__.py",
            'from ._impl import total, price\n__all__ = ["total", "price"]\n',
        )
        write(
            root / "app.py",
            "from pkg._impl import total, price\nassert (total(), price()) == (100, 3)\n",
        )
        rule = "untangle/private-import-reexport"
        plans = json.loads(
            subprocess.check_output(
                [binary, "plan", ".", "--rule", rule, "--format", "json"], cwd=root
            )
        )["plans"]
        if len(plans) != 1 or not plans[0]["candidates"]:
            errors.append("shared import: expected one executable plan for the statement")
            return errors
        plan = plans[0]
        answer = {
            "plan_id": plan["plan_id"],
            "file_sha256": plan["file_sha256"],
            "params": plan["candidates"][0],
        }
        subprocess.run(
            [binary, "check", ".", "--apply-plan", "-", "--rule", rule, "--format", "json"],
            cwd=root,
            input=json.dumps({"answers": [answer]}),
            text=True,
            check=True,
        )
        subprocess.run([sys.executable, "-B", "app.py"], cwd=root, check=True)
        if "pkg._impl" in (root / "app.py").read_text():
            errors.append("shared import: private import remains")
    return errors


def check_workspace_answers(binary: Path, errors: list[str]) -> None:
    with ThreadPoolExecutor(max_workers=min(8, len(RENAME_BOUNDARIES) + 1)) as pool:
        futures = [
            pool.submit(_check_rename_boundary, binary, label, body)
            for label, body in RENAME_BOUNDARIES.items()
        ]
        futures.append(pool.submit(_check_shared_import, binary))
        for fut in futures:
            errors.extend(fut.result())


def _check_main_fixtures(binary: Path) -> list[str]:
    errors: list[str] = []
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
    return errors


def main():
    drop_git_environment()
    binary = Path(sys.argv[1]).resolve()
    errors: list[str] = []
    with ThreadPoolExecutor(max_workers=2) as pool:
        f_main = pool.submit(_check_main_fixtures, binary)
        if "--workspace-answers" in sys.argv:
            check_workspace_answers(binary, errors)
        errors.extend(f_main.result())
    if errors:
        sys.exit("field cases: " + ", ".join(errors))


if __name__ == "__main__":
    main()
