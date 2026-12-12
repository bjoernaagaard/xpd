"""Verify unified `xpd check` convergence, workspace fixes, `--plan`/`--apply-plan`, and modes."""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

from _gate_lib import ROOT, drop_git_environment


def run_cmd(
    cmd: list[str], cwd: pathlib.Path, env: dict[str, str], stdin: str | None = None
) -> subprocess.CompletedProcess:
    return subprocess.run(
        cmd, cwd=cwd, env=env, input=stdin, capture_output=True, text=True, check=False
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


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    env = {**os.environ, "XPD_NO_CACHE": "1"}
    errors: list[str] = []
    check_cli_modes(binary, env, errors)
    check_launch_guidance(binary, env, errors)
    check_audit_next_launches(binary, env, errors)
    check_convergence(binary, env, errors)
    check_workspace_modes(binary, env, errors)
    check_default_argument_nested_call(binary, env, errors)
    check_plan_mode(binary, env, errors)
    check_plan_for_every_finding(binary, env, errors)
    check_zero_dead_zone(binary, env, errors)
    check_config_ref_preservation(binary, env, errors)
    check_source_derived_name_matching(binary, env, errors)
    check_untangle_file_mode(binary, env, errors)
    check_workbench_regression_guards(binary, env, errors)
    check_duplicate_definition_e_and_f(binary, env, errors)
    check_duplicate_definition_g_and_h(binary, env, errors)
    check_duplicate_definition_qualified_allowed(binary, env, errors)
    for error in errors:
        print(f"check gate: {error}", file=sys.stderr)
    print(f"check gate: 3-mode + workspace/plan + config-refs + dead-zone, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
