"""Fail when `xpd animate` starts work it cannot finish or keeps state it cannot hold.

The check runs `xpd animate` in a throwaway project with its own `XDG_STATE_HOME`. ManimGX is
not needed: a scene that fails to import still makes a run whose preview failed.

- `start` with a missing scene file, or with a file that defines no such scene class, exits
  non-zero and writes no run database.
- `resume` after the frozen scene of the revision was deleted exits non-zero, names the
  missing scene, and schedules no render.
- Two revisions with review notes of 120 KiB each survive `revise` and `status`, which needs
  the paged state, and `status` lists all three revisions.
- A renderer error of 200 KB is kept to at most 8 KiB in the state.

Usage: check_animate_preflight.py XPD
"""

# ruff: noqa: INP001, S603, T201

import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

FAILING_SCENE = """\
raise RuntimeError("{message}")


class Demo:
    pass
"""
NOTE_BYTES = 120 * 1024
ERROR_BYTES = 200_000
KEPT_ERROR_BYTES = 8 * 1024 + 512


class Project:
    def __init__(self, xpd: str, root: Path) -> None:
        self.xpd = xpd
        self.root = root / "project"
        self.state = root / "state"
        self.root.mkdir()
        self.state.mkdir()
        self.env = {**os.environ, "XDG_STATE_HOME": str(self.state)}

    def animate(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [self.xpd, "animate", *args],
            cwd=self.root,
            env=self.env,
            check=False,
            capture_output=True,
            text=True,
            timeout=300,
        )

    def stores(self) -> list[Path]:
        return sorted(self.state.rglob("*.sqlite"))

    def scheduled_renders(self, store: Path) -> int:
        copy = store.with_name("copy.sqlite3")
        shutil.copy(store, copy)
        for suffix in ["-wal", "-shm"]:
            if Path(f"{store}{suffix}").exists():
                shutil.copy(f"{store}{suffix}", f"{copy}{suffix}")
        with sqlite3.connect(copy) as db:
            (count,) = db.execute(
                "select count(*) from history where event_type = 'ActivityScheduled'"
            ).fetchone()
        return count


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git init`, `git commit` and `xpd` runs in the temporary repositories
    of this check would act on the repository being committed: `git init` writes
    core.bare = true into its shared config, and fixture commits land on its branch.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> int:
    drop_git_environment()
    xpd = str(Path(sys.argv[1]).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-animate-preflight-") as tmp:
        project = Project(xpd, Path(tmp))
        missing = project.animate("start", "missing.py", "Demo")
        if missing.returncode == 0 or project.stores():
            errors.append("start with a missing scene file wrote a run database or exited 0")
        (project.root / "scene.py").write_text("class Other:\n    pass\n", encoding="utf-8")
        no_class = project.animate("start", "scene.py", "Demo")
        if no_class.returncode == 0 or project.stores():
            errors.append("start with no class Demo wrote a run database or exited 0")
        elif "defines no class Demo" not in no_class.stderr:
            errors.append(f"start with no class Demo did not name it: {no_class.stderr[-300:]}")

        message = "x" * ERROR_BYTES
        (project.root / "scene.py").write_text(
            FAILING_SCENE.format(message=message), encoding="utf-8"
        )
        started = project.animate("start", "scene.py", "Demo", "--json")
        try:
            run = json.loads(started.stdout)
        except json.JSONDecodeError:
            errors.append(f"start printed no run: {started.stderr[-300:]}")
            run = None
        if run is not None:
            if len((run.get("error") or "").encode()) > KEPT_ERROR_BYTES:
                errors.append(f"a renderer error of {ERROR_BYTES} bytes was kept whole")
            notes = [letter * NOTE_BYTES for letter in "nm"]
            for revision, note in enumerate(notes, start=1):
                project.animate("revise", run["run"], "--revision", str(revision), "--note", note)
            status = project.animate("status", run["run"], "--json")
            try:
                shown = json.loads(status.stdout)
            except json.JSONDecodeError:
                shown = {}
                errors.append(f"status after long notes failed: {status.stderr[-300:]}")
            revisions = [scene["revision"] for scene in shown.get("history", [])]
            if revisions != [1, 2, 3]:
                errors.append(f"status lists revisions {revisions}, expected [1, 2, 3]")
            kept = [scene.get("note") or "" for scene in shown.get("history", [])]
            if not all(note in kept for note in notes):
                errors.append("the 120 KiB review notes did not survive revise and status")
            shutil.rmtree(project.root / ".xpd-animate" / "snapshots")
            store = project.stores()[0]
            before = project.scheduled_renders(store)
            resumed = project.animate("resume", run["run"])
            after = project.scheduled_renders(store)
            if resumed.returncode == 0 or after != before:
                errors.append(
                    f"resume without the frozen scene exited {resumed.returncode} and "
                    f"scheduled {after - before} renders"
                )
            elif "frozen scene" not in resumed.stderr:
                errors.append(f"resume did not name the missing scene: {resumed.stderr[-300:]}")
    for error in errors:
        print(f"animate preflight: {error}", file=sys.stderr)
    print(f"animate preflight: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
