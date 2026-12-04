"""Verify `xpd profile` and `xpd equiv` across data edge cases (NaN, tz, empty, mixed, formats)."""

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


def check_profile(binary: str, root: pathlib.Path, errors: list[str]) -> None:
    import numpy as np
    import pandas as pd

    df = pd.DataFrame(
        {
            "all_nan": [np.nan, np.nan, np.nan],
            "ts_utc": pd.to_datetime(
                ["2025-01-01T00:00:00Z", "2025-01-02T00:00:00Z", "2025-01-03T00:00:00Z"],
                utc=True,
            ),
            "mixed": ["alpha", "42", None],
            "metric": [1.5, np.nan, 3.5],
        }
    )
    empty_df = pd.DataFrame(
        {
            "all_nan": pd.Series([], dtype="float64"),
            "ts_utc": pd.Series([], dtype="datetime64[ns, UTC]"),
            "mixed": pd.Series([], dtype="object"),
        }
    )

    csv_path = root / "edge.csv"
    pq_path = root / "edge.parquet"
    json_path = root / "edge.json"
    empty_csv = root / "empty.csv"
    empty_pq = root / "empty.parquet"
    empty_json = root / "empty.json"

    df.to_csv(csv_path, index=False)
    df.to_parquet(pq_path, index=False)
    df.to_json(json_path, orient="records", date_format="iso")
    empty_df.to_csv(empty_csv, index=False)
    empty_df.to_parquet(empty_pq, index=False)
    empty_df.to_json(empty_json, orient="records", date_format="iso")

    def run_one_profile(item: tuple[pathlib.Path, int]) -> list[str]:
        path, expected_rows = item
        local_errors: list[str] = []
        res = run_xpd(binary, ["profile", str(path)], root)
        if res.returncode != 0:
            local_errors.append(
                f"`xpd profile {path.name}` exited {res.returncode}: stdout={res.stdout!r} stderr={res.stderr!r}"
            )
            return local_errors
        try:
            data = json.loads(res.stdout)
        except json.JSONDecodeError as exc:
            local_errors.append(
                f"`xpd profile {path.name}` invalid JSON: {exc}; stdout={res.stdout!r}"
            )
            return local_errors
        if data.get("rows") != expected_rows:
            local_errors.append(
                f"`xpd profile {path.name}` reported rows={data.get('rows')!r}, expected {expected_rows}"
            )
        cols = {c["column"]: c for c in data.get("columns", [])}
        if expected_rows > 0:
            for col_name in ("all_nan", "ts_utc", "mixed", "metric"):
                if col_name not in cols:
                    local_errors.append(f"`xpd profile {path.name}` missing `{col_name}` column")
            if "all_nan" in cols and (
                cols["all_nan"].get("nulls") != 3 or cols["all_nan"].get("unique") != 0
            ):
                local_errors.append(
                    f"`xpd profile {path.name}` unexpected all_nan stats: {cols['all_nan']}"
                )
            if "ts_utc" in cols:
                if cols["ts_utc"].get("nulls") != 0 or cols["ts_utc"].get("unique") != 3:
                    local_errors.append(
                        f"`xpd profile {path.name}` unexpected ts_utc stats: {cols['ts_utc']}"
                    )
                if path.suffix == ".parquet" and "UTC" not in str(cols["ts_utc"].get("dtype", "")):
                    local_errors.append(
                        f"`xpd profile {path.name}` lost tz-aware dtype: {cols['ts_utc']}"
                    )
            if "mixed" in cols and (
                cols["mixed"].get("nulls") != 1 or cols["mixed"].get("unique") != 2
            ):
                local_errors.append(
                    f"`xpd profile {path.name}` unexpected mixed stats: {cols['mixed']}"
                )
            if "metric" in cols and (
                cols["metric"].get("nulls") != 1 or cols["metric"].get("unique") != 2
            ):
                local_errors.append(
                    f"`xpd profile {path.name}` unexpected metric stats: {cols['metric']}"
                )
        elif path.suffix in (".parquet", ".csv"):
            for col_name in ("all_nan", "ts_utc", "mixed"):
                if col_name not in cols:
                    local_errors.append(
                        f"`xpd profile {path.name}` empty schema missing `{col_name}` column"
                    )
                elif cols[col_name].get("nulls") != 0:
                    local_errors.append(
                        f"`xpd profile {path.name}` empty column `{col_name}` had nonzero nulls: {cols[col_name]}"
                    )
            if (
                path.suffix == ".parquet"
                and "ts_utc" in cols
                and "UTC" not in str(cols["ts_utc"].get("dtype", ""))
            ):
                local_errors.append(
                    f"`xpd profile {path.name}` empty Parquet lost tz-aware dtype: {cols['ts_utc']}"
                )
        return local_errors

    profile_cases = [
        (csv_path, 3),
        (pq_path, 3),
        (json_path, 3),
        (empty_csv, 0),
        (empty_pq, 0),
        (empty_json, 0),
    ]
    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
        for local_errors in pool.map(run_one_profile, profile_cases):
            errors.extend(local_errors)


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
        check_profile(binary, root, errors)
        check_equiv(binary, root, errors)
    for error in errors:
        print(f"data tools: {error}", file=sys.stderr)
    print(f"data tools: profile (6 fixtures) + equiv (7 cases), {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
