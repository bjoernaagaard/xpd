"""Exercise the differential harness on disposable repositories only."""

import os
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from _gate_lib import ROOT, git, write


def main():
    script = ROOT / "tools/stress-monoliths.py"
    stress = runpy.run_path(str(script))
    problems = []
    for mode in ("static", "behavioral"):
        for args in (["--repos"], ["--threads", "0", "--repos"], ["--threads", "-1", "--repos"]):
            result = subprocess.run(
                [sys.executable, script, mode, "--skip-build", "--verify-zero", *args],
                capture_output=True,
                check=False,
            )
            if result.returncode != 2:
                problems.append(f"accepted empty {mode} {args}")
    for key in ("CARGO_BUILD_JOBS", "CMAKE_BUILD_PARALLEL_LEVEL", "RAYON_NUM_THREADS"):
        for inherited, expected in (("1", "1"), ("20", "2")):
            os.environ[key] = inherited
            if stress["capped_env"](2)[key] != expected:
                problems.append(f"bad cap {key} {inherited}")
    with tempfile.TemporaryDirectory() as td:
        repo = Path(td)
        git(repo, "init", "-q")
        write(repo / "module.py", "value = 1\n")
        write(
            repo / "test_case.py",
            "import pytest\n@pytest.mark.parametrize('x', ['a b', 'a c'])\ndef test_ok(x): assert x\ndef test_known(): assert False\n",
        )
        git(repo, "add", ".")
        git(repo, "commit", "-qm", "fixture")
        write(repo / "module.py", "value = 2\n")
        write(repo / "sentinel", "keep")
        cmd = stress["pytest_base_cmd"](Path(sys.executable), 1, ["test_case.py"])
        target = stress["BehavioralTarget"]("fixture", repo, ["module.py"], cmd)
        result = stress["run_repo_behavioral"](Path(sys.argv[1]).absolute(), target, 1)
        if result["baseline_passed"] != 2 or result["regressions"]:
            problems.append("lost parameter identity")
        if not (repo / "sentinel").exists() or (repo / "module.py").read_text() != "value = 2\n":
            problems.append("modified original")
        for source in ("def test_bad(: pass", "", "def test_failed(): assert False"):
            write(repo / "test_case.py", source)
            try:
                stress["run_repo_behavioral"](Path(sys.argv[1]).absolute(), target, 1)
            except (ValueError, RuntimeError):
                continue
            problems.append(f"accepted invalid baseline {source!r}")
        write(
            repo / "test_case.py",
            "from pathlib import Path\ndef test_first():\n p=Path('seen')\n assert not p.exists()\n p.touch()\n",
        )
        result = stress["run_repo_behavioral"](Path(sys.argv[1]).absolute(), target, 1)
        if result["regressions"] != 1:
            problems.append("missed loss of passing test")
        for name in ("false", "true", "echo"):
            executable = shutil.which(name)
            if executable is None:
                problems.append(f"missing {name} executable")
                continue
            try:
                stress["run_repo_behavioral"](Path(executable), target, 1)
            except (ValueError, RuntimeError):
                continue
            problems.append(f"accepted invalid scanner {executable}")
    if problems:
        sys.exit("stress contract: " + ", ".join(problems))


if __name__ == "__main__":
    main()
