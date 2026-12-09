"""Fail when the homelab host that runs CI has drifted from the setup that keeps CI alive.

CI runs on the GitCafe runners github-runner-xpd and github-runner-xpd-2. Each is a systemd user
unit that starts at boot because the user lingers, and that restarts after a failure. A runner
tied to an agent's shell dies with that agent's session, which stopped both runners on
4 December. This check reads the host and changes nothing:

- A clean login shell finds exactly one `xpd`.
- Both runner units are enabled, active, and restart after a failure.
- The user lingers, so the units start at boot without a login.

Usage: check_host_supervision.py
"""

import getpass
import os
import subprocess
import sys
from pathlib import Path

from _gate_lib import drop_git_environment

UNITS = ("dev.mise.github-runner-xpd.service", "dev.mise.github-runner-xpd-2.service")
RESTARTS = ("always", "on-failure")


def output(*args: str, env: dict[str, str] | None = None) -> str:
    return subprocess.run(args, check=False, capture_output=True, text=True, env=env).stdout.strip()


def main() -> int:
    drop_git_environment()
    home = str(Path.home())
    login = output("env", "-i", f"HOME={home}", "bash", "-lc", "which -a xpd")
    found = list(dict.fromkeys(line.strip() for line in login.splitlines() if line.strip()))
    errors = []
    if len(found) != 1:
        errors.append(f"a clean login shell finds {len(found)} xpd: {', '.join(found) or 'none'}")
    env = {
        **os.environ,
        "XDG_RUNTIME_DIR": os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"),
    }
    for unit in UNITS:
        enabled = output("systemctl", "--user", "is-enabled", unit, env=env)
        if enabled != "enabled":
            errors.append(f"{unit} is {enabled or 'missing'}, expected enabled")
        state = output("systemctl", "--user", "show", unit, "-p", "ActiveState", "--value", env=env)
        if state != "active":
            errors.append(f"{unit} is {state or 'missing'}, expected active")
        restart = output("systemctl", "--user", "show", unit, "-p", "Restart", "--value", env=env)
        if restart not in RESTARTS:
            errors.append(f"{unit} restarts {restart or 'never'}, expected on-failure or always")
    linger = output("loginctl", "show-user", getpass.getuser(), "-p", "Linger", "--value")
    if linger != "yes":
        errors.append(f"user linger is {linger or 'unknown'}, so the runners do not start at boot")
    for error in errors:
        print(f"host supervision: {error}", file=sys.stderr)
    print(f"host supervision: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
