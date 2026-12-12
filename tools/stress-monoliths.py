"""Static and behavioral monolith stress-test harness for xpd autofixes, plans, and map."""

from __future__ import annotations

import argparse
import ast
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

XPD_ROOT = Path(__file__).resolve().parents[1]
TARGET_DIR = Path(os.environ.get("CARGO_TARGET_DIR", str(XPD_ROOT / "target")))
DEFAULT_ORACLE_CACHE = Path.home() / ".cache" / "xpd-oracle"
DEFAULT_BEHAVIORAL_DIR = Path.home() / "scratch" / "xpd-monolith-stress"
STATIC_REPOS = ("pudl", "OpenBB", "superset", "skrub", "statsmodels", "dspy")
STATIC_REPO_URLS = {
    "skrub": "https://github.com/skrub-data/skrub.git",
    "statsmodels": "https://github.com/statsmodels/statsmodels.git",
    "dspy": "https://github.com/stanfordnlp/dspy.git",
}
BEHAVIORAL_REPOS = ("dask", "pudl", "skrub", "dspy", "scikit-power")
NEW_RULES = (
    "untangle/duplicate-definition",
    "python/default-only-subclass",
    "untangle/single-use-wrapper",
)
OUTCOME_RE = re.compile(r"^(PASSED|FAILED|ERROR|XFAIL|XPASS)\s+(.+)")


def drop_git_environment() -> None:
    """Drop every `GIT_*` variable exported inside git commit or push hooks."""
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def capped_env(threads: int = 8) -> dict[str, str]:
    """Return hook-safe environment with bounded Cargo and Rayon concurrency."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    for key in (
        "CARGO_BUILD_JOBS",
        "CMAKE_BUILD_PARALLEL_LEVEL",
        "RAYON_NUM_THREADS",
        "OPENBLAS_NUM_THREADS",
        "MKL_NUM_THREADS",
        "OMP_NUM_THREADS",
        "NUMEXPR_NUM_THREADS",
    ):
        raw = env.get(key, "")
        env[key] = str(min(threads, int(raw)) if raw.isdecimal() and int(raw) > 0 else threads)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env.pop("PYTEST_ADDOPTS", None)
    return env


def binary_paths(profile: str) -> tuple[Path, Path]:
    """Return `(xpd, xtask)` paths for `debug` or `release`."""
    base = TARGET_DIR / profile
    return base / "xpd", base / "examples" / "xtask"


def build_binaries(profile: str, threads: int) -> tuple[Path, Path]:
    """Build `xpd` and `xtask` for the selected Cargo profile."""
    cmd = ["cargo", "build", "--quiet", "--bin", "xpd", "--example", "xtask"]
    if profile == "release":
        cmd.insert(2, "--release")
    subprocess.run(cmd, cwd=XPD_ROOT, env=capped_env(threads), check=True)
    return binary_paths(profile)


def parse_ok(path: Path) -> bool:
    """Return whether `path` parses cleanly with Python's AST parser."""
    try:
        ast.parse(path.read_text(encoding="utf-8", errors="replace"), filename=str(path))
    except SyntaxError:
        return False
    return True


def run_verify_plans(xtask: Path, repo_dir: Path, targets: list[str], threads: int) -> dict:
    """Run `xtask verify-fixes --unsafe-fixes --verify-plans` on selected monolith files."""
    cmd = [
        str(xtask),
        "verify-fixes",
        "-j",
        str(threads),
        *targets,
        "--unsafe-fixes",
        "--verify-plans",
        "--format",
        "json",
    ]
    proc = subprocess.run(
        cmd,
        cwd=repo_dir,
        env=capped_env(threads),
        capture_output=True,
        text=True,
        check=False,
    )
    data = scanner_json(proc, "plans")
    if not isinstance(data.get("failures"), list) or not data.get("plans_verified"):
        raise ValueError("missing plan evidence")
    return data


def scanner_json(proc: subprocess.CompletedProcess, stage: str) -> dict:
    if proc.returncode not in (0, 1) or not proc.stdout.strip():
        raise RuntimeError(
            f"{stage} rc={proc.returncode} missing or failed output: {proc.stderr[:500]}"
        )
    data = json.loads(proc.stdout)
    if not isinstance(data, dict):
        raise TypeError(f"{stage} expected JSON object")
    if stage == "plans":
        if proc.returncode and not data.get("failures"):
            raise ValueError("plan verification failed")
    elif (
        not isinstance(data.get("issues"), list)
        or (proc.returncode and not data["issues"])
        or type(data.get("fixed")) is not int
    ):
        raise ValueError(f"{stage} invalid check report rc={proc.returncode}")
    return data


def copy_source(source: Path, dest: Path) -> None:
    def ignore(directory, names):
        return [
            name
            for name in names
            if name
            in {
                ".git",
                "__pycache__",
                ".mypy_cache",
                ".ruff_cache",
                ".pixi",
                ".venv",
                ".pytest_cache",
            }
            or (Path(directory) / name).is_symlink()
        ]

    shutil.copytree(source, dest, ignore=ignore)


def run_cli_fix_audit(xpd: Path, repo_name: str, repo_dir: Path, threads: int) -> dict:
    """Run two-pass `xpd check --fix --unsafe-fixes` and `xpd map` in a temp copy."""
    env = capped_env(threads)
    t0 = time.monotonic()
    with tempfile.TemporaryDirectory(prefix=f"xpd-fuzz-{repo_name}-") as td:
        orig = Path(td) / "orig"
        fixed = Path(td) / "fixed"
        copy_source(repo_dir, orig)
        shutil.copytree(orig, fixed)

        pre_proc = subprocess.run(
            [str(xpd), "check", ".", "--format", "json"],
            cwd=orig,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        pre_issues = scanner_json(pre_proc, "pre")["issues"]
        pre_counts = Counter((i["file"], f"{i['package']}/{i['rule']}") for i in pre_issues)
        new_rule_counts = {
            rule: sum(1 for i in pre_issues if f"{i['package']}/{i['rule']}" == rule)
            for rule in NEW_RULES
        }

        map_proc = subprocess.run(
            [str(xpd), "map", ".", "--format", "json"],
            cwd=orig,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        map_files = json.loads(map_proc.stdout).get("total_files")
        if map_proc.returncode or not isinstance(map_files, int) or map_files <= 0:
            raise ValueError(f"map failed or empty rc={map_proc.returncode}")
        map_ok = True

        p1 = subprocess.run(
            [str(xpd), "check", ".", "--fix", "--unsafe-fixes", "--format", "json"],
            cwd=fixed,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        d1 = scanner_json(p1, "pass1")
        p2 = subprocess.run(
            [str(xpd), "check", ".", "--fix", "--unsafe-fixes", "--format", "json"],
            cwd=fixed,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        d2 = scanner_json(p2, "pass2")

        changed_files: list[str] = []
        syntax_regressions: list[str] = []
        for path in fixed.rglob("*.py"):
            if path.is_symlink():
                continue
            rel = path.relative_to(fixed)
            orig_path = orig / rel
            if not orig_path.exists():
                changed_files.append(str(rel))
                continue
            if path.read_bytes() != orig_path.read_bytes():
                changed_files.append(str(rel))
                if parse_ok(orig_path) and not parse_ok(path):
                    syntax_regressions.append(str(rel))

        changed_set = set(changed_files)
        post_issues = d2.get("issues", [])
        post_counts = Counter((i["file"], f"{i['package']}/{i['rule']}") for i in post_issues)

        false_unsafe = [
            {
                "file": i["file"],
                "line": i.get("line"),
                "rule": f"{i['package']}/{i['rule']}",
                "message": i.get("message", "")[:160],
            }
            for i in post_issues
            if str(i.get("file", "")).endswith(".py") and i.get("fix") == "unsafe"
        ]
        dead_zones = [
            {
                "file": i["file"],
                "line": i.get("line"),
                "rule": f"{i['package']}/{i['rule']}",
            }
            for i in post_issues
            if str(i.get("file", "")).endswith(".py")
            and i.get("fix") is None
            and i.get("fix_plan") is None
            and i.get("package") != "xpd"
        ]

        oscillations = [
            {
                "file": file_path.removeprefix("./"),
                "rule": rule_id,
                "before": pre_counts.get((file_path, rule_id), 0),
                "after": after_n,
            }
            for (file_path, rule_id), after_n in post_counts.items()
            if file_path.removeprefix("./") in changed_set
            and after_n > pre_counts.get((file_path, rule_id), 0)
        ]

        return {
            "elapsed_s": round(time.monotonic() - t0, 2),
            "pre_issue_count": len(pre_issues),
            "post_issue_count": len(post_issues),
            "new_rule_counts": new_rule_counts,
            "map_ok": map_ok,
            "map_files": map_files,
            "pass1_fixed": d1.get("fixed", 0),
            "pass2_fixed": d2.get("fixed", 0),
            "pass1_stderr": p1.stderr[:400],
            "changed_files": len(changed_files),
            "syntax_regressions": syntax_regressions,
            "false_unsafe_count": len(false_unsafe),
            "false_unsafe_by_rule": dict(Counter(x["rule"] for x in false_unsafe).most_common()),
            "false_unsafe_samples": false_unsafe[:30],
            "dead_zone_count": len(dead_zones),
            "dead_zone_samples": dead_zones[:20],
            "oscillation_count": len(oscillations),
            "oscillation_by_rule": dict(Counter(x["rule"] for x in oscillations).most_common()),
            "oscillation_samples": oscillations[:30],
        }


def run_static(args: argparse.Namespace) -> int:
    """Execute static monolith fuzzing and plan verification across cached external repos."""
    xpd, xtask = (
        binary_paths(args.profile)
        if args.skip_build
        else build_binaries(args.profile, args.threads)
    )
    oracle_cache = Path(args.oracle_cache)
    report: dict = {"repos": {}, "total_failures": 0}
    for name in args.repos:
        repo_dir = oracle_cache / name
        if not repo_dir.is_dir():
            url = STATIC_REPO_URLS.get(name)
            if not url:
                print(f"missing cached repo: {repo_dir}", file=sys.stderr)
                return 2
            oracle_cache.mkdir(parents=True, exist_ok=True)
            print(f"=== {name}: cloning into {repo_dir} ===", flush=True)
            subprocess.run(
                ["git", "clone", "--depth", "1", "--quiet", url, str(repo_dir)],
                check=True,
            )

        plan_check = None
        plan_fails = 0
        if name == "pudl":
            print("=== pudl: verify-plans on key production files ===", flush=True)
            vp = run_verify_plans(
                xtask,
                repo_dir,
                ["src/pudl/helpers.py", "src/pudl/settings.py", "src/pudl/transform/eia923.py"],
                args.threads,
            )
            plan_fails = len(vp.get("failures", [])) if "error" not in vp else 1
            plan_check = {
                "plans_verified": vp.get("plans_verified"),
                "brief_plans": vp.get("brief_plans"),
                "elapsed_ms": vp.get("elapsed_ms"),
                "failure_count": plan_fails,
                "failures": vp.get("failures", []),
                "error": vp.get("error"),
            }
            print(
                f"  pudl plans={vp.get('plans_verified')} elapsed_ms={vp.get('elapsed_ms')} failures={plan_fails}",
                flush=True,
            )

        print(f"=== {name}: cli --fix --unsafe-fixes + map audit ===", flush=True)
        cli = run_cli_fix_audit(xpd, name, repo_dir, args.threads)
        cli_fail_count = (
            len(cli["syntax_regressions"])
            + cli["false_unsafe_count"]
            + cli["dead_zone_count"]
            + (1 if cli["pass2_fixed"] > 0 else 0)
            + (0 if cli["map_ok"] else 1)
        )
        print(
            f"  elapsed={cli['elapsed_s']}s map_ok={cli['map_ok']}({cli['map_files']}f) "
            f"pass1_fixed={cli['pass1_fixed']} pass2_fixed={cli['pass2_fixed']} "
            f"changed={cli['changed_files']} syntax_reg={len(cli['syntax_regressions'])} "
            f"false_unsafe={cli['false_unsafe_count']} dead={cli['dead_zone_count']} "
            f"oscillations={cli['oscillation_count']} new_rules={cli['new_rule_counts']}",
            flush=True,
        )
        report["repos"][name] = {"plan_check": plan_check, "cli_audit": cli}
        report["total_failures"] += plan_fails + cli_fail_count

    if args.report:
        report_path = Path(args.report)
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, indent=2), encoding="utf-8")
        print(f"Saved {report_path} (total_failures={report['total_failures']})", flush=True)
    if args.verify_zero and report["total_failures"] > 0:
        return 1
    return 0


def run_pytest_outcomes(
    cmd: list[str], cwd: Path, env: dict[str, str] | None = None, timeout_s: int = 900
) -> dict[str, str]:
    """Run pytest and parse per-nodeid outcomes."""
    proc = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        check=False,
        timeout=timeout_s,
    )
    if proc.returncode not in (0, 1) or "ERROR collecting " in proc.stdout:
        raise RuntimeError(
            f"pytest rc={proc.returncode}: {proc.stdout[-1200:]} {proc.stderr[-500:]}"
        )
    outcomes = {}
    for line in proc.stdout.splitlines():
        match = OUTCOME_RE.match(line.strip())
        if match:
            name = match[2] if match[1] == "PASSED" else match[2].split(" - ", 1)[0]
            outcomes[name] = match[1]
    if not outcomes or (
        proc.returncode and not {"FAILED", "ERROR"}.intersection(outcomes.values())
    ):
        raise ValueError(f"pytest missing evidence rc={proc.returncode}: {proc.stdout[-500:]}")
    return outcomes


@dataclass(frozen=True)
class BehavioralTarget:
    """Configuration for one external repository behavioral differential audit."""

    name: str
    repo: Path
    src_args: list[str]
    test_cmd: list[str]
    test_env: dict[str, str] | None = None


def run_repo_behavioral(xpd: Path, target: BehavioralTarget, threads: int) -> dict:
    """Compare pytest outcomes before and after two-pass `xpd check --fix --unsafe-fixes`."""
    with tempfile.TemporaryDirectory(prefix="xpd-behavior-") as directory:
        repo = Path(directory) / "source"
        copy_source(target.repo, repo)
        if not target.src_args or any(
            not (repo / path).resolve().is_relative_to(repo) or not (repo / path).exists()
            for path in target.src_args
        ):
            raise ValueError("empty or missing source targets")
        return compare_copy(xpd, target, threads, repo)


def compare_copy(xpd: Path, target: BehavioralTarget, threads: int, repo: Path) -> dict:
    name = target.name
    src_args = target.src_args
    test_cmd = target.test_cmd
    test_env = capped_env(threads)
    test_env.update(target.test_env or {})
    test_env["PYTHONPATH"] = os.pathsep.join([str(repo), str(repo / "src")])
    if name == "pudl":
        for key in ("PUDL_INPUT", "PUDL_OUTPUT"):
            folder = repo.parent / key
            folder.mkdir()
            test_env[key] = str(folder)
    print(f"=== {name} baseline pytest ===", flush=True)
    before = run_pytest_outcomes(test_cmd, repo, env=test_env)
    before_passed = {k for k, v in before.items() if v == "PASSED"}
    if not before_passed:
        raise ValueError(f"{name}: no passing baseline among {len(before)} outcomes")
    snapshot = {p: p.read_bytes() for p in repo.rglob("*.py") if p.is_file()}
    print(f"  {name} baseline: {len(before)} collected, {len(before_passed)} PASSED", flush=True)

    print(f"=== {name} xpd --fix --unsafe-fixes ({len(src_args)} targets) ===", flush=True)
    xpd_env = capped_env(threads)
    p1 = subprocess.run(
        [str(xpd), "check", *src_args, "--fix", "--unsafe-fixes", "--format", "json"],
        cwd=repo,
        env=xpd_env,
        capture_output=True,
        text=True,
        check=False,
    )
    d1 = scanner_json(p1, "pass1")
    p2 = subprocess.run(
        [str(xpd), "check", *src_args, "--fix", "--unsafe-fixes", "--format", "json"],
        cwd=repo,
        env=xpd_env,
        capture_output=True,
        text=True,
        check=False,
    )
    d2 = scanner_json(p2, "pass2")

    changed = [
        str(path.relative_to(repo))
        for path, content in snapshot.items()
        if not path.exists() or path.read_bytes() != content
    ]
    post_issues = d2.get("issues", [])
    false_unsafe = [
        {
            "file": i["file"],
            "line": i.get("line"),
            "rule": f"{i['package']}/{i['rule']}",
            "message": i.get("message", "")[:140],
        }
        for i in post_issues
        if i.get("fix") == "unsafe"
    ]

    print(
        f"=== {name} post-fix pytest (fixed={d1.get('fixed', 0)}, pass2={d2.get('fixed', 0)}, changed={len(changed)}) ===",
        flush=True,
    )
    after = run_pytest_outcomes(test_cmd, repo, env=test_env)
    regressions = [
        {"nodeid": nid, "before": "PASSED", "after": after.get(nid, "MISSING")}
        for nid in sorted(before_passed)
        if after.get(nid) != "PASSED"
    ]
    print(
        f"  {name} post-fix: regressions={len(regressions)} false_unsafe={len(false_unsafe)} "
        f"pass2_fixed={d2.get('fixed', 0)}",
        flush=True,
    )

    return {
        "repo": name,
        "baseline": before,
        "post": after,
        "changed_paths": changed,
        "workers": threads,
        "baseline_collected": len(before),
        "baseline_passed": len(before_passed),
        "pass1_fixed": d1.get("fixed", 0),
        "pass2_fixed": d2.get("fixed", 0),
        "changed_files": len(changed),
        "regressions": len(regressions),
        "regression_samples": regressions[:80],
        "false_unsafe": len(false_unsafe),
        "false_unsafe_by_rule": dict(Counter(x["rule"] for x in false_unsafe).most_common()),
        "false_unsafe_samples": false_unsafe[:30],
    }


def pytest_base_cmd(py: Path, threads: int, tests: list[str]) -> list[str]:
    """Build a uniform xdist pytest invocation for behavioral differential audits."""
    if not tests:
        raise ValueError("no test targets")
    return [
        str(py),
        "-m",
        "pytest",
        "-o",
        "addopts=",
        "-n",
        str(threads),
        "-q",
        "-rA",
        "-p",
        "no:cacheprovider",
        "--tb=no",
        *tests,
    ]


def build_behavioral_target(
    name: str, work_root: Path, threads: int
) -> tuple[BehavioralTarget | None, str | None]:
    """Resolve one behavioral differential target under `work_root`."""
    if name == "dask":
        repo = work_root / "dask"
        py = repo / ".venv" / "bin" / "python"
        if not py.is_file():
            return None, f"missing dask checkout/venv at {repo}"
        src_files = sorted(
            str(p.relative_to(repo))
            for t in ("dask/dataframe", "dask/array")
            for p in (repo / t).rglob("*.py")
            if "/tests/" not in f"/{p.as_posix()}/"
        )
        candidates = [
            "dask/dataframe/tests/test_dataframe.py",
            "dask/dataframe/tests/test_groupby.py",
            "dask/dataframe/tests/test_multi.py",
            "dask/dataframe/tests/test_rolling.py",
            "dask/dataframe/tests/test_indexing.py",
            "dask/array/tests/test_array_core.py",
            "dask/array/tests/test_reductions.py",
            "dask/array/tests/test_linalg.py",
        ]
        existing = [t for t in candidates if (repo / t).exists()]
        return (
            BehavioralTarget(
                name="dask",
                repo=repo,
                src_args=src_files,
                test_cmd=pytest_base_cmd(py, threads, existing),
            ),
            None,
        )
    if name == "pudl":
        repo = work_root / "pudl-work"
        if not repo.is_dir():
            return None, f"missing pudl checkout at {repo}"
        py = repo / ".pixi/envs/default/bin/python"
        if not py.is_file():
            return None, "missing pudl environment"
        test_cmd = [
            str(py),
            "-m",
            "pytest",
            "--no-cov",
            "-n",
            str(threads),
            "-q",
            "-rA",
            "-p",
            "no:cacheprovider",
            "--tb=no",
            "tests/unit",
        ]
        return (
            BehavioralTarget(
                name="pudl",
                repo=repo,
                src_args=["src/pudl"],
                test_cmd=test_cmd,
            ),
            None,
        )
    if name == "skrub":
        repo = work_root / "skrub"
        py = repo / ".venv" / "bin" / "python"
        if not py.is_file():
            return None, f"missing skrub checkout/venv at {repo}"
        src_files = sorted(
            str(p.relative_to(repo))
            for p in (repo / "skrub").rglob("*.py")
            if "/tests/" not in f"/{p.as_posix()}/"
        )
        candidates = [
            "skrub/tests/test_agg_joiner.py",
            "skrub/tests/test_datetime_encoder.py",
            "skrub/tests/test_table_vectorizer.py",
            "skrub/tests/test_clean_categories.py",
        ]
        existing = [t for t in candidates if (repo / t).exists()]
        return (
            BehavioralTarget(
                name="skrub",
                repo=repo,
                src_args=src_files,
                test_cmd=pytest_base_cmd(py, threads, existing),
            ),
            None,
        )
    if name == "dspy":
        repo = work_root / "dspy"
        py = repo / ".venv" / "bin" / "python"
        if not py.is_file():
            return None, f"missing dspy checkout/venv at {repo}"
        src_files = sorted(
            str(p.relative_to(repo))
            for p in (repo / "dspy").rglob("*.py")
            if "/tests/" not in f"/{p.as_posix()}/"
        )
        candidates = [
            "tests/signatures",
            "tests/primitives",
            "tests/adapters/test_chat_adapter.py",
            "tests/predict/test_predict.py",
        ]
        existing = [t for t in candidates if (repo / t).exists()]
        return (
            BehavioralTarget(
                name="dspy",
                repo=repo,
                src_args=src_files,
                test_cmd=pytest_base_cmd(py, threads, existing),
            ),
            None,
        )
    if name == "scikit-power":
        repo = work_root / "scikit-power"
        py = repo / ".venv" / "bin" / "python"
        if not py.is_file():
            return None, f"missing scikit-power throwaway checkout/venv at {repo}"
        candidates = [
            "tests/test_adequacy_support_curtailment.py",
            "tests/test_auctions_english_bounds.py",
            "tests/test_balancing_equilibrium.py",
            "tests/test_bidding_arbitrage.py",
            "tests/test_coupling_stochastic_clearing.py",
            "tests/test_forecasting_cross_validation.py",
        ]
        existing = [t for t in candidates if (repo / t).exists()]
        return (
            BehavioralTarget(
                name="scikit-power",
                repo=repo,
                src_args=["src/skpower"],
                test_cmd=pytest_base_cmd(py, threads, existing),
            ),
            None,
        )
    return None, f"unknown behavioral repo: {name}"


def run_behavioral(args: argparse.Namespace) -> int:
    """Execute before/after pytest differential audits on local external checkouts."""
    xpd, _ = (
        binary_paths(args.profile)
        if args.skip_build
        else build_binaries(args.profile, args.threads)
    )
    work_root = Path(args.work_dir).resolve()
    results: dict[str, dict] = {}
    for name in args.repos:
        target, err = build_behavioral_target(name, work_root, args.threads)
        if target is None:
            raise ValueError(err)
        results[name] = run_repo_behavioral(xpd, target, args.threads)

    summary = {
        "repos": results,
        "baseline_passed": sum(r["baseline_passed"] for r in results.values()),
        "regressions": sum(r["regressions"] for r in results.values()),
        "false_unsafe": sum(r["false_unsafe"] for r in results.values()),
        "pass2_fixed": sum(r["pass2_fixed"] for r in results.values()),
    }
    if args.report:
        report_path = Path(args.report)
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(
        f"Behavioral summary: baseline_passed={summary['baseline_passed']} "
        f"regressions={summary['regressions']} false_unsafe={summary['false_unsafe']} "
        f"pass2_fixed={summary['pass2_fixed']}",
        flush=True,
    )
    if args.verify_zero and (
        summary["regressions"] > 0 or summary["false_unsafe"] > 0 or summary["pass2_fixed"] > 0
    ):
        return 1
    return 0


def build_parser() -> argparse.ArgumentParser:
    """Build CLI parser for `stress-monoliths.py`."""
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)

    p_static = sub.add_parser("static", help="Run static autofix, plan, and map fuzzing")
    p_static.add_argument("--repos", nargs="+", default=list(STATIC_REPOS))
    p_static.add_argument("--oracle-cache", default=str(DEFAULT_ORACLE_CACHE))
    p_static.add_argument("--profile", choices=("debug", "release"), default="release")
    p_static.add_argument("--threads", type=int, default=2)
    p_static.add_argument("--skip-build", action="store_true")
    p_static.add_argument("--verify-zero", action="store_true")
    p_static.add_argument("--report", default=None)

    p_beh = sub.add_parser("behavioral", help="Run before/after pytest differential audits")
    p_beh.add_argument("--repos", nargs="+", default=list(BEHAVIORAL_REPOS))
    p_beh.add_argument("--work-dir", default=str(DEFAULT_BEHAVIORAL_DIR))
    p_beh.add_argument("--profile", choices=("debug", "release"), default="release")
    p_beh.add_argument("--threads", type=int, default=2)
    p_beh.add_argument("--skip-build", action="store_true")
    p_beh.add_argument("--verify-zero", action="store_true")
    p_beh.add_argument("--report", default=None)
    return parser


def main() -> int:
    """Run the selected monolith stress-test mode."""
    drop_git_environment()
    args = build_parser().parse_args()
    if args.threads < 1:
        raise SystemExit(2)
    limits = capped_env(args.threads)
    print(
        "Worker limits",
        {
            k: limits[k]
            for k in ("CARGO_BUILD_JOBS", "CMAKE_BUILD_PARALLEL_LEVEL", "RAYON_NUM_THREADS")
        },
        "pytest",
        args.threads,
        flush=True,
    )
    try:
        return run_static(args) if args.mode == "static" else run_behavioral(args)
    except (
        OSError,
        ValueError,
        RuntimeError,
        subprocess.SubprocessError,
        KeyboardInterrupt,
    ) as exc:
        reason = f"{type(exc).__name__}: {exc}"
        print(reason, file=sys.stderr)
        if args.report:
            path = Path(args.report)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(
                json.dumps({"error": reason, "requested": args.repos, "threads": args.threads})
            )
        return 2


if __name__ == "__main__":
    sys.exit(main())
