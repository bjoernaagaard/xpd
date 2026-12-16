"""Verify unified `xpd check` convergence, workspace fixes, `--plan`/`--apply-plan`, and modes."""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

from _gate_lib import ROOT, drop_git_environment


def run_cmd(
    cmd: list[str], cwd: pathlib.Path, env: dict[str, str], stdin: str | None = None
) -> subprocess.CompletedProcess:
    return subprocess.run(
        cmd, cwd=cwd, env=env, input=stdin, capture_output=True, text=True, check=False
    )


def check_workspace_apis(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        package = root / "pkg"
        package.mkdir()
        (package / "__init__.py").write_text("from .model import Model as Public\n")
        model = package / "model.py"
        model.write_text(
            "class Model:\n    def __init__(self, *, rate: float = 1.0): self.rate = rate\n"
        )
        callers = root / "callers"
        callers.mkdir()
        (callers / "use.py").write_text(
            "from pkg import Public as Predictor\n"
            "x = Predictor(rate=1.0)\ny = Predictor(rate=2.0)\n"
            "def shadow(Predictor): return Predictor(rate=1.0)\n"
        )
        cached = {**env, "XPD_NO_CACHE": "0", "XPD_NO_EXTRA_INDEXES": "0"}
        for label, paths, lines in [
            ("live facade", ["pkg", "callers"], [2]),
            ("no signatures", ["callers"], []),
            ("new sidecar", ["callers"], [2]),
            ("live beats stale", ["pkg", "callers"], [3]),
        ]:
            if label == "new sidecar":
                result = run_cmd([binary, "index", "pkg"], root, cached)
                if result.returncode:
                    errors.append(f"{label}: {result.stderr}")
            if label == "live beats stale":
                model.write_text(model.read_text().replace("1.0", "2.0"))
            code, data = _wf71_check(
                binary, root, cached, *paths, "--rule", "untangle/default-argument"
            )
            if code or [i["line"] for i in data.get("issues", [])] != lines:
                errors.append(f"{label}: expected {lines}, got {code} {data}")

        (root / "pyproject.toml").write_text(
            '[tool.xpd.canonical-apis]\n"ext.stats.norm" = "pkg.model.Model"\n'
        )
        for name, source, expected in [
            ("direct", "from ext.stats import other, norm as normal\nnormal()\n", [1]),
            ("module", "from ext import stats as s\ns.norm.pdf(x)\ns.norm.cdf(x)\n", [2]),
            ("qualified", "import ext.stats\next.stats.norm()\n", [2]),
            ("shadow", "import ext.stats as s\ndef f(s): return s.norm(x)\n", []),
            ("other", "from ext.linalg import norm\nnorm(x)\n", []),
            ("model", "from ext.stats import norm\n", []),
        ]:
            target = package / f"{name}.py"
            target.write_text(source)
            code, data = _wf71_check(
                binary,
                root,
                env,
                str(target),
                "--rule",
                "python/canonical-api",
                "--fail-on",
                "warning",
            )
            issues = data.get("issues", [])
            if code != int(bool(expected)) or [i["line"] for i in issues] != expected:
                errors.append(f"canonical API {name}: {code} {data}")
            if issues:
                issue = issues[0]
                if (
                    issue.get("fix") is not None
                    or issue.get("fix_plan") != "replace-node"
                    or "pkg.model.Model" not in issue["message"]
                ):
                    errors.append(f"canonical API plan {name}: {issue}")

        helper = (
            "def validate(values):\n"
            "    try:\n        data = np.asarray(values)\n"
            "    except (ValueError, TypeError, OverflowError) as error:\n"
            "        raise ValueError('bad input') from error\n"
            "    if data.dtype.kind not in 'iuf' or not np.isfinite(data).all():\n"
            "        raise ValueError('finite inputs required')\n"
            "    return np.asarray(data, dtype=np.float64)\n"
        )
        (package / "first.py").write_text(helper)
        (package / "second.py").write_text(
            helper.replace("validate", "convert").replace("data", "array")
        )
        (package / "third.py").write_text(helper.replace("isfinite", "isnan"))
        code, data = _wf71_check(
            binary, root, env, "pkg", "--rule", "untangle/duplicate-definition"
        )
        clones = data.get("issues", [])
        if (
            code
            or len(clones) != 1
            or len(clones[0].get("related", [])) != 1
            or "second.py" not in clones[0]["message"]
        ):
            errors.append(f"short normalized helpers: {code} {data}")


def check_ansi_reset(binary: str, env: dict[str, str], errors: list[str]) -> None:
    res = run_cmd(
        [binary, "check", "samples/good.py", "--format", "text", "--color", "always"],
        ROOT,
        env,
    )
    if "\x1b[" not in res.stderr or "xpd:\x1b[0m " not in res.stderr:
        errors.append(
            f"`xpd check --color always` summary missing ANSI reset after `xpd:`: {res.stderr!r}"
        )


def check_cli_modes(binary: str, env: dict[str, str], errors: list[str]) -> None:
    help_text = run_cmd([binary, "check", "--help"], ROOT, env).stdout
    required_flags = (
        "--fix",
        "--unsafe-fixes",
        "--plan",
        "--apply-plan",
        "--strict-clean",
        "--audit",
    )
    errors.extend(
        f"`xpd check --help` missing `{flag}`" for flag in required_flags if flag not in help_text
    )


MOVED_COMMAND_LAUNCHES = {
    "present": "uvx xpv@latest look",
    "charts": "uvx xpv@latest look",
    "tables": "uvx xpv@latest look",
    "views": "uvx xpv@latest look",
    "data-prep": "uvx xpo@latest workflow start data-prep",
    "time-series": "uvx xpo@latest workflow start time-series",
    "feature-engineering": "uvx xpo@latest workflow start feature-engineering",
    "modeling": "uvx xpo@latest workflow start modeling",
    "math-opt": "uvx xpo@latest workflow start math-opt",
    "dspy": "uvx xpo@latest workflow start dspy",
    "quest": "uvx xpo@latest quest",
}

HELP_EXAMPLE_LAUNCHES = {
    "find": "uvx xpd@latest find ",
    "check": "uvx xpd@latest check ",
    "equiv": "uvx xpd@latest equiv ",
}


def check_launch_guidance(binary: str, env: dict[str, str], errors: list[str]) -> None:
    for old, launch in MOVED_COMMAND_LAUNCHES.items():
        res = run_cmd([binary, old], ROOT, env)
        if res.returncode == 0 or launch not in res.stderr or "uv tool install" in res.stderr:
            errors.append(f"`xpd {old}` redirect must name `{launch}`: {res.stderr!r}")
    for command, launch in HELP_EXAMPLE_LAUNCHES.items():
        help_text = run_cmd([binary, command, "--help"], ROOT, env).stdout
        examples = help_text.split("Examples:", 1)[-1].strip().splitlines()
        if not examples or any(not line.strip().startswith(launch) for line in examples):
            errors.append(f"`xpd {command} --help` examples must start with `{launch}`: {examples}")


BARE_XPD_LAUNCH = re.compile(r"`xpd (check|fix|plan|apply-plan|audit|find|catalog)\b")


def check_audit_next_launches(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-next-launch-") as tmp:
        project = pathlib.Path(tmp)
        (project / "bad.py").write_text(
            "import numpy as np\n\ndef f(x, y):\n    return np.alltrue(x) and bool(y)\n",
            encoding="utf-8",
        )
        audit = run_cmd([binary, "check", ".", "--strict-clean", "--format", "json"], project, env)
        step = json.loads(audit.stdout or "{}").get("next") or {}
        command, then = step.get("command", ""), step.get("then", "")
        if not command.startswith("uvx xpd@latest check "):
            errors.append(f"strict-clean next.command must launch `uvx xpd@latest check`: {step}")
        if "`uvx xpd@latest audit " not in then or BARE_XPD_LAUNCH.search(then):
            errors.append(f"strict-clean next.then must launch only `uvx xpd@latest`: {then!r}")
        hint = run_cmd([binary, "check", "bad.py", "--rule", "no-such/rule"], project, env)
        if "`uvx xpd@latest find " not in hint.stderr or BARE_XPD_LAUNCH.search(hint.stderr):
            errors.append(f"unknown --rule must point at `uvx xpd@latest find`: {hint.stderr!r}")


def check_convergence(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-check-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "sample"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        target = project / "bad.py"
        target.write_text(
            "import numpy as np\n\ndef f(x, y):\n    return np.alltrue(x) and bool(y)\n",
            encoding="utf-8",
        )
        res = run_cmd([binary, "check", str(target), "--fix", "--format", "json"], project, env)
        if res.returncode != 0:
            errors.append(f"`xpd check --fix` failed: rc={res.returncode} stderr={res.stderr!r}")
            return
        data = json.loads(res.stdout)
        if data.get("fixed", 0) < 1 or data.get("issues"):
            errors.append(f"`xpd check --fix` did not converge: {data}")
        audit = run_cmd(
            [binary, "check", str(target), "--strict-clean", "--format", "json"], project, env
        )
        if audit.returncode != 0:
            errors.append(
                f"`xpd check --strict-clean` failed on clean file: "
                f"rc={audit.returncode} out={audit.stdout!r}"
            )


def check_workspace_modes(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-ws-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "wsdemo"\nversion = "0.1.0"\n[tool.xpd]\nstyle = "strict"\n',
            encoding="utf-8",
        )
        ws_dir = project / "untangle_demo"
        shutil.copytree(ROOT / "samples" / "untangle", ws_dir)
        main_py = ws_dir / "main.py"
        orphan = ws_dir / "orphan_util.py"
        cycle_a = ws_dir / "cycle_a.py"
        cycle_b = ws_dir / "cycle_b.py"

        safe_res = run_cmd(
            [binary, "check", str(ws_dir), "--fix", "--format", "json"], project, env
        )
        if safe_res.returncode not in (0, 1):
            errors.append(
                f"safe workspace `--fix` failed: rc={safe_res.returncode} {safe_res.stderr!r}"
            )
            return
        if "ascending=True" in main_py.read_text(encoding="utf-8"):
            errors.append("`xpd check --fix` missed safe `untangle/default-argument`")
        if not orphan.exists() or "def unused_helper" not in main_py.read_text(encoding="utf-8"):
            errors.append("`xpd check --fix` applied unsafe fixes without `--unsafe-fixes`")

        unsafe_res = run_cmd(
            [binary, "check", str(ws_dir), "--fix", "--unsafe-fixes", "--format", "json"],
            project,
            env,
        )
        if unsafe_res.returncode not in (0, 1):
            errors.append(
                f"unsafe `--fix --unsafe-fixes` failed: "
                f"rc={unsafe_res.returncode} {unsafe_res.stderr!r}"
            )
            return
        if not orphan.exists():
            errors.append(
                "`xpd check --fix --unsafe-fixes` silently deleted `untangle/orphaned-module`"
            )
        has_tc = "TYPE_CHECKING" in cycle_a.read_text(
            encoding="utf-8"
        ) or "TYPE_CHECKING" in cycle_b.read_text(encoding="utf-8")
        if not has_tc:
            errors.append("`xpd check --fix --unsafe-fixes` did not break `untangle/import-cycle`")
        if "def unused_helper" not in main_py.read_text(encoding="utf-8"):
            errors.append(
                "`xpd check --fix --unsafe-fixes` silently deleted `untangle/unreferenced`"
            )
        remaining = json.loads(unsafe_res.stdout).get("issues", [])
        remaining_rules = {item.get("rule") for item in remaining}
        if not remaining_rules.issubset({"orphaned-module", "unreferenced"}):
            errors.append(f"workspace `--fix --unsafe-fixes` left unexpected issues: {remaining}")
        plan_res = run_cmd(
            [binary, "check", str(ws_dir), "--plan", "--rule", "untangle", "--format", "json"],
            project,
            env,
        )
        if plan_res.returncode != 0:
            errors.append(f"untangle `--plan` failed: rc={plan_res.returncode} {plan_res.stderr!r}")
            return
        ws_plans = json.loads(plan_res.stdout).get("plans", [])
        plan_rules = {pl.get("rule") for pl in ws_plans}
        if not {"untangle/orphaned-module", "untangle/unreferenced"}.issubset(plan_rules):
            errors.append(f"untangle `--plan` missing opt-in deletion plans: {plan_rules}")
            return
        payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": pl["plan_id"],
                        "file_sha256": pl["file_sha256"],
                        "params": {"confirm_delete": True},
                    }
                    for pl in ws_plans
                    if pl["rule"] in ("untangle/orphaned-module", "untangle/unreferenced")
                ]
            }
        )
        apply_res = run_cmd(
            [
                binary,
                "check",
                str(ws_dir),
                "--apply-plan",
                "-",
                "--rule",
                "untangle",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=payload,
        )
        if apply_res.returncode != 0:
            errors.append(
                f"untangle `--apply-plan` failed: rc={apply_res.returncode} {apply_res.stderr!r}"
            )
            return
        if orphan.exists():
            errors.append("`untangle/orphaned-module` opt-in `--apply-plan` did not delete file")
        if "def unused_helper" in main_py.read_text(encoding="utf-8"):
            errors.append("`untangle/unreferenced` opt-in `--apply-plan` did not delete function")


NESTED_DEFAULT_SOURCE = """import numpy as np


def column_sum(terms):
    return np.sum(np.stack(terms, axis=0), axis=0)


def stacked(terms):
    return np.stack(terms, axis=0)


print(column_sum([[1.0], [2.0]]), stacked([[1.0], [2.0]]))
"""


def check_default_argument_nested_call(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """`axis=0` is the default of `np.stack` but not of `np.sum`, so the fix must not touch `np.sum`."""
    with tempfile.TemporaryDirectory(prefix="xpd-default-arg-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "defaultdemo"\nversion = "0.1.0"\ndependencies = ["numpy"]\n',
            encoding="utf-8",
        )
        target = project / "nested.py"
        target.write_text(NESTED_DEFAULT_SOURCE, encoding="utf-8")
        for _ in range(2):
            res = run_cmd(
                [binary, "check", ".", "--fix", "--unsafe-fixes", "--format", "json"], project, env
            )
            if res.returncode not in (0, 1):
                errors.append(f"nested default-argument `--fix` failed: rc={res.returncode}")
                return
        text = target.read_text(encoding="utf-8")
        if "np.sum(np.stack(terms, axis=0), axis=0)" not in text:
            errors.append(f"`untangle/default-argument` rewrote a nested call wrongly: {text!r}")
        if "return np.stack(terms)\n" not in text:
            errors.append(f"`untangle/default-argument` missed `np.stack(terms, axis=0)`: {text!r}")


def check_plan_mode(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-plan-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "plandemo"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        plan_file = project / "merge.py"
        plan_file.write_text(
            "import pandas as pd\n\n"
            "def join_frames(a: pd.DataFrame, b: pd.DataFrame) -> pd.DataFrame:\n"
            "    return pd.merge(a, b, on='k')\n",
            encoding="utf-8",
        )
        plan_res = run_cmd(
            [binary, "check", str(plan_file), "--plan", "--format", "json"], project, env
        )
        if plan_res.returncode != 0:
            errors.append(
                f"`xpd check --plan` failed: rc={plan_res.returncode} {plan_res.stderr!r}"
            )
            return
        plans = json.loads(plan_res.stdout).get("plans", [])
        if not plans:
            errors.append("`xpd check --plan` returned zero plans on `pd.merge` fixture")
            return
        first = plans[0]
        payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": first["plan_id"],
                        "file_sha256": first["file_sha256"],
                        "params": first["candidates"][0],
                    }
                ]
            }
        )
        apply_res = run_cmd(
            [binary, "check", str(plan_file), "--apply-plan", "-", "--format", "json"],
            project,
            env,
            stdin=payload,
        )
        if apply_res.returncode != 0:
            errors.append(
                f"`xpd check --apply-plan -` failed: rc={apply_res.returncode} {apply_res.stderr!r}"
            )
            return
        applied = json.loads(apply_res.stdout)
        rewritten = plan_file.read_text(encoding="utf-8")
        if applied.get("applied", 0) < 1 or "validate=" not in rewritten:
            errors.append(f"`xpd check --apply-plan -` did not rewrite `pd.merge`: {applied}")


DUPLICATE_TOTAL = '''"""Totals for {noun}s."""


def {noun}_total({items}, {tax}_rate, discount, currency):
    """Sum the amounts, take off the discount and add {tax}."""
    subtotal = 0.0
    for entry in {items}:
        if entry["quantity"] <= 0:
            raise ValueError(f"bad quantity in {{entry['name']}}")
        subtotal += entry["price"] * entry["quantity"]
    subtotal -= min(discount, subtotal)
    {tax} = subtotal * {tax}_rate
    total = round(subtotal + {tax}, 2)
    return {{"currency": currency, "total": total, "{tax}": round({tax}, 2)}}
'''


def check_plan_for_every_finding(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """A plan-only finding, cross-module ones included, is one `xpd plan` away from an answer."""
    with tempfile.TemporaryDirectory(prefix="xpd-plan-every-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "pkg"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        pkg = project / "src" / "pkg"
        pkg.mkdir(parents=True)
        (pkg / "__init__.py").write_text("", encoding="utf-8")
        for module, noun, items, tax in (
            ("a", "invoice", "lines", "tax"),
            ("b", "order", "items", "vat"),
        ):
            (pkg / f"{module}.py").write_text(
                DUPLICATE_TOTAL.format(noun=noun, items=items, tax=tax), encoding="utf-8"
            )
        (pkg / "__main__.py").write_text(
            "from pkg.a import invoice_total\nfrom pkg.b import order_total\n\n"
            'print(invoice_total([], 0.2, 0.0, "EUR"), order_total([], 0.2, 0.0, "EUR"))\n',
            encoding="utf-8",
        )
        for args in (["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", "x"]):
            run_cmd(
                ["git", "-c", "user.name=g", "-c", "user.email=g@example.invalid", *args],
                project,
                env,
            )
        check = run_cmd([binary, "check", ".", "--format", "json"], project, env)
        issues = json.loads(check.stdout).get("issues", [])
        plan_only = {
            (f"{i['package']}/{i['rule']}", i["file"].removeprefix("./"), i["line"])
            for i in issues
            if i.get("fix") is None and i.get("fix_plan")
        }
        if ("untangle/duplicate-definition", "src/pkg/a.py", 4) not in plan_only:
            errors.append(
                f"plan fixture: no plan-only duplicate-definition finding: {sorted(plan_only)}"
            )
            return
        plan = run_cmd([binary, "plan", ".", "--format", "json"], project, env)
        planned = {
            (p["rule"], p["file"].removeprefix("./"), p["line"])
            for p in json.loads(plan.stdout or "{}").get("plans", [])
        }
        missing = sorted(plan_only - planned)
        if missing:
            errors.append(f"`xpd plan` emitted no plan for plan-only findings: {missing}")
        audit = run_cmd([binary, "check", ".", "--strict-clean", "--format", "json"], project, env)
        step = (json.loads(audit.stdout or "{}").get("next") or {}).get("command", "")
        if not step.startswith("uvx xpd@latest plan "):
            errors.append(
                f"strict-clean next.command is {step!r} though only plan-only findings block;"
                " it should be `uvx xpd@latest plan`"
            )


def check_zero_dead_zone(binary: str, env: dict[str, str], errors: list[str]) -> None:
    res = run_cmd([binary, "check", "samples", "--unsafe-fixes", "--format", "json"], ROOT, env)
    if res.returncode not in (0, 1):
        errors.append(f"`xpd check samples` failed: rc={res.returncode} {res.stderr!r}")
        return
    data = json.loads(res.stdout)
    dead = [
        f"{item['package']}/{item['rule']}@{item['file']}:{item['line']}"
        for item in data.get("issues", [])
        if item.get("fix") is None and item.get("fix_plan") is None
    ]
    if dead:
        errors.append(f"dead-zone findings in samples ({len(dead)}): {dead[:5]}")
    opt_planned = [
        item
        for item in data.get("issues", [])
        if item["package"] == "optimize" and item.get("fix") is None and item.get("fix_plan")
    ]
    if opt_planned:
        plan_res = run_cmd(
            [binary, "check", "samples", "--plan", "--rule", "optimize", "--format", "json"],
            ROOT,
            env,
        )
        if plan_res.returncode != 0:
            errors.append(
                f"`xpd check samples --plan --rule optimize` failed: rc={plan_res.returncode}"
            )
            return
        emitted = json.loads(plan_res.stdout).get("total_plans", 0)
        if emitted < len(opt_planned):
            errors.append(
                f"`--plan --rule optimize` emitted {emitted} plans, expected >= {len(opt_planned)}"
            )


def check_config_ref_preservation(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-config-ref-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "dagdemo"\nversion = "0.1.0"\n'
            '[tool.dagster]\nmodule_name = "pkg.definitions"\n',
            encoding="utf-8",
        )
        (project / "workspace.yaml").write_text(
            "load_from:\n  - python_module: pkg.definitions\n",
            encoding="utf-8",
        )
        (project / "pipelines.yml").write_text(
            "loaders:\n  - pkg.loaders:load_backfill\n",
            encoding="utf-8",
        )
        pkg = project / "pkg"
        pkg.mkdir()
        (pkg / "__init__.py").write_text("", encoding="utf-8")
        (pkg / "definitions.py").write_text(
            "\n".join(f"X{i} = {i}" for i in range(15))
            + "\ndef defs():\n    return 'pkg.loaders:load_backfill'\n",
            encoding="utf-8",
        )
        (pkg / "loaders.py").write_text(
            "def load_backfill():\n    return 1\n\ndef dead_fn():\n    return 2\n",
            encoding="utf-8",
        )
        (pkg / "orphan.py").write_text(
            "\n".join(f"Y{i} = {i}" for i in range(15)) + "\n",
            encoding="utf-8",
        )
        res = run_cmd(
            [binary, "check", str(project), "--fix", "--unsafe-fixes", "--format", "json"],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(f"config-ref `--fix --unsafe-fixes` failed: rc={res.returncode}")
            return
        if not (pkg / "definitions.py").exists() or not (pkg / "orphan.py").exists():
            errors.append("config-ref `--fix --unsafe-fixes` deleted a Python module")
        loaders_text = (pkg / "loaders.py").read_text(encoding="utf-8")
        if "def load_backfill" not in loaders_text or "def dead_fn" not in loaders_text:
            errors.append("config-ref `--fix --unsafe-fixes` deleted a Python function")
        issues = json.loads(res.stdout).get("issues", [])
        if any(
            i["rule"] == "orphaned-module" and pathlib.Path(i["file"]).name == "definitions.py"
            for i in issues
        ):
            errors.append("false positive orphaned-module on Dagster-referenced definitions.py")
        if any(
            i["rule"] == "unreferenced" and "load_backfill" in i.get("message", "") for i in issues
        ):
            errors.append("false positive unreferenced on YAML-referenced load_backfill")
        ruff_bin = shutil.which("ruff")
        if ruff_bin:
            ruff_res = run_cmd(
                [ruff_bin, "check", "--select", "F821,E999", "--output-format", "json", str(pkg)],
                project,
                env,
            )
            ruff_issues = (
                json.loads(ruff_res.stdout) if ruff_res.stdout.strip().startswith("[") else []
            )
            if ruff_issues:
                errors.append(f"config-ref autofix introduced Ruff F821/E999 errors: {ruff_issues}")


def check_source_derived_name_matching(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Long source words match only whole words or consecutive word runs, and allowed-names exempts."""
    with tempfile.TemporaryDirectory(prefix="xpd-source-name-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "papers" / "storti2021nonparametric").mkdir(parents=True)
        (project / "papers" / "storti2021nonparametric" / "paper.py").write_text(
            "", encoding="utf-8"
        )
        (project / "pyproject.toml").write_text(
            '[project]\nname = "demo"\nversion = "0.1.0"\n\n'
            "[tool.xpd.references]\n"
            'name-paths = ["src"]\n'
            'surname-directory = "papers"\n'
            'banned-words = ["robustperiod", "webel", "white"]\n'
            'allowed-names = ["white", "storti_allowed"]\n',
            encoding="utf-8",
        )
        src_dir = project / "src" / "demo"
        src_dir.mkdir(parents=True)
        (src_dir / "clearing.py").write_text(
            "def price_distortion(stochastic, deterministic):\n"
            "    return stochastic - deterministic\n\n\n"
            "def storti_weights(n):\n"
            "    return [1.0 / n] * n\n\n\n"
            "def storti_allowed(n):\n"
            "    return [1.0 / n] * n\n\n\n"
            "class RobustPeriodOptions:\n"
            "    pass\n\n\n"
            "def webelfit(x):\n"
            "    return x\n\n\n"
            "def white_noise(x):\n"
            "    return x\n",
            encoding="utf-8",
        )
        res = run_cmd(
            [binary, "check", "src", "--rule", "python/source-derived-name", "--format", "json"],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(
                f"source-derived-name check failed: rc={res.returncode} stderr={res.stderr!r}"
            )
            return
        issues = json.loads(res.stdout).get("issues", [])
        flagged = sorted(item.get("message", "") for item in issues)
        expected_present = ("`storti_weights`", "`RobustPeriodOptions`")
        expected_absent = (
            "`price_distortion`",
            "`webelfit`",
            "`white_noise`",
            "`storti_allowed`",
        )
        errors.extend(
            f"source-derived-name missed {token}: {flagged}"
            for token in expected_present
            if not any(token in msg for msg in flagged)
        )
        errors.extend(
            f"source-derived-name falsely flagged {token}: {flagged}"
            for token in expected_absent
            if any(token in msg for msg in flagged)
        )


def check_untangle_file_mode(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """File-local untangle rules (`default-argument`, `duplicate-definition`) run on explicit files."""
    with tempfile.TemporaryDirectory(prefix="xpd-untangle-file-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "demo"\nversion = "0.1.0"\ndependencies = ["numpy"]\n',
            encoding="utf-8",
        )
        src_dir = project / "src" / "demo"
        src_dir.mkdir(parents=True)
        defaults_py = src_dir / "defaults.py"
        defaults_py.write_text(
            "import numpy as np\n\n\n"
            "def rank(values: np.ndarray, level: float) -> int:\n"
            '    return np.searchsorted(np.sort(values), level, side="left").item()\n',
            encoding="utf-8",
        )
        res = run_cmd(
            [binary, "check", "src/demo/defaults.py", "--format", "json"],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(
                f"untangle file mode check failed: rc={res.returncode} stderr={res.stderr!r}"
            )
            return
        issues = json.loads(res.stdout).get("issues", [])
        rules = {(item.get("package"), item.get("rule")) for item in issues}
        if ("untangle", "default-argument") not in rules:
            errors.append(f"file mode missed `untangle/default-argument`: {issues}")
        if ("untangle", "unreferenced") in rules:
            errors.append(f"file mode unexpectedly reported `untangle/unreferenced`: {issues}")

        fix_res = run_cmd(
            [binary, "check", "src/demo/defaults.py", "--fix", "--format", "json"],
            project,
            env,
        )
        if fix_res.returncode != 0 or 'side="left"' in defaults_py.read_text(encoding="utf-8"):
            errors.append(
                f"file mode `--fix` did not fix `untangle/default-argument`: "
                f"rc={fix_res.returncode} text={defaults_py.read_text(encoding='utf-8')!r}"
            )

        dups_py = src_dir / "dups.py"
        dups_py.write_text(
            DUPLICATE_TOTAL.format(noun="invoice", items="lines", tax="tax")
            + "\n"
            + DUPLICATE_TOTAL.format(noun="order", items="items", tax="vat"),
            encoding="utf-8",
        )
        dup_res = run_cmd(
            [binary, "check", "src/demo/dups.py", "--format", "json"],
            project,
            env,
        )
        dup_issues = json.loads(dup_res.stdout or "{}").get("issues", [])
        dup_rules = {(item.get("package"), item.get("rule")) for item in dup_issues}
        if ("untangle", "duplicate-definition") not in dup_rules:
            errors.append(
                f"file mode missed single-file `untangle/duplicate-definition`: {dup_issues}"
            )
        if ("untangle", "unreferenced") in dup_rules:
            errors.append(
                f"file mode unexpectedly reported `untangle/unreferenced` on dups: {dup_issues}"
            )
        plan_res = run_cmd(
            [binary, "plan", "src/demo/dups.py", "--format", "json"],
            project,
            env,
        )
        plan_rules = {p.get("rule") for p in json.loads(plan_res.stdout or "{}").get("plans", [])}
        if "untangle/duplicate-definition" not in plan_rules:
            errors.append(
                f"file mode `xpd plan` missed `untangle/duplicate-definition`: {plan_rules}"
            )


def check_workbench_regression_guards(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Polars `.dt.date()` and DSPy `Module.__call__ -> self.forward()` must not be rewritten."""
    with tempfile.TemporaryDirectory(prefix="xpd-workbench-guards-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "guarddemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        polars_py = project / "dates.py"
        polars_py.write_text(
            "import pandas as pd\n"
            "import polars as pl\n\n\n"
            "def is_date_polars(col: pl.Series) -> bool:\n"
            "    return col.dt.date().is_in([])\n\n\n"
            "def pandas_days(df: pd.DataFrame):\n"
            '    return df["time"].dt.date\n',
            encoding="utf-8",
        )
        res = run_cmd(
            [
                binary,
                "check",
                str(polars_py),
                "--rule",
                "pandas/object-dates",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(f"`pandas/object-dates` failed: rc={res.returncode}")
            return
        text = polars_py.read_text(encoding="utf-8")
        if "col.dt.date().is_in([])" not in text:
            errors.append(f"`pandas/object-dates` corrupted Polars `.dt.date()`: {text!r}")
        if 'df["time"].dt.normalize()' not in text:
            errors.append(f"`pandas/object-dates` missed pandas `.dt.date`: {text!r}")

        dspy_py = project / "mod.py"
        dspy_py.write_text(
            "import dspy\n\n\n"
            "class BaseModule:\n"
            "    def __call__(self, *args, **kwargs):\n"
            "        return self.forward(*args, **kwargs)\n\n"
            "    def run(self, q):\n"
            "        return self.respond.forward(question=q)\n",
            encoding="utf-8",
        )
        dspy_res = run_cmd(
            [
                binary,
                "check",
                str(dspy_py),
                "--rule",
                "dspy/direct-forward-call",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if dspy_res.returncode not in (0, 1):
            errors.append(f"`dspy/direct-forward-call` failed: rc={dspy_res.returncode}")
            return
        dspy_text = dspy_py.read_text(encoding="utf-8")
        if "return self.forward(*args, **kwargs)" not in dspy_text:
            errors.append(
                f"`dspy/direct-forward-call` broke `__call__` with infinite recursion: {dspy_text!r}"
            )
        if "return self.respond(question=q)" not in dspy_text:
            errors.append(
                f"`dspy/direct-forward-call` missed `self.respond.forward(...)`: {dspy_text!r}"
            )


FORMULAS_SOURCE = """import numpy as np
from numpy.typing import ArrayLike


def plant_profit(price: ArrayLike, support: ArrayLike, cost: ArrayLike, output: ArrayLike) -> np.ndarray:
    p = np.asarray(price, dtype=np.float64)
    s = np.asarray(support, dtype=np.float64)
    c = np.asarray(cost, dtype=np.float64)
    q = np.asarray(output, dtype=np.float64)
    return (p + s - c) * q


def cournot_residual(price: ArrayLike, output: ArrayLike, obligation: ArrayLike, slope: ArrayLike, cost: ArrayLike) -> np.ndarray:
    p = np.asarray(price, dtype=np.float64)
    q = np.asarray(output, dtype=np.float64)
    r = np.asarray(obligation, dtype=np.float64)
    k = np.asarray(slope, dtype=np.float64)
    c = np.asarray(cost, dtype=np.float64)
    return p + (q - r) * k - c


def reserve_revenue(prob: ArrayLike, price: ArrayLike, accept: ArrayLike, volume: ArrayLike) -> float:
    total = np.einsum("i,lt,ilt,lit->", np.asarray(prob, dtype=np.float64), np.asarray(price, dtype=np.float64), np.asarray(accept, dtype=np.float64), np.asarray(volume, dtype=np.float64))
    return np.asarray(total, dtype=np.float64).item()


def energy_revenue(prob_i: ArrayLike, prob_j: ArrayLike, price: ArrayLike, trade: ArrayLike) -> float:
    total = np.einsum("i,j,jh,ijh->", np.asarray(prob_i, dtype=np.float64), np.asarray(prob_j, dtype=np.float64), np.asarray(price, dtype=np.float64), np.asarray(trade, dtype=np.float64))
    return np.asarray(total, dtype=np.float64).item()
"""


def check_duplicate_definition_e_and_f(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Coercion boilerplate/einsum literals are not clones, and allowed-duplicates exempts non-exact pairs."""
    with tempfile.TemporaryDirectory(prefix="xpd-dup-ef-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "dupdemo"\nversion = "0.1.0"\n\n'
            "[tool.xpd.untangle]\n"
            "allowed-duplicates = [\n"
            '  { names = ["supplier_cost", "consumer_cost"], reason = "Eqs. 10a and 10b, mirrored signs" },\n'
            '  { names = ["exact_a", "exact_b"], reason = "exact duplicate must still fail" },\n'
            "]\n",
            encoding="utf-8",
        )
        src_dir = project / "src" / "demo"
        src_dir.mkdir(parents=True)
        (src_dir / "formulas.py").write_text(FORMULAS_SOURCE, encoding="utf-8")
        mirror_a = DUPLICATE_TOTAL.format(noun="supplier", items="lines", tax="tax").replace(
            "def supplier_total", "def supplier_cost"
        )
        mirror_b = (
            DUPLICATE_TOTAL.format(noun="consumer", items="items", tax="vat")
            .replace("def consumer_total", "def consumer_cost")
            .replace("subtotal + vat", "subtotal - vat")
            .replace("subtotal -= min(discount, subtotal)", "subtotal += min(discount, subtotal)")
        )
        exact_body = (
            "def {name}(values: list[float], cap: float, floor: float) -> dict[str, float]:\n"
            "    total = 0.0\n"
            "    peak = 0.0\n"
            "    count = 0\n"
            "    for value in values:\n"
            "        if value <= floor:\n"
            "            continue\n"
            "        bounded = value if value < cap else cap\n"
            "        scaled = bounded * 1.5 - floor\n"
            "        if scaled > peak:\n"
            "            peak = scaled\n"
            "        total += scaled\n"
            "        count += 1\n"
            "    mean = 0.0 if count == 0 else round(total / count, 4)\n"
            '    return {{"mean": mean, "peak": round(peak, 4), "count": float(count)}}\n'
        )
        exact_a = exact_body.format(name="exact_a")
        exact_b = exact_body.format(name="exact_b")
        (src_dir / "mirrors.py").write_text(
            mirror_a + "\n" + mirror_b + "\n" + exact_a + "\n" + exact_b,
            encoding="utf-8",
        )
        res = run_cmd(
            [
                binary,
                "check",
                "src/demo/formulas.py",
                "src/demo/mirrors.py",
                "--rule",
                "untangle/duplicate-definition",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(
                f"duplicate-definition E/F check failed: rc={res.returncode} stderr={res.stderr!r}"
            )
            return
        issues = json.loads(res.stdout).get("issues", [])
        messages = [item.get("message", "") for item in issues]
        errors.extend(
            f"duplicate-definition falsely flagged {forbidden}: {messages}"
            for forbidden in ("`plant_profit`", "`reserve_revenue`", "`supplier_cost`")
            if any(forbidden in msg for msg in messages)
        )
        if not any("`exact_a`" in msg and "`exact_b`" in msg for msg in messages):
            errors.append(
                f"duplicate-definition failed to flag 100% exact duplicate in allowed-duplicates: {messages}"
            )


RESULTS_REPRO_SOURCE = """\
from typing import NamedTuple

import numpy as np


class Clearing(NamedTuple):
    dispatch: np.ndarray
    demand: np.ndarray
    price: np.ndarray
    rt_price: np.ndarray
    supply_cost: float
    deficit: float
    uplift: np.ndarray
    success: bool


class Dispatch(NamedTuple):
    output: np.ndarray
    flow: np.ndarray
    price: np.ndarray
    energy_price: float
    congestion_price: np.ndarray
    shadow_price: np.ndarray
    cost: float
    success: bool


def failed_clearing(n_scen: int, n_gen: int, n_bus: int) -> Clearing:
    return Clearing(
        dispatch=np.zeros(n_gen),
        demand=np.zeros(n_bus),
        price=np.full(n_bus, np.nan),
        rt_price=np.full((n_scen, n_bus), np.nan),
        supply_cost=float("nan"),
        deficit=float("nan"),
        uplift=np.full(n_gen, np.nan),
        success=False,
    )


def failed_dispatch(n_unit: int, n_line: int, n_bus: int) -> Dispatch:
    return Dispatch(
        output=np.zeros(n_unit),
        flow=np.zeros(n_line),
        price=np.full(n_bus, np.nan),
        energy_price=float("nan"),
        congestion_price=np.full(n_bus, np.nan),
        shadow_price=np.full(n_line, np.nan),
        cost=float("nan"),
        success=False,
    )
"""

LAW_REPRO_SOURCE = """\
import math
from typing import Any


class LogNormal:
    def __init__(self, shape: float) -> None:
        self.shape = shape

    def standard_logcdf(self, z: Any, eng: Any) -> Any:
        s, zero, ninf = eng.constant(self.shape), eng.constant(0.0), eng.constant(-math.inf)
        return eng.piecewise(
            z <= zero,
            z,
            low=lambda zp: zp * 0 + ninf,
            high=lambda zp: eng.log_normal_cdf(eng.log(zp) / s),
        )

    def standard_sf(self, z: Any, eng: Any) -> Any:
        s, zero, one = eng.constant(self.shape), eng.constant(0.0), eng.constant(1.0)
        return eng.piecewise(
            z <= zero,
            z,
            low=lambda zp: zp * 0 + one,
            high=lambda zp: eng.normal_cdf(-eng.log(zp) / s),
        )
"""


def check_duplicate_definition_g_and_h(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Distinct keyword constructors (G) and piecewise math methods with different callees/constants (H) are not clones."""
    with tempfile.TemporaryDirectory(prefix="xpd-dup-gh-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "dupgh"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        src_dir = project / "src" / "demo"
        src_dir.mkdir(parents=True)
        (src_dir / "results.py").write_text(RESULTS_REPRO_SOURCE, encoding="utf-8")
        (src_dir / "law.py").write_text(LAW_REPRO_SOURCE, encoding="utf-8")
        res = run_cmd(
            [
                binary,
                "check",
                "src/demo/results.py",
                "src/demo/law.py",
                "--rule",
                "untangle/duplicate-definition",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(
                f"duplicate-definition G/H check failed: rc={res.returncode} stderr={res.stderr!r}"
            )
            return
        issues = json.loads(res.stdout).get("issues", [])
        if issues:
            messages = [item.get("message", "") for item in issues]
            errors.append(
                f"duplicate-definition G/H falsely flagged distinct functions: {messages}"
            )


def check_duplicate_definition_qualified_allowed(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Qualified allowed-duplicates selectors (Class.method, module:func, path::func) scope precisely."""
    with tempfile.TemporaryDirectory(prefix="xpd-dup-qual-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "dupqual"\nversion = "0.1.0"\n\n'
            "[tool.xpd.untangle]\n"
            "allowed-duplicates = [\n"
            '  { names = ["AllowedClass.compute_low", "AllowedClass.compute_high"], reason = "AllowedClass mirror" },\n'
            '  { names = ["src/demo/qualified.py::path_left", "src/demo/qualified.py::path_right"], reason = "path-qualified mirror" },\n'
            '  { names = ["demo.qualified:mod_left", "demo.qualified:mod_right"], reason = "module-qualified mirror" },\n'
            '  { names = ["ExactClass.same_a", "ExactClass.same_b"], reason = "exact duplicate must still fail" },\n'
            "]\n",
            encoding="utf-8",
        )
        src_dir = project / "src" / "demo"
        src_dir.mkdir(parents=True)
        body_a = (
            "def {name}(self, items, rate, discount, currency):\n"
            "    subtotal = 0.0\n"
            "    for entry in items:\n"
            '        if entry["quantity"] <= 0:\n'
            "            raise ValueError(f\"bad quantity in {{entry['name']}}\")\n"
            '        subtotal += entry["price"] * entry["quantity"]\n'
            "    subtotal -= min(discount, subtotal)\n"
            "    tax = subtotal * rate\n"
            "    total = round(subtotal + tax, 2)\n"
            '    return {{"currency": currency, "total": total, "tax": round(tax, 2)}}\n'
        )
        body_b = body_a.replace("subtotal + tax", "subtotal - tax").replace(
            "subtotal -= min(discount, subtotal)", "subtotal += min(discount, subtotal)"
        )
        exact_method = (
            "    def {name}(self, values, cap, floor):\n"
            "        total = 0.0\n"
            "        peak = 0.0\n"
            "        count = 0\n"
            "        for value in values:\n"
            "            if value <= floor:\n"
            "                continue\n"
            "            bounded = value if value < cap else cap\n"
            "            scaled = bounded * 1.5 - floor\n"
            "            if scaled > peak:\n"
            "                peak = scaled\n"
            "            total += scaled\n"
            "            count += 1\n"
            "        mean = 0.0 if count == 0 else round(total / count, 4)\n"
            '        return {{"mean": mean, "peak": round(peak, 4), "count": float(count)}}\n'
        )
        other_a = (
            "def {name}(self, buckets, factor, limit, floor):\n"
            "    total = 0.0\n"
            "    peak = 0.0\n"
            "    clipped = 0\n"
            "    kept = 0\n"
            "    for bucket in buckets:\n"
            "        if bucket <= floor:\n"
            "            continue\n"
            "        part = (bucket - floor) * factor\n"
            "        if part > limit:\n"
            "            part = limit\n"
            "            clipped += 1\n"
            "        if part > peak:\n"
            "            peak = part\n"
            "        total += part\n"
            "        kept += 1\n"
            "    avg = 0.0 if kept == 0 else round(total / kept, 2)\n"
            '    return {{"total": round(total, 2), "avg": avg, "peak": round(peak, 2), "clipped": clipped}}\n'
        )
        other_b = other_a.replace("total += part", "total -= part")
        fn_a = (
            "def {name}(xs, scale, offset, cap, bonus):\n"
            "    acc = 0.0\n"
            "    best = 0.0\n"
            "    seen = 0\n"
            "    capped = 0\n"
            "    for idx, val in enumerate(xs):\n"
            "        if val < offset:\n"
            "            continue\n"
            "        step = (val - offset) * scale + idx + bonus\n"
            "        if step > cap:\n"
            "            step = cap\n"
            "            capped += 1\n"
            "        if step > best:\n"
            "            best = step\n"
            "        acc += step\n"
            "        seen += 1\n"
            "    mean = 0.0 if seen == 0 else round(acc / seen, 3)\n"
            "    return round(acc + best + mean + capped, 3)\n"
        )
        fn_b = fn_a.replace("acc += step", "acc -= step")
        mod_a = (
            "def {name}(rows, weight, bias, floor, ceiling):\n"
            "    out = []\n"
            "    running = 1.0\n"
            "    peak = 0.0\n"
            "    dropped = 0\n"
            "    for row in rows:\n"
            "        if row <= floor:\n"
            "            dropped += 1\n"
            "            continue\n"
            "        term = (row - floor) * weight + bias\n"
            "        if term > ceiling:\n"
            "            term = ceiling\n"
            "        if term > peak:\n"
            "            peak = term\n"
            "        running = running + term\n"
            "        out.append(round(running, 2))\n"
            "    return tuple(out), round(peak, 2), dropped\n"
        )
        mod_b = mod_a.replace("running = running + term", "running = running - term")

        def indent(text: str) -> str:
            return "\n".join(f"    {line}" if line else "" for line in text.splitlines()) + "\n"

        source = (
            "class AllowedClass:\n"
            + indent(body_a.format(name="compute_low"))
            + "\n"
            + indent(body_b.format(name="compute_high"))
            + "\n\nclass OtherClass:\n"
            + indent(other_a.format(name="compute_low"))
            + "\n"
            + indent(other_b.format(name="compute_high"))
            + "\n\nclass ExactClass:\n"
            + exact_method.format(name="same_a")
            + "\n"
            + exact_method.format(name="same_b")
            + "\n\n"
            + fn_a.format(name="path_left")
            + "\n"
            + fn_b.format(name="path_right")
            + "\n"
            + mod_a.format(name="mod_left")
            + "\n"
            + mod_b.format(name="mod_right")
        )
        (src_dir / "qualified.py").write_text(source, encoding="utf-8")
        res = run_cmd(
            [
                binary,
                "check",
                "src/demo/qualified.py",
                "--rule",
                "untangle/duplicate-definition",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if res.returncode not in (0, 1):
            errors.append(
                f"duplicate-definition I check failed: rc={res.returncode} stderr={res.stderr!r}"
            )
            return
        issues = json.loads(res.stdout).get("issues", [])
        messages = [item.get("message", "") for item in issues]
        other_line = source.splitlines().index("class OtherClass:") + 1
        allowed_issues = [
            item
            for item in issues
            if "`compute_low`" in item.get("message", "") and item.get("line", 0) < other_line
        ]
        other_issues = [
            item
            for item in issues
            if "`compute_low`" in item.get("message", "") and item.get("line", 0) > other_line
        ]
        if allowed_issues:
            errors.append(
                f"qualified allowed-duplicates failed to exempt AllowedClass: {allowed_issues}"
            )
        if not other_issues:
            errors.append(
                f"qualified allowed-duplicates over-exempted OtherClass sibling methods: {messages}"
            )
        errors.extend(
            f"qualified allowed-duplicates failed to exempt {forbidden}: {messages}"
            for forbidden in ("`path_left`", "`mod_left`")
            if any(forbidden in msg for msg in messages)
        )
        if not any("`same_a`" in msg and "`same_b`" in msg for msg in messages):
            errors.append(
                f"qualified allowed-duplicates hid 100% exact duplicate ExactClass.same_a/same_b: {messages}"
            )


def _run_python_expr(project: pathlib.Path, expr: str) -> subprocess.CompletedProcess:
    py_env = {**os.environ, "PYTHONPATH": str(project), "PYTHONDONTWRITEBYTECODE": "1"}
    return run_cmd([sys.executable, "-c", expr], project, py_env)


def row_single_use_wrapper_proven_redirect_and_consent(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Proven single-use wrapper redirects its sole call, preserves its definition, and requires consent to delete."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-wrapper-pos-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "wrapperpos"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        billing = project / "billing.py"
        billing.write_text(
            "__all__ = ['checkout']\n\n\n"
            "def price(amount: float, currency: str = 'EUR') -> tuple[float, str]:\n"
            "    return (round(amount * 1.1, 2), currency)\n\n\n"
            "def quote(amount: float) -> tuple[float, str]:\n"
            "    return price(amount, currency='USD')\n\n\n"
            "def checkout(amount: float) -> tuple[float, str]:\n"
            "    total, unit = quote(amount)\n"
            "    return (total, unit)\n",
            encoding="utf-8",
        )
        before_py = _run_python_expr(
            project, "import billing; assert billing.checkout(100.0) == (110.0, 'USD')"
        )
        if before_py.returncode != 0:
            errors.append(f"wrapper_pos: baseline python failed: {before_py.stderr!r}")
            return

        check_res = run_cmd(
            [binary, "check", ".", "--rule", "untangle/single-use-wrapper", "--format", "json"],
            project,
            env,
        )
        issues = json.loads(check_res.stdout or "{}").get("issues", [])
        if len(issues) != 1:
            errors.append(f"wrapper_pos: expected 1 single-use-wrapper issue, got {issues}")
            return
        if issues[0].get("fix") != "unsafe" or issues[0].get("fix_plan") is not None:
            errors.append(
                f"wrapper_pos: proven single-use-wrapper must emit fix='unsafe' and fix_plan=None: {issues[0]}"
            )

        fix_one = run_cmd(
            [binary, "check", ".", "--fix", "--unsafe-fixes", "--format", "json"], project, env
        )
        if fix_one.returncode not in (0, 1):
            errors.append(f"wrapper_pos: pass 1 fix failed: {fix_one.stderr!r}")
            return
        after_one_text = billing.read_text(encoding="utf-8")
        if (
            "total, unit = price(amount, currency='USD')"
            not in after_one_text.split("def checkout", 1)[-1]
        ):
            errors.append(
                f"wrapper_pos: sole call not redirected to price(...): {after_one_text!r}"
            )
        if "def quote(" not in after_one_text:
            errors.append("wrapper_pos: wrapper definition was deleted without explicit consent")

        after_one_issues = json.loads(fix_one.stdout or "{}").get("issues", [])
        if any(i.get("rule") == "single-use-wrapper" for i in after_one_issues):
            errors.append(
                f"wrapper_pos: single-use-wrapper did not clear after redirect: {after_one_issues}"
            )
        unref = [i for i in after_one_issues if i.get("rule") == "unreferenced"]
        if (
            len(unref) != 1
            or unref[0].get("fix") is not None
            or unref[0].get("fix_plan") != "delete-unreferenced-def"
        ):
            errors.append(
                f"wrapper_pos: expected confirmed delete-unreferenced-def for preserved wrapper: {unref}"
            )

        fix_two = run_cmd(
            [binary, "check", ".", "--fix", "--unsafe-fixes", "--format", "json"], project, env
        )
        fix_two_data = json.loads(fix_two.stdout or "{}")
        if (
            fix_two_data.get("fixed", 0) != 0
            or billing.read_text(encoding="utf-8") != after_one_text
        ):
            errors.append(f"wrapper_pos: second fix pass was not idempotent: {fix_two_data}")

        after_py = _run_python_expr(
            project, "import billing; assert billing.checkout(100.0) == (110.0, 'USD')"
        )
        if after_py.returncode != 0:
            errors.append(f"wrapper_pos: post-redirect behavior regressed: {after_py.stderr!r}")

        plan_res = run_cmd(
            [binary, "check", ".", "--plan", "--rule", "untangle/unreferenced", "--format", "json"],
            project,
            env,
        )
        unref_plans = json.loads(plan_res.stdout or "{}").get("plans", [])
        if len(unref_plans) != 1:
            errors.append(
                f"wrapper_pos: expected 1 delete-unreferenced-def plan, got {unref_plans}"
            )
            return
        deny_payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": unref_plans[0]["plan_id"],
                        "file_sha256": unref_plans[0]["file_sha256"],
                        "params": {"confirm_delete": False},
                    }
                ]
            }
        )
        deny_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "untangle/unreferenced",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=deny_payload,
        )
        if deny_res.returncode == 0 or "def quote(" not in billing.read_text(encoding="utf-8"):
            errors.append("wrapper_pos: confirm_delete=False unexpectedly deleted wrapper")

        allow_payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": unref_plans[0]["plan_id"],
                        "file_sha256": unref_plans[0]["file_sha256"],
                        "params": {"confirm_delete": True},
                    }
                ]
            }
        )
        allow_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "untangle/unreferenced",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=allow_payload,
        )
        if allow_res.returncode != 0 or "def quote(" in billing.read_text(encoding="utf-8"):
            errors.append(
                f"wrapper_pos: confirm_delete=True did not remove wrapper: rc={allow_res.returncode} {allow_res.stderr!r}"
            )
        final_py = _run_python_expr(
            project, "import billing; assert billing.checkout(100.0) == (110.0, 'USD')"
        )
        if final_py.returncode != 0:
            errors.append(f"wrapper_pos: post-delete behavior regressed: {final_py.stderr!r}")


WRAPPER_NEGATIVE_ROWS: tuple[tuple[str, str, str], ...] = (
    (
        "reordered_side_effects",
        (
            "events: list[str] = []\n\n\n"
            "def first() -> int:\n"
            "    events.append('first')\n"
            "    return 1\n\n\n"
            "def second() -> int:\n"
            "    events.append('second')\n"
            "    return 2\n\n\n"
            "def target(b: int, a: int, tag: str = 'x') -> tuple[int, int, str]:\n"
            "    return (b, a, tag)\n\n\n"
            "def wrap_reordered(a: int, b: int) -> tuple[int, int, str]:\n"
            "    return target(b, a, tag='ok')\n\n\n"
            "def run() -> tuple[tuple[int, int, str], list[str]]:\n"
            "    events.clear()\n"
            "    res = wrap_reordered(first(), second())\n"
            "    return res, list(events)\n"
        ),
        "import mod; assert mod.run() == ((2, 1, 'ok'), ['first', 'second'])",
    ),
    (
        "repeated_side_effects",
        (
            "calls: list[int] = []\n\n\n"
            "def tick() -> int:\n"
            "    calls.append(1)\n"
            "    return len(calls)\n\n\n"
            "def pair(left: int, right: int) -> tuple[int, int]:\n"
            "    return (left, right)\n\n\n"
            "def wrap_repeated(x: int) -> tuple[int, int]:\n"
            "    return pair(x, x)\n\n\n"
            "def run() -> tuple[tuple[int, int], int]:\n"
            "    calls.clear()\n"
            "    return wrap_repeated(tick()), len(calls)\n"
        ),
        "import mod; assert mod.run() == ((1, 1), 1)",
    ),
    (
        "default_parameter",
        (
            "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
            "    return (amount, currency)\n\n\n"
            "def wrap_default(amount: int = 10) -> tuple[int, str]:\n"
            "    return price(amount, currency='USD')\n\n\n"
            "def run() -> tuple[int, str]:\n"
            "    return wrap_default()\n"
        ),
        "import mod; assert mod.run() == (10, 'USD')",
    ),
    (
        "non_literal_addition",
        (
            "def current_currency() -> str:\n"
            "    return 'USD'\n\n\n"
            "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
            "    return (amount, currency)\n\n\n"
            "def wrap_dynamic(amount: int) -> tuple[int, str]:\n"
            "    return price(amount, currency=current_currency())\n\n\n"
            "def run() -> tuple[int, str]:\n"
            "    return wrap_dynamic(5)\n"
        ),
        "import mod; assert mod.run() == (5, 'USD')",
    ),
    (
        "shadowed_target_at_caller",
        (
            "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
            "    return (amount, currency)\n\n\n"
            "def wrap_shadow(amount: int) -> tuple[int, str]:\n"
            "    return price(amount, currency='USD')\n\n\n"
            "def run() -> tuple[int, str]:\n"
            "    price = lambda v, currency='': (0, currency)\n"
            "    _ = price(1)\n"
            "    return wrap_shadow(5)\n"
        ),
        "import mod; assert mod.run() == (5, 'USD')",
    ),
    (
        "async_wrapper",
        (
            "import asyncio\n\n\n"
            "async def fetch(item: int, mode: str = 'slow') -> tuple[int, str]:\n"
            "    return (item, mode)\n\n\n"
            "async def wrap_async(item: int) -> tuple[int, str]:\n"
            "    return await fetch(item, mode='fast')\n\n\n"
            "def run() -> tuple[int, str]:\n"
            "    return asyncio.run(wrap_async(7))\n"
        ),
        "import mod; assert mod.run() == (7, 'fast')",
    ),
)


def row_single_use_wrapper_negative_boundaries(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Negative wrapper cases stay advisory briefs and are never auto-inlined."""
    for name, source, check_expr in WRAPPER_NEGATIVE_ROWS:
        with tempfile.TemporaryDirectory(prefix=f"xpd-wf71-wrapper-neg-{name}-") as tmp:
            project = pathlib.Path(tmp)
            (project / "pyproject.toml").write_text(
                '[project]\nname = "wrapperneg"\nversion = "0.1.0"\n', encoding="utf-8"
            )
            mod_py = project / "mod.py"
            mod_py.write_text(source, encoding="utf-8")
            res = run_cmd(
                [binary, "check", ".", "--rule", "untangle/single-use-wrapper", "--format", "json"],
                project,
                env,
            )
            issues = json.loads(res.stdout or "{}").get("issues", [])
            errors.extend(
                f"wrapper_neg[{name}]: unsafe wrapper must stay refactor-brief, got {item}"
                for item in issues
                if item.get("fix") is not None or item.get("fix_plan") != "refactor-brief"
            )
            run_cmd(
                [
                    binary,
                    "check",
                    ".",
                    "--rule",
                    "untangle/single-use-wrapper",
                    "--fix",
                    "--unsafe-fixes",
                    "--format",
                    "json",
                ],
                project,
                env,
            )
            if mod_py.read_text(encoding="utf-8") != source:
                errors.append(f"wrapper_neg[{name}]: --fix unexpectedly modified source")
            py_res = _run_python_expr(project, check_expr)
            if py_res.returncode != 0:
                errors.append(f"wrapper_neg[{name}]: runtime check failed: {py_res.stderr!r}")


def row_duplicate_distinct_globals_stays_advisory(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Identical function text referencing different module-level globals is never auto-merged."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-dup-globals-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "dupglobals"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        body = (
            "def compute_invoice(items: list[dict[str, float]], discount: float, cap: float) -> dict[str, float]:\n"
            "    subtotal = 0.0\n"
            "    peak = 0.0\n"
            "    count = 0\n"
            "    for entry in items:\n"
            "        if entry['quantity'] <= 0:\n"
            "            continue\n"
            "        line_total = entry['price'] * entry['quantity']\n"
            "        if line_total > cap:\n"
            "            line_total = cap\n"
            "        if line_total > peak:\n"
            "            peak = line_total\n"
            "        subtotal += line_total\n"
            "        count += 1\n"
            "    net = max(0.0, subtotal - discount)\n"
            "    tax = round(net * RATE, 2)\n"
            "    return {'net': round(net, 2), 'tax': tax, 'peak': round(peak, 2), 'count': float(count)}\n"
        )
        us_src = f"RATE = 0.08\n\n\n{body}"
        eu_src = f"RATE = 0.20\n\n\n{body}"
        (project / "us_tax.py").write_text(us_src, encoding="utf-8")
        (project / "eu_tax.py").write_text(eu_src, encoding="utf-8")

        expr = (
            "import us_tax, eu_tax\n"
            "rows = [{'price': 50.0, 'quantity': 2.0}]\n"
            "assert us_tax.compute_invoice(rows, 0.0, 500.0)['tax'] == 8.0\n"
            "assert eu_tax.compute_invoice(rows, 0.0, 500.0)['tax'] == 20.0\n"
        )
        if _run_python_expr(project, expr).returncode != 0:
            errors.append("dup_globals: baseline python failed")
            return

        fix_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--rule",
                "untangle/duplicate-definition",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
            project,
            env,
        )
        data = json.loads(fix_res.stdout or "{}")
        if data.get("fixed", 0) != 0:
            errors.append(f"dup_globals: duplicate-definition must stay advisory, got {data}")
        errors.extend(
            f"dup_globals: duplicate-definition must emit refactor-brief: {item}"
            for item in data.get("issues", [])
            if item.get("fix") is not None or item.get("fix_plan") != "refactor-brief"
        )
        if (project / "us_tax.py").read_text(encoding="utf-8") != us_src or (
            project / "eu_tax.py"
        ).read_text(encoding="utf-8") != eu_src:
            errors.append("dup_globals: source files were unexpectedly modified")
        if _run_python_expr(project, expr).returncode != 0:
            errors.append("dup_globals: post-check python outcomes changed")


def row_mock_return_echo_and_mutation_proof(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Narrow local mock-return echo uses caller-supplied replaceNode and fails under a real mutation."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-mock-echo-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "mockecho"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        pricing_py = project / "pricing.py"
        pricing_py.write_text(
            "def apply_discount(amount: int) -> int:\n"
            "    return int(amount * 0.8)\n\n\n"
            "def checkout_with_fee(pricer, amount: int) -> int:\n"
            "    return int(pricer(amount)) + 10\n",
            encoding="utf-8",
        )
        tests_dir = project / "tests"
        tests_dir.mkdir()
        test_py = tests_dir / "test_pricing.py"
        test_py.write_text(
            "from unittest.mock import Mock, patch\n"
            "from pricing import apply_discount, checkout_with_fee\n\n\n"
            "def test_price_mock_echo() -> None:\n"
            "    price = Mock(return_value=80)\n"
            "    assert price(100) == 80\n\n\n"
            "def test_real_consumer_uses_mock() -> None:\n"
            "    price = Mock(return_value=80)\n"
            "    assert checkout_with_fee(price, 100) == 90\n"
            "    price.assert_called_once_with(100)\n\n\n"
            "def test_mock_reassigned() -> None:\n"
            "    price = Mock(return_value=80)\n"
            "    price = apply_discount\n"
            "    assert price(100) == 80\n\n\n"
            "def test_mock_side_effect() -> None:\n"
            "    price = Mock(return_value=80, side_effect=lambda x: int(x * 0.8))\n"
            "    assert price(100) == 80\n\n\n"
            "def test_mock_alias_escape() -> None:\n"
            "    price = Mock(return_value=80)\n"
            "    alias = price\n"
            "    assert alias(100) == 80\n\n\n"
            "def test_mock_wraps() -> None:\n"
            "    price = Mock(wraps=apply_discount, return_value=80)\n"
            "    assert price(100) == 80\n\n\n"
            "def test_mock_patch_context() -> None:\n"
            "    with patch('pricing.apply_discount', return_value=80) as patched:\n"
            "        assert patched(100) == 80\n\n\n"
            "def test_mock_different_literal() -> None:\n"
            "    price = Mock(return_value=80)\n"
            "    assert price(100) != 90\n",
            encoding="utf-8",
        )
        check_res = run_cmd(
            [
                binary,
                "check",
                "tests/test_pricing.py",
                "--rule",
                "python/mock-return-echo",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if check_res.returncode not in (0, 1):
            errors.append(
                f"mock_echo: check failed: rc={check_res.returncode} {check_res.stderr!r}"
            )
            return
        issues = json.loads(check_res.stdout or "{}").get("issues", [])
        if len(issues) != 1 or issues[0].get("line") != 5:
            errors.append(
                f"mock_echo: expected exactly 1 finding at line 5 (test_price_mock_echo), got {issues}"
            )
            return
        if issues[0].get("fix") is not None or issues[0].get("fix_plan") != "replace-node":
            errors.append(
                f"mock_echo: expected fix=None and fix_plan='replace-node', got {issues[0]}"
            )

        plan_res = run_cmd(
            [
                binary,
                "check",
                "tests/test_pricing.py",
                "--plan",
                "--rule",
                "python/mock-return-echo",
                "--format",
                "json",
            ],
            project,
            env,
        )
        plans = json.loads(plan_res.stdout or "{}").get("plans", [])
        if len(plans) != 1:
            errors.append(f"mock_echo: expected 1 replace-node plan, got {plans}")
            return
        plan = plans[0]
        if plan.get("candidates") != []:
            errors.append(
                f"mock_echo: must not invent candidates/defaults, got {plan['candidates']}"
            )
        if not plan.get("holes") or plan["holes"][0].get("default") is not None:
            errors.append(
                f"mock_echo: replacement hole must have default=None: {plan.get('holes')}"
            )

        payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": plan["plan_id"],
                        "file_sha256": plan["file_sha256"],
                        "params": {
                            "replacement": (
                                "def test_price_mock_echo() -> None:\n"
                                "    assert apply_discount(100) == 80"
                            )
                        },
                    }
                ]
            }
        )
        apply_res = run_cmd(
            [
                binary,
                "check",
                "tests/test_pricing.py",
                "--apply-plan",
                "-",
                "--rule",
                "python/mock-return-echo",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=payload,
        )
        if apply_res.returncode != 0:
            errors.append(
                f"mock_echo: apply-plan failed: rc={apply_res.returncode} {apply_res.stderr!r}"
            )
            return

        relint = run_cmd(
            [
                binary,
                "check",
                "tests/test_pricing.py",
                "--rule",
                "python/mock-return-echo",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if json.loads(relint.stdout or "{}").get("issues"):
            errors.append(f"mock_echo: diagnostic did not clear after replaceNode: {relint.stdout}")
        replan = run_cmd(
            [
                binary,
                "check",
                "tests/test_pricing.py",
                "--plan",
                "--rule",
                "python/mock-return-echo",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if json.loads(replan.stdout or "{}").get("plans"):
            errors.append(f"mock_echo: replan was not empty after apply: {replan.stdout}")

        pass_run = _run_python_expr(
            project, "import tests.test_pricing as t; t.test_price_mock_echo()"
        )
        if pass_run.returncode != 0:
            errors.append(
                f"mock_echo: rewritten test failed against real pricing: {pass_run.stderr!r}"
            )

        pricing_py.write_text(
            "def apply_discount(amount: int) -> int:\n"
            "    return int(amount * 0.9)\n\n\n"
            "def checkout_with_fee(pricer, amount: int) -> int:\n"
            "    return int(pricer(amount)) + 10\n",
            encoding="utf-8",
        )
        mut_run = _run_python_expr(
            project, "import tests.test_pricing as t; t.test_price_mock_echo()"
        )
        if mut_run.returncode == 0 or "AssertionError" not in mut_run.stderr:
            errors.append(
                f"mock_echo: rewritten test did not catch real production mutation: rc={mut_run.returncode} {mut_run.stderr!r}"
            )


def row_behavioral_review_replay_preserved(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Deterministic replay, idempotence, and boundary expectations are never falsely flagged."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-replay-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "replaydemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        tests_dir = project / "tests"
        tests_dir.mkdir()
        (tests_dir / "test_replay.py").write_text(
            "def compute_total(amount: int) -> int:\n"
            "    return int(amount * 0.8)\n\n\n"
            "def normalize_label(text: str) -> str:\n"
            "    return ' '.join(text.split())\n\n\n"
            "def test_replay_and_boundary() -> None:\n"
            "    assert compute_total(100) == compute_total(100)\n"
            "    assert normalize_label(normalize_label('  a  ')) == normalize_label('  a  ')\n"
            "    assert compute_total(100) == 80\n",
            encoding="utf-8",
        )
        res = run_cmd([binary, "check", "tests/test_replay.py", "--format", "json"], project, env)
        issues = json.loads(res.stdout or "{}").get("issues", [])
        if issues:
            errors.append(f"replay_boundary: falsely flagged behavioral tests: {issues}")


def row_generic_name_workspace_ambiguity_and_rename(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Generic verb names carry workspace collision evidence and apply collision-safe workspace renames."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-generic-name-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "namedemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        pkg = project / "pkg"
        pkg.mkdir()
        (pkg / "__init__.py").write_text(
            "from .orders import load\n\n__all__ = ['load']\n", encoding="utf-8"
        )
        (pkg / "orders.py").write_text(
            "__all__ = ['load']\n\n\ndef load(raw: str) -> str:\n    return f'order:{raw}'\n",
            encoding="utf-8",
        )
        (pkg / "prices.py").write_text(
            "__all__ = ['load', 'existing_target']\n\n\n"
            "def load(raw: str) -> str:\n"
            "    return f'price:{raw}'\n\n\n"
            "def existing_target(raw: str) -> str:\n"
            "    return raw\n",
            encoding="utf-8",
        )
        (pkg / "consumer.py").write_text(
            "from pkg.orders import load\n\n\n"
            "def read_order_payload(raw: str) -> str:\n"
            "    return load(raw)\n\n\n"
            "def shadowed_local() -> int:\n"
            "    load = 99\n"
            "    return load + 1\n",
            encoding="utf-8",
        )
        (pkg / "aliased_consumer.py").write_text(
            "from pkg.orders import load as read_orders\n\n\n"
            "def run_alias(raw: str) -> str:\n"
            "    return read_orders(raw)\n",
            encoding="utf-8",
        )
        (pkg / "attr_consumer.py").write_text(
            "import pkg.orders\n"
            "import pkg.prices\n\n\n"
            "def run_attrs(raw: str) -> tuple[str, str]:\n"
            "    return (pkg.orders.load(raw), pkg.prices.load(raw))\n",
            encoding="utf-8",
        )
        (pkg / "facade_consumer.py").write_text(
            "from pkg import load\n\n\ndef run_facade(raw: str) -> str:\n    return load(raw)\n",
            encoding="utf-8",
        )

        behavior_expr = (
            "from pkg import consumer, aliased_consumer, attr_consumer, facade_consumer\n"
            "assert consumer.read_order_payload('x') == 'order:x'\n"
            "assert consumer.shadowed_local() == 100\n"
            "assert aliased_consumer.run_alias('x') == 'order:x'\n"
            "assert attr_consumer.run_attrs('x') == ('order:x', 'price:x')\n"
            "assert facade_consumer.run_facade('x') == 'order:x'\n"
        )
        if _run_python_expr(project, behavior_expr).returncode != 0:
            errors.append("generic_name: baseline python behavior failed")
            return

        check_res = run_cmd(
            [binary, "check", ".", "--rule", "python/generic-verb-name", "--format", "json"],
            project,
            env,
        )
        issues = json.loads(check_res.stdout or "{}").get("issues", [])
        orders_issues = [
            i for i in issues if i.get("file", "").removeprefix("./") == "pkg/orders.py"
        ]
        if len(orders_issues) != 1:
            errors.append(f"generic_name: expected 1 issue in pkg/orders.py, got {issues}")
            return
        related_files = {
            r.get("file", "").removeprefix("./") for r in orders_issues[0].get("related", [])
        }
        if "pkg/prices.py" not in related_files or "pkg/__init__.py" in related_files:
            errors.append(
                f"generic_name: expected collision with pkg/prices.py and re-export pkg/__init__.py collapsed: {orders_issues[0]}"
            )

        plan_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--plan",
                "--rule",
                "python/generic-verb-name",
                "--format",
                "json",
            ],
            project,
            env,
        )
        plans = json.loads(plan_res.stdout or "{}").get("plans", [])
        orders_plans = [p for p in plans if p.get("file", "").removeprefix("./") == "pkg/orders.py"]
        if len(orders_plans) != 1:
            errors.append(f"generic_name: expected 1 plan for pkg/orders.py, got {plans}")
            return
        orders_plan = orders_plans[0]
        if orders_plan.get("candidates") != []:
            errors.append(
                f"generic_name: rename must require caller-selected name (no default candidates): {orders_plan['candidates']}"
            )
        evidence = orders_plan.get("evidence", {})
        if "load_orders" not in evidence.get("suggested_names", []):
            errors.append(f"generic_name: missing domain suggestion load_orders: {evidence}")
        colliding = {
            c.get("file", "").removeprefix("./") for c in evidence.get("colliding_definitions", [])
        }
        if colliding != {"pkg/prices.py"}:
            errors.append(
                f"generic_name: colliding_definitions must collapse re-exports to {{'pkg/prices.py'}}, got {colliding}"
            )

        collide_payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": orders_plan["plan_id"],
                        "file_sha256": orders_plan["file_sha256"],
                        "params": {"new_name": "existing_target"},
                    }
                ]
            }
        )
        collide_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "python/generic-verb-name",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=collide_payload,
        )
        if collide_res.returncode == 0:
            errors.append("generic_name: rename accepted colliding public workspace name")

        apply_payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": orders_plan["plan_id"],
                        "file_sha256": orders_plan["file_sha256"],
                        "params": {"new_name": "load_orders"},
                    }
                ]
            }
        )
        apply_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "python/generic-verb-name",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=apply_payload,
        )
        if apply_res.returncode != 0:
            errors.append(f"generic_name: collision-safe rename failed: {apply_res.stderr!r}")
            return

        orders_after = (pkg / "orders.py").read_text(encoding="utf-8")
        init_after = (pkg / "__init__.py").read_text(encoding="utf-8")
        consumer_after = (pkg / "consumer.py").read_text(encoding="utf-8")
        aliased_after = (pkg / "aliased_consumer.py").read_text(encoding="utf-8")
        attr_after = (pkg / "attr_consumer.py").read_text(encoding="utf-8")
        facade_after = (pkg / "facade_consumer.py").read_text(encoding="utf-8")
        prices_after = (pkg / "prices.py").read_text(encoding="utf-8")

        if "def load_orders(" not in orders_after or "'load_orders'" not in orders_after:
            errors.append(f"generic_name: orders.py not updated cleanly: {orders_after!r}")
        if "from .orders import load_orders" not in init_after or "'load_orders'" not in init_after:
            errors.append(f"generic_name: __init__.py re-export not updated: {init_after!r}")
        if (
            "return load_orders(raw)" not in consumer_after
            or "load = 99\n    return load + 1" not in consumer_after
        ):
            errors.append(
                f"generic_name: consumer.py did not preserve shadowed local binding: {consumer_after!r}"
            )
        if (
            "from pkg.orders import load_orders as read_orders" not in aliased_after
            or "return read_orders(raw)" not in aliased_after
        ):
            errors.append(
                f"generic_name: aliased_consumer.py did not preserve local alias: {aliased_after!r}"
            )
        if (
            "pkg.orders.load_orders(raw)" not in attr_after
            or "pkg.prices.load(raw)" not in attr_after
        ):
            errors.append(
                f"generic_name: attr_consumer.py did not preserve unrelated module attr: {attr_after!r}"
            )
        if (
            "from pkg import load_orders" not in facade_after
            or "return load_orders(raw)" not in facade_after
        ):
            errors.append(f"generic_name: facade_consumer.py not updated: {facade_after!r}")
        if "def load(" not in prices_after:
            errors.append(f"generic_name: unrelated pkg/prices.py was modified: {prices_after!r}")

        after_py = _run_python_expr(project, behavior_expr)
        if after_py.returncode != 0:
            errors.append(f"generic_name: post-rename behavior failed: {after_py.stderr!r}")

        relint = run_cmd(
            [
                binary,
                "check",
                "pkg/orders.py",
                "--rule",
                "python/generic-verb-name",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if json.loads(relint.stdout or "{}").get("issues"):
            errors.append(f"generic_name: pkg/orders.py did not clear on re-lint: {relint.stdout}")

    with tempfile.TemporaryDirectory(prefix="xpd-wf71-generic-star-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "stardemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        (project / "orders.py").write_text(
            "def load(raw: str) -> str:\n    return raw\n", encoding="utf-8"
        )
        (project / "star_caller.py").write_text(
            "from orders import *\n\n\ndef run(raw: str) -> str:\n    return load(raw)\n",
            encoding="utf-8",
        )
        plan_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--plan",
                "--rule",
                "python/generic-verb-name",
                "--format",
                "json",
            ],
            project,
            env,
        )
        plans = json.loads(plan_res.stdout or "{}").get("plans", [])
        if len(plans) == 1:
            star_payload = json.dumps(
                {
                    "answers": [
                        {
                            "plan_id": plans[0]["plan_id"],
                            "file_sha256": plans[0]["file_sha256"],
                            "params": {"new_name": "load_orders"},
                        }
                    ]
                }
            )
            star_apply = run_cmd(
                [
                    binary,
                    "check",
                    ".",
                    "--apply-plan",
                    "-",
                    "--rule",
                    "python/generic-verb-name",
                    "--format",
                    "json",
                ],
                project,
                env,
                stdin=star_payload,
            )
            if star_apply.returncode == 0:
                errors.append(
                    "generic_name: rename unexpectedly succeeded despite unresolved star import"
                )


def row_public_reexport_import_plan_vs_private_state(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Proven public re-export emits an import-path plan only; private state and unexported helpers stay untouched."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-reexport-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "reexportdemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        pkg = project / "pkg"
        pkg.mkdir()
        (pkg / "_internal.py").write_text(
            "def compute_total(items: list[int]) -> int:\n"
            "    return sum(items)\n\n\n"
            "def _secret_only(value: int) -> int:\n"
            "    return value + 1\n",
            encoding="utf-8",
        )
        (pkg / "_cycle_peer.py").write_text(
            "from ._internal import compute_total\n\n\n"
            "def peer_total(items: list[int]) -> int:\n"
            "    return compute_total(items)\n",
            encoding="utf-8",
        )
        (pkg / "__init__.py").write_text(
            "from ._cycle_peer import peer_total\n"
            "from ._internal import compute_total\n\n"
            "__all__ = ['compute_total', 'peer_total']\n",
            encoding="utf-8",
        )
        app_py = project / "app.py"
        app_src = (
            "from pkg._internal import compute_total\n"
            "from pkg._internal import _secret_only\n\n\n"
            "def run(items: list[int]) -> int:\n"
            "    return compute_total(items) + _secret_only(1)\n"
        )
        app_py.write_text(app_src, encoding="utf-8")
        tests_dir = project / "tests"
        tests_dir.mkdir()
        (tests_dir / "test_cart.py").write_text(
            "class Cart:\n"
            "    def __init__(self) -> None:\n"
            "        self._items: list[int] = []\n\n\n"
            "def test_cart_private_state() -> None:\n"
            "    cart = Cart()\n"
            "    assert cart._items == []\n",
            encoding="utf-8",
        )

        behavior_expr = "import app; assert app.run([10, 20]) == 32"
        if _run_python_expr(project, behavior_expr).returncode != 0:
            errors.append("reexport: baseline python failed")
            return

        check_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--rule",
                "untangle/private-import-reexport",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if check_res.returncode not in (0, 1):
            errors.append(f"reexport: check failed: rc={check_res.returncode} {check_res.stderr!r}")
            return
        issues = json.loads(check_res.stdout or "{}").get("issues", [])
        if (
            len(issues) != 1
            or issues[0].get("file", "").removeprefix("./") != "app.py"
            or issues[0].get("line") != 1
        ):
            errors.append(f"reexport: expected exactly 1 finding at app.py:1, got {issues}")
            return
        if issues[0].get("fix") is not None or issues[0].get("fix_plan") != "replace-node":
            errors.append(
                f"reexport: must be plan-only (fix=None, fix_plan='replace-node'), got {issues[0]}"
            )

        fix_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--rule",
                "untangle/private-import-reexport",
                "--fix",
                "--unsafe-fixes",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if (
            json.loads(fix_res.stdout or "{}").get("fixed", 0) != 0
            or app_py.read_text(encoding="utf-8") != app_src
        ):
            errors.append("reexport: --fix --unsafe-fixes unexpectedly auto-rewrote plan-only rule")

        plan_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--plan",
                "--rule",
                "untangle/private-import-reexport",
                "--format",
                "json",
            ],
            project,
            env,
        )
        plans = json.loads(plan_res.stdout or "{}").get("plans", [])
        if len(plans) != 1:
            errors.append(f"reexport: expected 1 plan, got {plans}")
            return
        candidates = plans[0].get("candidates", [])
        if not candidates or candidates[0].get("replacement") != "from pkg import compute_total":
            errors.append(f"reexport: unexpected candidate(s): {candidates}")
            return

        payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": plans[0]["plan_id"],
                        "file_sha256": plans[0]["file_sha256"],
                        "params": candidates[0],
                    }
                ]
            }
        )
        apply_res = run_cmd(
            [
                binary,
                "check",
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "untangle/private-import-reexport",
                "--format",
                "json",
            ],
            project,
            env,
            stdin=payload,
        )
        if apply_res.returncode != 0:
            errors.append(f"reexport: apply-plan failed: {apply_res.stderr!r}")
            return
        app_after = app_py.read_text(encoding="utf-8")
        if (
            "from pkg import compute_total" not in app_after
            or "from pkg._internal import _secret_only" not in app_after
        ):
            errors.append(f"reexport: unexpected app.py after apply: {app_after!r}")

        relint = run_cmd(
            [
                binary,
                "check",
                ".",
                "--rule",
                "untangle/private-import-reexport",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if json.loads(relint.stdout or "{}").get("issues"):
            errors.append(f"reexport: diagnostic did not clear after apply: {relint.stdout}")
        replan = run_cmd(
            [
                binary,
                "check",
                ".",
                "--plan",
                "--rule",
                "untangle/private-import-reexport",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if json.loads(replan.stdout or "{}").get("plans"):
            errors.append(f"reexport: second plan pass was not empty: {replan.stdout}")
        if _run_python_expr(project, behavior_expr).returncode != 0:
            errors.append("reexport: post-apply python behavior regressed")


def row_verify_fixes_all_candidates_and_workspace_replay(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """`xtask verify-fixes --verify-plans` replays every executable candidate and workspace plans from fresh state."""
    xtask = pathlib.Path(binary).parent / "examples" / "xtask"
    if not xtask.is_file():
        errors.append(f"verify_fixes_replay: missing xtask binary at {xtask}")
        return
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-vfix-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "vfixdemo"\nversion = "0.1.0"\n', encoding="utf-8"
        )
        pkg = project / "pkg"
        pkg.mkdir()
        (pkg / "_internal.py").write_text(
            "def compute_total(items: list[int]) -> int:\n    return sum(items)\n",
            encoding="utf-8",
        )
        (pkg / "__init__.py").write_text(
            "from ._internal import compute_total\n\n__all__ = ['compute_total']\n",
            encoding="utf-8",
        )
        (project / "merge_sample.py").write_text(
            "import pandas as pd\n"
            "from pkg._internal import compute_total\n\n\n"
            "def join_frames(left: pd.DataFrame, right: pd.DataFrame) -> pd.DataFrame:\n"
            "    _ = compute_total([1, 2])\n"
            "    return pd.merge(left, right, on='k')\n",
            encoding="utf-8",
        )
        res = run_cmd(
            [
                str(xtask),
                "verify-fixes",
                ".",
                "--unsafe-fixes",
                "--verify-plans",
                "--format",
                "json",
            ],
            project,
            env,
        )
        if res.returncode != 0:
            errors.append(
                f"verify_fixes_replay: xtask verify-fixes failed: rc={res.returncode} out={res.stdout!r} err={res.stderr!r}"
            )
            return
        data = json.loads(res.stdout or "{}")
        if data.get("failures"):
            errors.append(f"verify_fixes_replay: unexpected failures: {data['failures']}")
        if data.get("plans_verified", 0) < 4:
            errors.append(
                f"verify_fixes_replay: expected all executable candidates verified (>=4), got {data.get('plans_verified')}"
            )
        if data.get("workspace_plans_verified", 0) < 1:
            errors.append(
                f"verify_fixes_replay: expected workspace plans verified (>=1), got {data.get('workspace_plans_verified')}"
            )


def check_wayfinder_map_71(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Run all frozen Wayfinder #71 acceptance rows covering #76 through #82."""
    row_single_use_wrapper_proven_redirect_and_consent(binary, env, errors)
    row_single_use_wrapper_negative_boundaries(binary, env, errors)
    row_duplicate_distinct_globals_stays_advisory(binary, env, errors)
    row_mock_return_echo_and_mutation_proof(binary, env, errors)
    row_behavioral_review_replay_preserved(binary, env, errors)
    row_generic_name_workspace_ambiguity_and_rename(binary, env, errors)
    row_public_reexport_import_plan_vs_private_state(binary, env, errors)
    row_verify_fixes_all_candidates_and_workspace_replay(binary, env, errors)


def _wf71_project(tmp: str, files: dict[str, str]) -> pathlib.Path:
    project = pathlib.Path(tmp)
    (project / "pyproject.toml").write_text(
        '[project]\nname = "wf71"\nversion = "0.1.0"\n', encoding="utf-8"
    )
    for rel, text in files.items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    return project


def _wf71_snapshot(project: pathlib.Path) -> dict[str, str]:
    return {
        str(path.relative_to(project)): path.read_text(encoding="utf-8")
        for path in sorted(project.rglob("*.py"))
    }


def _wf71_check(
    binary: str, project: pathlib.Path, env: dict[str, str], *args: str, stdin: str | None = None
) -> tuple[int, dict]:
    res = run_cmd([binary, "check", *args, "--format", "json"], project, env, stdin=stdin)
    try:
        data = json.loads(res.stdout or "{}")
    except json.JSONDecodeError:
        data = {}
    return res.returncode, data


def _wf71_answer(plan: dict, params: dict) -> str:
    return json.dumps(
        {
            "answers": [
                {"plan_id": plan["plan_id"], "file_sha256": plan["file_sha256"], "params": params}
            ]
        }
    )


WRAPPER_HARDENING_ROWS: tuple[tuple[str, dict[str, str], str], ...] = (
    (
        "attribute_callee_rebound_by_argument",
        {
            "billing.py": (
                "__all__ = ['checkout']\n\n\n"
                "class Rates:\n"
                "    def price(self, amount: int, currency: str) -> int:\n"
                "        return amount\n\n\n"
                "rates = Rates()\n\n\n"
                "def quote(amount: int) -> int:\n"
                "    return rates.price(amount, currency='USD')\n\n\n"
                "def update() -> int:\n"
                "    rates.price = lambda amount, currency: amount + 1\n"
                "    return 100\n\n\n"
                "def checkout() -> int:\n"
                "    total = quote(update())\n"
                "    return total\n"
            ),
        },
        "import billing; assert billing.checkout() == 101",
    ),
    (
        "call_argument_rebinds_target",
        {
            "mod.py": (
                "import sys\n\n\n"
                "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
                "    return (amount, currency)\n\n\n"
                "def quote(amount: int) -> tuple[int, str]:\n"
                "    return price(amount, currency='USD')\n\n\n"
                "def swap() -> int:\n"
                "    sys.modules[__name__].price = lambda amount, currency='': (amount + 1, currency)\n"
                "    return 100\n\n\n"
                "def checkout() -> tuple[int, str]:\n"
                "    return quote(swap())\n"
            ),
        },
        "import mod; assert mod.checkout() == (101, 'USD')",
    ),
    (
        "class_body_shadows_target",
        {
            "mod.py": (
                "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
                "    return (amount, currency)\n\n\n"
                "def quote(amount: int) -> tuple[int, str]:\n"
                "    return price(amount, currency='USD')\n\n\n"
                "class Shop:\n"
                "    price = staticmethod(lambda amount, currency='': (0, currency))\n"
                "    total = quote(5)\n"
            ),
        },
        "import mod; assert mod.Shop.total == (5, 'USD')",
    ),
    (
        "cross_module_caller",
        {
            "mod.py": (
                "def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:\n"
                "    return (amount, currency)\n\n\n"
                "def quote(amount: int) -> tuple[int, str]:\n"
                "    return price(amount, currency='USD')\n"
            ),
            "other.py": (
                "from mod import quote\n\n\n"
                "def run(amount: int) -> tuple[int, str]:\n"
                "    return quote(amount)\n"
            ),
        },
        "import other; assert other.run(5) == (5, 'USD')",
    ),
)


def row_wf71_wrapper_evaluation_order_and_scope(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Wrapper redirects never reorder target lookup, cross a class scope or a module boundary."""
    for name, files, check_expr in WRAPPER_HARDENING_ROWS:
        with tempfile.TemporaryDirectory(prefix=f"xpd-wf71-wrap-h-{name}-") as tmp:
            project = _wf71_project(tmp, files)
            before = _wf71_snapshot(project)
            _, data = _wf71_check(
                binary, project, env, ".", "--rule", "untangle/single-use-wrapper"
            )
            for item in data.get("issues", []):
                if item.get("fix") is not None or item.get("fix_plan") != "refactor-brief":
                    errors.append(f"wrapper_h[{name}]: must stay refactor-brief, got {item}")
                if "confirm" not in item.get("message", ""):
                    errors.append(
                        f"wrapper_h[{name}]: message must require confirmation before removal: {item.get('message')!r}"
                    )
            _wf71_check(
                binary,
                project,
                env,
                ".",
                "--rule",
                "untangle/single-use-wrapper",
                "--fix",
                "--unsafe-fixes",
            )
            if _wf71_snapshot(project) != before:
                errors.append(f"wrapper_h[{name}]: --fix --unsafe-fixes modified source")
            py_res = _run_python_expr(project, check_expr)
            if py_res.returncode != 0:
                errors.append(f"wrapper_h[{name}]: behavior changed: {py_res.stderr[-300:]!r}")
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-wrap-h-message-") as tmp:
        project = _wf71_project(
            tmp,
            {
                "billing.py": (
                    "def price(amount: float, currency: str = 'EUR') -> tuple[float, str]:\n"
                    "    return (amount, currency)\n\n\n"
                    "def quote(amount: float) -> tuple[float, str]:\n"
                    "    return price(amount, currency='USD')\n\n\n"
                    "def checkout(amount: float) -> tuple[float, str]:\n"
                    "    return quote(amount)\n"
                ),
            },
        )
        _, data = _wf71_check(binary, project, env, ".", "--rule", "untangle/single-use-wrapper")
        issues = data.get("issues", [])
        if len(issues) != 1 or "confirm" not in issues[0].get("message", ""):
            errors.append(
                f"wrapper_h[message]: proven wrapper message must require confirmation: {issues}"
            )


MOCK_HARDENING_SOURCE = (
    "import pytest\n"
    "from unittest.mock import Mock\n\n\n"
    "def test_echo() -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(100) == 80\n\n\n"
    "def test_before_assignment() -> None:\n"
    "    assert price(100) == 80\n"
    "    price = Mock(return_value=80)\n\n\n"
    "def test_property() -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(order.total) == 80\n\n\n"
    "def test_callback() -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(calculate) == 80\n\n\n"
    "def test_local_literal_argument() -> None:\n"
    "    amount = 100\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(amount) == 80\n\n\n"
    "def test_rebound_literal_argument() -> None:\n"
    "    amount = 100\n"
    "    amount = 200\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(amount) == 80\n\n\n"
    "def test_reset() -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    price.reset_mock()\n"
    "    assert price(100) == 80\n\n\n"
    "def test_fixture(tmp_path) -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(100) == 80\n\n\n"
    "@pytest.mark.slow\n"
    "def test_decorated() -> None:\n"
    "    price = Mock(return_value=80)\n"
    "    assert price(100) == 80\n"
)

MOCK_CONSTRUCTOR_REBINDING_SOURCES: tuple[tuple[str, str], ...] = (
    (
        "conditional_assignment",
        "from unittest.mock import Mock\n\n"
        "if True:\n"
        "    Mock = lambda return_value: (lambda *args: return_value + 1)\n\n\n"
        "def test_echo() -> None:\n"
        "    price = Mock(return_value=80)\n"
        "    assert price(100) == 80\n",
    ),
    (
        "try_fallback",
        "try:\n"
        "    from unittest.mock import Mock\n"
        "except ImportError:\n"
        "    Mock = None\n\n\n"
        "def test_echo() -> None:\n"
        "    price = Mock(return_value=80)\n"
        "    assert price(100) == 80\n",
    ),
)


def row_wf71_mock_echo_false_positives(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Only a proven local echo with literal arguments flags; ordering, escapes and rebinding fail closed."""
    with tempfile.TemporaryDirectory(prefix="xpd-wf71-mock-h-") as tmp:
        files = {"tests/test_price.py": MOCK_HARDENING_SOURCE}
        files.update(
            {f"tests/test_ctor_{name}.py": src for name, src in MOCK_CONSTRUCTOR_REBINDING_SOURCES}
        )
        project = _wf71_project(tmp, files)
        _, data = _wf71_check(binary, project, env, "tests", "--rule", "python/mock-return-echo")
        flagged = sorted(
            (item.get("file", "").removeprefix("./"), item.get("line"))
            for item in data.get("issues", [])
        )
        expected = [("tests/test_price.py", 5), ("tests/test_price.py", 25)]
        if flagged != expected:
            errors.append(f"mock_h: expected only proven echoes {expected}, got {flagged}")


REEXPORT_NEGATIVE_ROWS: tuple[tuple[str, dict[str, str]], ...] = (
    (
        "facade_rebinds_by_second_import",
        {
            "pkg/__init__.py": (
                "from ._internal import total\nfrom .other import total\n\n__all__ = ['total']\n"
            ),
            "pkg/other.py": "def total() -> int:\n    return 200\n",
        },
    ),
    (
        "facade_rebinds_by_assignment",
        {
            "pkg/__init__.py": (
                "from ._internal import total\n"
                "from .other import total as _other_total\n\n"
                "total = _other_total\n\n"
                "__all__ = ['total']\n"
            ),
            "pkg/other.py": "def total() -> int:\n    return 200\n",
        },
    ),
    (
        "facade_rebinds_conditionally",
        {
            "pkg/__init__.py": (
                "from ._internal import total\n\n"
                "if True:\n"
                "    from .other import total\n\n"
                "__all__ = ['total']\n"
            ),
            "pkg/other.py": "def total() -> int:\n    return 200\n",
        },
    ),
    (
        "non_ancestor_facade_with_side_effects",
        {
            "pkg/__init__.py": "",
            "noisy.py": "import sys\n\nsys.modules.setdefault('noisy_loaded', sys)\n",
            "facade.py": ("import noisy\nfrom pkg._internal import total\n\n__all__ = ['total']\n"),
        },
    ),
    (
        "caller_rebinds_imported_name",
        {
            "pkg/__init__.py": "from ._internal import total\n\n__all__ = ['total']\n",
            "pkg/other.py": "def total() -> int:\n    return 200\n",
            "app.py": (
                "from pkg._internal import total\n"
                "from pkg.other import total\n\n\n"
                "def run() -> int:\n"
                "    return total()\n"
            ),
        },
    ),
    (
        "caller_imports_name_twice",
        {
            "pkg/__init__.py": "from ._internal import total\n\n__all__ = ['total']\n",
            "app.py": (
                "from pkg._internal import total, total as total_again\n\n\n"
                "def run() -> int:\n"
                "    return total() + total_again()\n"
            ),
        },
    ),
    (
        "same_package_internal_caller",
        {
            "pkg/__init__.py": "from ._internal import total\n\n__all__ = ['total']\n",
            "pkg/api.py": (
                "from ._internal import total\n\n\ndef run() -> int:\n    return total()\n"
            ),
            "app.py": "",
        },
    ),
)

REEXPORT_DEFAULT_APP = (
    "from pkg._internal import total\n\n\ndef run() -> int:\n    return total()\n"
)


def row_wf71_reexport_same_object_and_binding(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    """Re-export plans need one unambiguous binding chain and keep the caller's local name and scopes."""
    for name, extra in REEXPORT_NEGATIVE_ROWS:
        with tempfile.TemporaryDirectory(prefix=f"xpd-wf71-reexport-h-{name}-") as tmp:
            files = {
                "pkg/_internal.py": "def total() -> int:\n    return 100\n",
                "app.py": REEXPORT_DEFAULT_APP,
            }
            files.update(extra)
            project = _wf71_project(tmp, files)
            _, data = _wf71_check(
                binary, project, env, ".", "--rule", "untangle/private-import-reexport"
            )
            if data.get("issues"):
                errors.append(f"reexport_h[{name}]: unproven re-export flagged: {data['issues']}")
            _, plans = _wf71_check(
                binary, project, env, ".", "--plan", "--rule", "untangle/private-import-reexport"
            )
            if plans.get("plans"):
                errors.append(f"reexport_h[{name}]: unproven re-export planned: {plans['plans']}")

    with tempfile.TemporaryDirectory(prefix="xpd-wf71-reexport-h-alias-") as tmp:
        project = _wf71_project(
            tmp,
            {
                "pkg/_internal.py": "def _total() -> int:\n    return 100\n",
                "pkg/__init__.py": "from ._internal import _total as total\n\n__all__ = ['total']\n",
                "app.py": (
                    "from pkg._internal import _total\n\n\n"
                    "def render(_total: int) -> int:\n"
                    "    return _total\n\n\n"
                    "def run() -> tuple[int, int]:\n"
                    "    return (_total(), render(_total=12))\n"
                ),
            },
        )
        behavior = "import app; assert app.run() == (100, 12)"
        _, plans = _wf71_check(
            binary, project, env, ".", "--plan", "--rule", "untangle/private-import-reexport"
        )
        items = plans.get("plans", [])
        candidates = items[0].get("candidates", []) if len(items) == 1 else []
        if [c.get("replacement") for c in candidates] != ["from pkg import total as _total"]:
            errors.append(f"reexport_h[alias]: expected binding-preserving candidate, got {items}")
            return
        rc, _ = _wf71_check(
            binary,
            project,
            env,
            ".",
            "--apply-plan",
            "-",
            "--rule",
            "untangle/private-import-reexport",
            stdin=_wf71_answer(items[0], candidates[0]),
        )
        app_after = (project / "app.py").read_text(encoding="utf-8")
        if rc != 0 or "def render(_total: int)" not in app_after:
            errors.append(
                f"reexport_h[alias]: apply failed or renamed a shadowing parameter: {app_after!r}"
            )
        py_res = _run_python_expr(project, behavior)
        if py_res.returncode != 0:
            errors.append(f"reexport_h[alias]: behavior changed: {py_res.stderr[-300:]!r}")
        _, again = _wf71_check(
            binary, project, env, ".", "--plan", "--rule", "untangle/private-import-reexport"
        )
        if again.get("plans"):
            errors.append(f"reexport_h[alias]: second plan pass not empty: {again['plans']}")


RENAME_REFUSAL_ROWS: tuple[tuple[str, dict[str, str], str], ...] = (
    (
        "capture_collision",
        {
            "orders.py": "def load(raw: str) -> str:\n    return f'order:{raw}'\n",
            "consumer.py": (
                "from orders import load\n\n\n"
                "def run(raw: str) -> tuple[str, int]:\n"
                "    load_orders = 1\n"
                "    return (load(raw), load_orders)\n"
            ),
        },
        "import consumer; assert consumer.run('x') == ('order:x', 1)",
    ),
    (
        "dynamic_string_reference",
        {
            "orders.py": "def load(raw: str) -> str:\n    return f'order:{raw}'\n",
            "dyn.py": (
                "import importlib\n\n\n"
                "def run(raw: str) -> str:\n"
                "    module = importlib.import_module('orders')\n"
                "    return getattr(module, 'load')(raw)\n"
            ),
        },
        "import dyn; assert dyn.run('x') == 'order:x'",
    ),
    (
        "unresolved_star_import",
        {
            "orders.py": "def load(raw: str) -> str:\n    return f'order:{raw}'\n",
            "star_caller.py": (
                "from orders import *\n\n\ndef run(raw: str) -> str:\n    return load(raw)\n"
            ),
        },
        "import star_caller; assert star_caller.run('x') == 'order:x'",
    ),
    (
        "decorated_definition",
        {
            "orders.py": (
                "import functools\n\n\n"
                "@functools.cache\n"
                "def load(raw: str) -> str:\n"
                "    return f'order:{raw}'\n"
            ),
            "consumer.py": (
                "from orders import load\n\n\ndef run(raw: str) -> str:\n    return load(raw)\n"
            ),
        },
        "import consumer; assert consumer.run('x') == 'order:x'",
    ),
)

RENAME_MAY_DECLINE_PLAN = frozenset({"decorated_definition"})


def row_wf71_rename_guards_and_repeat(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Workspace renames refuse unsafe scopes atomically, keep consumers working and do not repeat."""
    for name, files, behavior in RENAME_REFUSAL_ROWS:
        with tempfile.TemporaryDirectory(prefix=f"xpd-wf71-rename-h-{name}-") as tmp:
            project = _wf71_project(tmp, files)
            before = _wf71_snapshot(project)
            _, plans = _wf71_check(
                binary, project, env, "orders.py", "--plan", "--rule", "python/generic-verb-name"
            )
            items = plans.get("plans", [])
            if not items and name in RENAME_MAY_DECLINE_PLAN:
                continue
            if len(items) != 1:
                errors.append(
                    f"rename_h[{name}]: expected 1 rename plan for orders.py, got {items}"
                )
                continue
            rc, _ = _wf71_check(
                binary,
                project,
                env,
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "python/generic-verb-name",
                stdin=_wf71_answer(items[0], {"new_name": "load_orders"}),
            )
            if rc == 0 or _wf71_snapshot(project) != before:
                errors.append(f"rename_h[{name}]: unsafe rename was applied (rc={rc})")
            py_res = _run_python_expr(project, behavior)
            if py_res.returncode != 0:
                errors.append(f"rename_h[{name}]: behavior changed: {py_res.stderr[-300:]!r}")

    with tempfile.TemporaryDirectory(prefix="xpd-wf71-rename-h-module-attr-") as tmp:
        project = _wf71_project(
            tmp,
            {
                "pkg/__init__.py": "",
                "pkg/orders.py": "def load(raw: str) -> str:\n    return f'order:{raw}'\n",
                "pkg/user.py": (
                    "from pkg import orders\n\n\n"
                    "def run(raw: str) -> str:\n"
                    "    return orders.load(raw)\n"
                ),
            },
        )
        behavior = "from pkg import user; assert user.run('x') == 'order:x'"
        before = _wf71_snapshot(project)
        _, plans = _wf71_check(
            binary, project, env, "pkg/orders.py", "--plan", "--rule", "python/generic-verb-name"
        )
        items = plans.get("plans", [])
        if len(items) != 1:
            errors.append(f"rename_h[module_attr]: expected 1 rename plan, got {items}")
            return
        payload = _wf71_answer(items[0], {"new_name": "load_orders"})
        rc, _ = _wf71_check(
            binary,
            project,
            env,
            ".",
            "--apply-plan",
            "-",
            "--rule",
            "python/generic-verb-name",
            stdin=payload,
        )
        after = _wf71_snapshot(project)
        if rc != 0 and after != before:
            errors.append("rename_h[module_attr]: refused rename left partial edits")
        py_res = _run_python_expr(project, behavior)
        if py_res.returncode != 0:
            errors.append(f"rename_h[module_attr]: consumer broke: {py_res.stderr[-300:]!r}")
        if rc == 0:
            _, again = _wf71_check(
                binary,
                project,
                env,
                "pkg/orders.py",
                "--plan",
                "--rule",
                "python/generic-verb-name",
            )
            if again.get("plans"):
                errors.append(f"rename_h[module_attr]: renamed def still planned: {again['plans']}")
            rc_two, _ = _wf71_check(
                binary,
                project,
                env,
                ".",
                "--apply-plan",
                "-",
                "--rule",
                "python/generic-verb-name",
                stdin=payload,
            )
            if rc_two == 0 or _wf71_snapshot(project) != after:
                errors.append("rename_h[module_attr]: stale second application changed files")


def check_wayfinder_map_71_hardening(binary: str, env: dict[str, str], errors: list[str]) -> None:
    """Shrunk counterexamples found while reviewing the Wayfinder #71 candidate."""
    row_wf71_wrapper_evaluation_order_and_scope(binary, env, errors)
    row_wf71_mock_echo_false_positives(binary, env, errors)
    row_wf71_reexport_same_object_and_binding(binary, env, errors)
    row_wf71_rename_guards_and_repeat(binary, env, errors)


def _run_check_fn(fn, binary: str, env: dict[str, str]) -> list[str]:
    sub_errors: list[str] = []
    fn(binary, env, sub_errors)
    return sub_errors


def _run_checks_parallel(checks: list, binary: str, env: dict[str, str]) -> list[str]:
    errors: list[str] = []
    with ThreadPoolExecutor(max_workers=min(8, os.cpu_count() or 4)) as pool:
        futures = [pool.submit(_run_check_fn, fn, binary, env) for fn in checks]
        for fut in futures:
            errors.extend(fut.result())
    return errors


def main() -> int:
    drop_git_environment()
    raw_args = sys.argv[1:]
    wayfinder_only = "--wayfinder-71" in raw_args
    positional = [arg for arg in raw_args if not arg.startswith("--")]
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(positional[0] if positional else default_xpd).resolve())
    env = {**os.environ, "XPD_NO_CACHE": "1"}
    wf71_checks = [
        row_single_use_wrapper_proven_redirect_and_consent,
        row_single_use_wrapper_negative_boundaries,
        row_duplicate_distinct_globals_stays_advisory,
        row_mock_return_echo_and_mutation_proof,
        row_behavioral_review_replay_preserved,
        row_generic_name_workspace_ambiguity_and_rename,
        row_public_reexport_import_plan_vs_private_state,
        row_verify_fixes_all_candidates_and_workspace_replay,
        row_wf71_wrapper_evaluation_order_and_scope,
        row_wf71_mock_echo_false_positives,
        row_wf71_reexport_same_object_and_binding,
        row_wf71_rename_guards_and_repeat,
    ]
    if wayfinder_only:
        errors = _run_checks_parallel(wf71_checks, binary, env)
        for error in errors:
            print(f"wayfinder-71 gate: {error}", file=sys.stderr)
        print(f"wayfinder-71 gate: named acceptance and hardening cases, {len(errors)} failures")
        return 1 if errors else 0
    all_checks = [
        *wf71_checks,
        check_cli_modes,
        check_ansi_reset,
        check_workspace_apis,
        check_launch_guidance,
        check_audit_next_launches,
        check_convergence,
        check_workspace_modes,
        check_default_argument_nested_call,
        check_plan_mode,
        check_plan_for_every_finding,
        check_zero_dead_zone,
        check_config_ref_preservation,
        check_source_derived_name_matching,
        check_untangle_file_mode,
        check_workbench_regression_guards,
        check_duplicate_definition_e_and_f,
        check_duplicate_definition_g_and_h,
        check_duplicate_definition_qualified_allowed,
    ]
    errors = _run_checks_parallel(all_checks, binary, env)
    for error in errors:
        print(f"check gate: {error}", file=sys.stderr)
    print(f"check gate: 3-mode + workspace/plan + config-refs + dead-zone, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
