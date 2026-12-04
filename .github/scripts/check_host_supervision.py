"""Fail when the homelab host that runs CI has drifted from the setup that keeps CI alive.

CI runs on the GitCafe runners github-runner-xpd and github-runner-xpd-2, which the pitchfork
supervisor starts at boot. On 4 December a supervisor started from an agent's shell replaced
the one systemd runs, died with that agent's session, and left both runners stopped. This
check reads the host and changes nothing:

- A clean login shell finds exactly one `xpd`.
- Exactly one supervisor runs, in the cgroup of `dev.mise.pitchfork.service`, the unit
  restarts after any exit, and pitchfork clients may not start a supervisor of their own.
- Both runners are running.

Usage: check_host_supervision.py
"""

# ruff: noqa: INP001, S603, S607, T201

import os
import shutil
import subprocess
import sys
from pathlib import Path

UNIT = "dev.mise.pitchfork.service"
RUNNERS = ("github-runner-xpd", "github-runner-xpd-2")


def output(*args: str) -> str:
    return subprocess.run(args, check=False, capture_output=True, text=True).stdout


def pitchfork() -> str:
    return shutil.which("pitchfork") or str(Path.home() / ".local/share/mise/shims/pitchfork")


def supervisor_cgroups() -> list[str]:
    """The cgroup of every running pitchfork supervisor."""
    cgroups = []
    for line in output("ps", "-C", "pitchfork", "-o", "pid=,args=").splitlines():
        pid, _, args = line.strip().partition(" ")
        if "supervisor run" in args:
            cgroups.append(Path(f"/proc/{pid}/cgroup").read_text(encoding="utf-8").strip())
    return cgroups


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
    home = str(Path.home())
    login = output("env", "-i", f"HOME={home}", "bash", "-lc", "which -a xpd")
    found = [line for line in login.splitlines() if line.strip()]
    errors = []
    if len(found) != 1:
        errors.append(f"a clean login shell finds {len(found)} xpd: {', '.join(found) or 'none'}")
    cgroups = supervisor_cgroups()
    if len(cgroups) != 1 or UNIT not in cgroups[0]:
        errors.append(
            f"{len(cgroups)} pitchfork supervisors run, expected exactly one under {UNIT}: "
            + ", ".join(cgroup.rsplit("/", 1)[-1] for cgroup in cgroups)
        )
    env = {
        **os.environ,
        "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"),
    }
    restart = subprocess.run(
        ["systemctl", "--user", "show", UNIT, "-p", "Restart", "--value"],
        check=False,
        capture_output=True,
        text=True,
        env=env,
    ).stdout.strip()
    if restart != "always":
        errors.append(f"{UNIT} restarts {restart or 'never'}, expected always")
    auto_start = output(pitchfork(), "settings", "get", "supervisor.auto_start").strip()
    if auto_start != "false":
        errors.append(
            f"pitchfork clients may start a supervisor (auto_start = {auto_start or '?'})"
        )
    listed = {
        fields[0].removeprefix("global/"): fields[1]
        for fields in (line.split() for line in output(pitchfork(), "list").splitlines())
        if len(fields) > 1
    }
    errors.extend(
        f"{runner} is {listed.get(runner, 'missing')}, expected running"
        for runner in RUNNERS
        if listed.get(runner) != "running"
    )
    for error in errors:
        print(f"host supervision: {error}", file=sys.stderr)
    print(f"host supervision: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
