"""Run live `xpd charts|tables|views create` E2E lifecycles: chrome-stripped fallback, broken edit recovery, and post-answer invalidation."""

import json
import os
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]


def ensure_chart_env() -> None:
    try:
        import great_tables
        import pandas
        import plotly

        _ = (great_tables, pandas, plotly)
        return
    except ImportError:
        pass
    if os.environ.get("XPD_CREATE_GATE_REEXEC") == "1":
        print(
            "create runtime: pandas/plotly/great-tables unavailable after uv re-exec",
            file=sys.stderr,
        )
        sys.exit(2)
    env = os.environ.copy()
    env["XPD_CREATE_GATE_REEXEC"] = "1"
    cmd = [
        "uv",
        "run",
        "--no-project",
        "--with",
        "pandas",
        "--with",
        "plotly",
        "--with",
        "great-tables",
        "python",
        str(pathlib.Path(__file__).resolve()),
        *sys.argv[1:],
    ]
    res = subprocess.run(cmd, env=env, check=False)
    sys.exit(res.returncode)


def build_no_chrome_env(root: pathlib.Path) -> dict[str, str]:
    shim_bin = root / ".no_chrome_bin"
    shim_bin.mkdir(exist_ok=True)
    py_exe = pathlib.Path(sys.executable).resolve()
    for name in ("python", "python3"):
        link = shim_bin / name
        if not link.exists():
            link.symlink_to(py_exe)
    env = os.environ.copy()
    env["PATH"] = str(shim_bin)
    env["XDG_STATE_HOME"] = str(root / ".xdg_state")
    return env


def run_xpd(
    binary: str, args: list[str], cwd: pathlib.Path, env: dict[str, str]
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [binary, *args],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        timeout=45.0,
        check=False,
    )


def build_answers(latest: dict) -> dict:
    answers = []
    for question in latest.get("questions", []):
        entry: dict[str, object] = {
            "question": question["id"],
            "verdict": "pass",
            "reason": (
                f"Verified {question['id']} against the rendered HTML figure and measured facts "
                "for this revision with full reader-facing labels and units."
            ),
        }
        facts = question.get("facts") or []
        if facts:
            entry["fact"] = facts[0]
        answers.append(entry)
    accepted = []
    for finding in latest.get("findings", []):
        accepted.append(
            {
                "finding": finding["id"],
                "reason": (
                    "Accepted for this E2E runtime gate fixture after verifying the measured "
                    "figure output and layout remain clear and legible."
                ),
            }
        )
    return {"answers": answers, "accepted": accepted}


def run_workflow_lifecycle(
    binary: str,
    workflow: str,
    spec: dict,
    root: pathlib.Path,
    env: dict[str, str],
    errors: list[str],
    *,
    full_recovery_checks: bool,
) -> None:
    spec_path = root / f"{workflow}_spec.json"
    spec_path.write_text(json.dumps(spec), encoding="utf-8")

    start_res = run_xpd(
        binary, [workflow, "create", "start", str(spec_path), "--format", "json"], root, env
    )
    if start_res.returncode != 0:
        errors.append(
            f"{workflow} create start failed ({start_res.returncode}): stdout={start_res.stdout!r} stderr={start_res.stderr!r}"
        )
        return
    state = json.loads(start_res.stdout)
    run_id = state["run"]
    latest = state.get("latest") or {}
    page = latest.get("page")
    if not page or not pathlib.Path(page).is_file():
        errors.append(
            f"{workflow} create start did not produce HTML fallback page: latest={latest!r}"
        )
    if latest.get("image") is not None:
        errors.append(
            f"{workflow} create start unexpectedly produced image with stripped PATH: {latest.get('image')!r}"
        )
    if not latest.get("image_note"):
        errors.append(
            f"{workflow} create start missing `image_note` when chrome is absent from PATH"
        )

    fig_path = root / spec["output"]
    original_fig = fig_path.read_text(encoding="utf-8")
    current_latest = latest

    if full_recovery_checks:
        fig_path.write_text("def broken(:\n    pass\n", encoding="utf-8")
        broken_res = run_xpd(
            binary, [workflow, "create", "render", run_id, "--format", "json"], root, env
        )
        if broken_res.returncode == 0:
            errors.append(
                f"{workflow} create render unexpectedly succeeded on broken Python figure"
            )

        fixed_fig = original_fig + "\n"
        fig_path.write_text(fixed_fig, encoding="utf-8")
        retry_res = run_xpd(
            binary, [workflow, "create", "render", run_id, "--format", "json"], root, env
        )
        if retry_res.returncode != 0:
            errors.append(
                f"{workflow} create render retry after fix failed ({retry_res.returncode}): {retry_res.stderr!r}"
            )
            return
        retry_state = json.loads(retry_res.stdout)
        current_latest = retry_state.get("latest") or {}
        if current_latest.get("number") != 2:
            errors.append(
                f"{workflow} expected revision 2 after retry render, got {current_latest.get('number')!r}"
            )

    answers_path = root / f"{workflow}_answers.json"
    answers_path.write_text(json.dumps(build_answers(current_latest)), encoding="utf-8")
    ans_res = run_xpd(
        binary,
        [workflow, "create", "answer", run_id, str(answers_path), "--format", "json"],
        root,
        env,
    )
    if ans_res.returncode != 0:
        errors.append(f"{workflow} create answer failed ({ans_res.returncode}): {ans_res.stderr!r}")
        return
    ans_state = json.loads(ans_res.stdout)
    if ans_state.get("open"):
        errors.append(f"{workflow} create answer left open items: {ans_state['open']!r}")

    fig_path.write_text(original_fig + "\nREVISION_TAG = 'post-answer'\n", encoding="utf-8")
    stale_finish = run_xpd(
        binary, [workflow, "create", "finish", run_id, "--format", "json"], root, env
    )
    if stale_finish.returncode == 0:
        errors.append(
            f"{workflow} create finish unexpectedly succeeded after post-answer file edit"
        )

    rerender_res = run_xpd(
        binary, [workflow, "create", "render", run_id, "--format", "json"], root, env
    )
    if rerender_res.returncode != 0:
        errors.append(
            f"{workflow} create re-render failed ({rerender_res.returncode}): {rerender_res.stderr!r}"
        )
        return
    rerender_state = json.loads(rerender_res.stdout)
    if rerender_state.get("answers"):
        errors.append(f"{workflow} create re-render did not invalidate previously recorded answers")

    unanswered_finish = run_xpd(
        binary, [workflow, "create", "finish", run_id, "--format", "json"], root, env
    )
    if unanswered_finish.returncode == 0:
        errors.append(
            f"{workflow} create finish unexpectedly succeeded before re-answering after edit"
        )

    answers_path.write_text(
        json.dumps(build_answers(rerender_state.get("latest") or {})), encoding="utf-8"
    )
    reans_res = run_xpd(
        binary,
        [workflow, "create", "answer", run_id, str(answers_path), "--format", "json"],
        root,
        env,
    )
    if reans_res.returncode != 0:
        errors.append(
            f"{workflow} create re-answer failed ({reans_res.returncode}): {reans_res.stderr!r}"
        )
        return

    final_res = run_xpd(
        binary, [workflow, "create", "finish", run_id, "--format", "json"], root, env
    )
    if final_res.returncode != 0:
        errors.append(
            f"{workflow} create final finish failed ({final_res.returncode}): {final_res.stderr!r}"
        )
        return
    final_state = json.loads(final_res.stdout)
    if final_state.get("stage") != "complete":
        errors.append(
            f"{workflow} create final finish stage={final_state.get('stage')!r}, expected 'complete'"
        )


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git` and `xpd` runs of this check, even in temporary projects, would act
    on the repository being committed: from a worktree `git init` writes core.bare = true into
    its shared config.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> int:
    drop_git_environment()
    ensure_chart_env()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    errors: list[str] = []

    with tempfile.TemporaryDirectory(prefix="xpd-create-gate-") as tmp:
        root = pathlib.Path(tmp)
        subprocess.run(
            ["git", "init", "-q"],
            cwd=root,
            check=True,
            capture_output=True,
            text=True,
            timeout=10.0,
        )
        env = build_no_chrome_env(root)
        data_dir = root / "data"
        data_dir.mkdir()
        (data_dir / "revenue.csv").write_text(
            "region,revenue\nNorth,42.5\nSouth,28.1\nEast,35.4\nWest,19.8\n",
            encoding="utf-8",
        )

        charts_spec = {
            "name": "revenue_by_region",
            "message": "North earns more than twice the revenue of West",
            "task": "amounts",
            "form": "bar",
            "data": "data/revenue.csv",
            "columns": {"category": "region", "value": "revenue"},
            "labels": {"region": "Region", "revenue": "Revenue in million euro"},
            "source": "Source: finance ledger, 2026.",
            "output": "figures/revenue_by_region.py",
        }
        tables_spec = {
            "name": "revenue_table",
            "message": "North leads every region in annual revenue totals",
            "task": "tables",
            "form": "table",
            "data": "data/revenue.csv",
            "columns": {"rows": "region", "values": ["revenue"]},
            "labels": {"region": "Region", "revenue": "Revenue in million euro"},
            "source": "Source: finance ledger, 2026.",
            "output": "figures/revenue_table.py",
        }
        views_spec = {
            "name": "revenue_view",
            "message": "North leads annual revenue while West trails the group",
            "task": "layout-and-type",
            "form": "view",
            "data": "data/revenue.csv",
            "columns": {"category": "region", "value": "revenue"},
            "labels": {"region": "Region", "revenue": "Revenue in million euro"},
            "source": "Source: finance ledger, 2026.",
            "output": "figures/revenue_view.py",
        }

        run_workflow_lifecycle(
            binary, "charts", charts_spec, root, env, errors, full_recovery_checks=True
        )
        run_workflow_lifecycle(
            binary, "tables", tables_spec, root, env, errors, full_recovery_checks=False
        )
        run_workflow_lifecycle(
            binary, "views", views_spec, root, env, errors, full_recovery_checks=False
        )

    for error in errors:
        print(f"create runtime: {error}", file=sys.stderr)
    print(f"create runtime: charts + tables + views create lifecycles, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
