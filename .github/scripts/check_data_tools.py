"""Verify `xpd equiv` across data edge cases (NaN, tz, empty, mixed, formats)."""

import concurrent.futures
import json
import os
import pathlib
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]


def ensure_data_env() -> None:
    try:
        import pandas
        import pyarrow

        _ = (pandas, pyarrow)
        return
    except ImportError:
        pass
    if os.environ.get("XPD_DATA_GATE_REEXEC") == "1":
        print("data tools: pandas/pyarrow unavailable after uv re-exec", file=sys.stderr)
        sys.exit(2)
    env = os.environ.copy()
    env["XPD_DATA_GATE_REEXEC"] = "1"
    cmd = [
        "uv",
        "run",
        "--no-project",
        "--with",
        "pandas",
        "--with",
        "pyarrow",
        "python",
        str(pathlib.Path(__file__).resolve()),
        *sys.argv[1:],
    ]
    res = subprocess.run(cmd, env=env, check=False)
    sys.exit(res.returncode)


def run_xpd(binary: str, args: list[str], cwd: pathlib.Path) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    bin_dir = str(pathlib.Path(sys.executable).resolve().parent)
    env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
    return subprocess.run(
        [binary, *args],
        cwd=cwd,
        env=env,
        capture_output=True,
        text=True,
        timeout=30.0,
        check=False,
    )


def check_equiv(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    cases: list[tuple[str, str, str, bool]] = [
        (
            "nan-tz-mixed-equal",
            "import numpy as np, pandas as pd\n"
            "result = pd.DataFrame({\n"
            "    'all_nan': [np.nan, np.nan],\n"
            "    'ts': pd.to_datetime(['2025-01-01T00:00:00Z', '2025-01-02T00:00:00Z'], utc=True),\n"
            "    'mixed': ['a', 1],\n"
            "    'val': [1.0, 2.0],\n"
            "})\n",
            "import numpy as np, pandas as pd\n"
            "result = pd.DataFrame({\n"
            "    'all_nan': [float('nan'), float('nan')],\n"
            "    'ts': pd.to_datetime(['2025-01-01T00:00:00Z', '2025-01-02T00:00:00Z'], utc=True),\n"
            "    'mixed': ['a', 1],\n"
            "    'val': [1.0 + 1e-12, 2.0],\n"
            "})\n",
            True,
        ),
        (
            "empty-equal",
            "import pandas as pd\nresult = pd.DataFrame({'a': pd.Series([], dtype='float64')})\n",
            "import pandas as pd\nresult = pd.DataFrame({'a': pd.Series([], dtype='float64')})\n",
            True,
        ),
        (
            "subtle-float-mismatch",
            "import pandas as pd\nresult = pd.DataFrame({'v': [1.0, 2.0]})\n",
            "import pandas as pd\nresult = pd.DataFrame({'v': [1.001, 2.0]})\n",
            False,
        ),
        (
            "index-mismatch",
            "import pandas as pd\nresult = pd.DataFrame({'v': [1, 2]}, index=[0, 1])\n",
            "import pandas as pd\nresult = pd.DataFrame({'v': [1, 2]}, index=[10, 20])\n",
            False,
        ),
        (
            "nan-vs-zero-mismatch",
            "import numpy as np, pandas as pd\nresult = pd.DataFrame({'v': [np.nan, np.nan]})\n",
            "import pandas as pd\nresult = pd.DataFrame({'v': [0.0, 0.0]})\n",
            False,
        ),
        (
            "tz-aware-vs-naive-mismatch",
            "import pandas as pd\nresult = pd.DataFrame({'ts': pd.to_datetime(['2025-01-01'], utc=True)})\n",
            "import pandas as pd\nresult = pd.DataFrame({'ts': pd.to_datetime(['2025-01-01'])})\n",
            False,
        ),
        (
            "empty-column-mismatch",
            "import pandas as pd\nresult = pd.DataFrame({'a': pd.Series([], dtype='float64')})\n",
            "import pandas as pd\nresult = pd.DataFrame({'b': pd.Series([], dtype='float64')})\n",
            False,
        ),
    ]

    def run_one_equiv(item: tuple[str, str, str, bool]) -> list[str]:
        name, src_a, src_b, expected_eq = item
        local_errors: list[str] = []
        a = root / f"{name}_a.py"
        b = root / f"{name}_b.py"
        a.write_text(src_a, encoding="utf-8")
        b.write_text(src_b, encoding="utf-8")
        res = run_xpd(binary, ["equiv", str(a), str(b)], root)
        expected_rc = 0 if expected_eq else 1
        if res.returncode != expected_rc:
            local_errors.append(
                f"`xpd equiv` ({name}) exited {res.returncode}, expected {expected_rc}: stdout={res.stdout!r} stderr={res.stderr!r}"
            )
            return local_errors
        try:
            payload = json.loads(res.stdout)
        except json.JSONDecodeError as exc:
            local_errors.append(f"`xpd equiv` ({name}) invalid JSON: {exc}; stdout={res.stdout!r}")
            return local_errors
        if payload.get("equivalent") is not expected_eq:
            local_errors.append(
                f"`xpd equiv` ({name}) returned equivalent={payload.get('equivalent')!r}, expected {expected_eq!r}"
            )
        return local_errors

    with concurrent.futures.ThreadPoolExecutor(max_workers=7) as pool:
        for local_errors in pool.map(run_one_equiv, cases):
            errors.extend(local_errors)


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
    ensure_data_env()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    errors: list[str] = []
    with tempfile.TemporaryDirectory(prefix="xpd-data-gate-") as tmp:
        root = pathlib.Path(tmp)
        check_equiv(binary, root, errors)
    for error in errors:
        print(f"data tools: {error}", file=sys.stderr)
    print(f"data tools: equiv (7 cases), {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
