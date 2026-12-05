"""Check mise, npm, Cargo, and PyPI doctor tool pin freshness without silent skips.

Queries:
- `mise outdated --bump --local --json` for all pinned tools in `mise.toml`
- `npm outdated --prefix website --json` for website dependencies
- crates.io sparse index for direct crates in `Cargo.toml` vs `Cargo.lock`
- PyPI JSON API for `xpd doctor` tools (`ruff`, `ty`, `uv`, `pytest`)

Pass `--fail-on-outdated` to exit 1 when any pin lags upstream.
Pass `--upsert-issue` in scheduled CI to create or update one deduplicated tracking issue.
"""

# ruff: noqa: INP001, S310, S603, T201

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import tomllib
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[2]
ISSUE_TITLE = "[deps-audit] Upstream dependency and tool pin drift"
USER_AGENT = "xpd-deps-audit/1.0 (+https://git.cafe/dynd/xpd)"
STABLE_SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
PYTEST_RELEASE_RE = re.compile(r'pub const PYTEST_RELEASE: &str = "([^"]+)";')
CRATE_LEN_ONE = 1
CRATE_LEN_TWO = 2
CRATE_LEN_THREE = 3


class AuditError(RuntimeError):
    """Raised when an upstream freshness probe fails."""


def abort(message: str) -> NoReturn:
    """Fail the freshness audit loudly with a single searchable error string."""
    raise AuditError(message)


@dataclass(frozen=True)
class DriftItem:
    """One lagging dependency or tool pin."""

    source: str
    name: str
    current: str
    latest: str


def resolve_bin(name: str) -> str:
    """Resolve an executable from PATH or fail with an explicit error."""
    found = shutil.which(name)
    if not found:
        abort(f"required executable `{name}` is not on PATH")
    return found


def parse_semver(version: str) -> tuple[int, int, int] | None:
    """Return numeric `(major, minor, patch)` for stable semver strings."""
    match = STABLE_SEMVER_RE.match(version.strip())
    if not match:
        return None
    return (int(match.group(1)), int(match.group(2)), int(match.group(3)))


def fetch_text(url: str, *, timeout: int = 20) -> str:
    """Fetch one HTTPS endpoint and fail loudly on transport errors."""
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read().decode("utf-8")


def check_mise_outdated() -> list[DriftItem]:
    """Run `mise outdated --bump --local --json` and return every lagging tool."""
    proc = subprocess.run(
        [resolve_bin("mise"), "outdated", "--bump", "--local", "--json"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        abort(f"mise outdated failed: {detail}")
    raw = proc.stdout.strip()
    data = json.loads(raw) if raw else {}
    if not isinstance(data, dict):
        abort(f"unexpected mise outdated JSON payload: {type(data).__name__}")
    items: list[DriftItem] = []
    for name, info in sorted(data.items()):
        if not isinstance(info, dict):
            continue
        current = str(info.get("current") or info.get("requested") or "")
        latest = str(info.get("latest") or "")
        if current and latest and current != latest:
            items.append(DriftItem("mise", name, current, latest))
    return items


def check_npm_outdated() -> list[DriftItem]:
    """Run `npm outdated --prefix website --json` without suppressing real failures."""
    proc = subprocess.run(
        [resolve_bin("npm"), "outdated", "--prefix", "website", "--json"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode not in (0, 1):
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        abort(f"npm outdated failed: {detail}")
    raw = proc.stdout.strip()
    if proc.returncode == 1 and not raw:
        detail = proc.stderr.strip() or "exit 1 with empty JSON output"
        abort(f"npm outdated failed: {detail}")
    data = json.loads(raw) if raw else {}
    if not isinstance(data, dict):
        abort(f"unexpected npm outdated JSON payload: {type(data).__name__}")
    if "error" in data:
        err = data["error"]
        if isinstance(err, dict):
            detail = str(err.get("summary") or err.get("detail") or err)
        else:
            detail = str(err)
        abort(f"npm outdated returned registry/runtime error: {detail}")
    items: list[DriftItem] = []
    for name, info in sorted(data.items()):
        if not isinstance(info, dict):
            continue
        current = str(info.get("current") or info.get("wanted") or "")
        latest = str(info.get("latest") or "")
        if current and latest and current != latest:
            items.append(DriftItem("npm", name, current, latest))
    return items


def crates_index_url(name: str) -> str:
    """Compute the crates.io sparse index URL for one crate name."""
    lower = name.lower()
    length = len(lower)
    if length == CRATE_LEN_ONE:
        prefix = "1"
    elif length == CRATE_LEN_TWO:
        prefix = "2"
    elif length == CRATE_LEN_THREE:
        prefix = f"3/{lower[0]}"
    else:
        prefix = f"{lower[:2]}/{lower[2:4]}"
    return f"https://index.crates.io/{prefix}/{lower}"


def latest_crates_io_version(name: str) -> str:
    """Return the highest non-yanked stable semver from crates.io sparse index."""
    best_tuple: tuple[int, int, int] | None = None
    best_str = ""
    for raw_line in fetch_text(crates_index_url(name)).splitlines():
        stripped = raw_line.strip()
        if not stripped:
            continue
        entry = json.loads(stripped)
        if entry.get("yanked"):
            continue
        vers = str(entry.get("vers") or "")
        parsed = parse_semver(vers)
        if parsed is not None and (best_tuple is None or parsed > best_tuple):
            best_tuple = parsed
            best_str = vers
    if not best_str:
        abort(f"no stable non-yanked crates.io release found for `{name}`")
    return best_str


def check_cargo_direct_outdated() -> list[DriftItem]:
    """Compare direct `Cargo.toml` dependencies resolved in `Cargo.lock` against crates.io."""
    cargo_toml = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    direct_names: set[str] = set()
    for section in ("dependencies", "build-dependencies"):
        table = cargo_toml.get(section, {})
        if isinstance(table, dict):
            for key, spec in table.items():
                pkg = spec.get("package", key) if isinstance(spec, dict) else key
                direct_names.add(str(pkg))

    cargo_lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    locked: dict[str, list[str]] = {}
    for pkg in cargo_lock.get("package", []):
        name = str(pkg.get("name") or "")
        vers = str(pkg.get("version") or "")
        if name in direct_names and vers:
            locked.setdefault(name, []).append(vers)

    def current_for(name: str) -> str:
        versions = locked.get(name, [])
        if not versions:
            abort(f"Cargo.lock is missing `{name}`")
        parsed_pairs = [(parse_semver(v) or (0, 0, 0), v) for v in versions]
        return max(parsed_pairs)[1]

    sorted_names = sorted(direct_names)
    with ThreadPoolExecutor(max_workers=8) as pool:
        fetched = list(pool.map(latest_crates_io_version, sorted_names))
    latest_by_name = dict(zip(sorted_names, fetched, strict=True))

    items: list[DriftItem] = []
    for name in sorted_names:
        current = current_for(name)
        latest = latest_by_name[name]
        cur_t = parse_semver(current)
        lat_t = parse_semver(latest)
        if cur_t is not None and lat_t is not None and lat_t > cur_t:
            items.append(DriftItem("cargo", name, current, latest))
    return items


def doctor_tool_pins() -> dict[str, str]:
    """Read pinned `ruff`, `ty`, `uv` from `mise.toml` and `pytest` from `src/doctor/spec.rs`."""
    mise_data = tomllib.loads((ROOT / "mise.toml").read_text(encoding="utf-8"))
    tools = mise_data.get("tools", {})
    pins: dict[str, str] = {}
    for tool in ("ruff", "ty", "uv"):
        raw = tools.get(tool)
        if isinstance(raw, dict):
            raw = raw.get("version")
        if not isinstance(raw, str) or not raw:
            abort(f"mise.toml [tools] is missing `{tool}`")
        pins[tool] = raw
    spec_text = (ROOT / "src" / "doctor" / "spec.rs").read_text(encoding="utf-8")
    match = PYTEST_RELEASE_RE.search(spec_text)
    if not match:
        abort("src/doctor/spec.rs is missing `PYTEST_RELEASE`")
    pins["pytest"] = match.group(1)
    return pins


def check_pypi_doctor_tools() -> list[DriftItem]:
    """Compare pinned `xpd doctor` tool releases against latest PyPI releases."""
    pins = doctor_tool_pins()
    names = sorted(pins)

    def fetch_latest(pkg: str) -> str:
        payload = json.loads(fetch_text(f"https://pypi.org/pypi/{pkg}/json"))
        version = str(payload.get("info", {}).get("version") or "")
        if not version:
            abort(f"no stable release found on PyPI for `{pkg}`")
        return version

    with ThreadPoolExecutor(max_workers=4) as pool:
        latest_by_name = dict(zip(names, pool.map(fetch_latest, names), strict=True))

    return [
        DriftItem("pypi-doctor", name, pins[name], latest_by_name[name])
        for name in names
        if pins[name] != latest_by_name[name]
    ]


def render_issue_body(items: list[DriftItem]) -> str:
    """Format lagging items into one deterministic Markdown tracking issue body."""
    sections = (
        ("mise", "mise.toml toolchain pins"),
        ("pypi-doctor", "xpd doctor PyPI pins"),
        ("npm", "website npm packages"),
        ("cargo", "Cargo.toml direct crates"),
    )
    lines = [
        "Automated weekly dependency and tool audit from `.github/workflows/deps-audit.yml`.",
        "",
    ]
    for source_key, heading in sections:
        group = [item for item in items if item.source == source_key]
        if not group:
            continue
        lines.extend(
            [
                f"## {heading} ({len(group)})",
                "",
                "| Package | Current | Latest |",
                "| --- | --- | --- |",
                *(f"| `{item.name}` | `{item.current}` | `{item.latest}` |" for item in group),
                "",
            ]
        )
    lines.append(
        "Updated automatically by `python3 .github/scripts/check_deps_freshness.py --upsert-issue`."
    )
    return "\n".join(lines) + "\n"


def run_cafe(args: list[str]) -> str:
    """Invoke `cafe` non-interactively and fail loudly on non-zero exit."""
    cmd = [resolve_bin("cafe"), *args, "--no-input", "--no-update-check"]
    proc = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip() or f"exit {proc.returncode}"
        abort(f"{' '.join(cmd)} failed: {detail}")
    return proc.stdout


def find_open_tracking_issue(*, repo_flags: list[str]) -> dict[str, object] | None:
    """Paginate open GitCafe issues until the deduplicated tracking issue is found."""
    cursor: str | None = None
    while True:
        cmd = ["issue", "list", *repo_flags, "--state", "open", "--limit", "50", "--format", "json"]
        if cursor:
            cmd.extend(["--cursor", cursor])
        payload = json.loads(run_cafe(cmd))
        data = payload.get("data", {})
        for issue in data.get("items", []):
            if issue.get("title") != ISSUE_TITLE:
                continue
            if issue.get("closedAt") is not None:
                continue
            if issue.get("stateType") in {"completed", "canceled"}:
                continue
            return issue
        next_cursor = data.get("page", {}).get("next")
        if not isinstance(next_cursor, str) or not next_cursor:
            return None
        cursor = next_cursor


def upsert_tracking_issue(items: list[DriftItem], *, repo: str | None = None) -> str:
    """Create, update, or close the single deduplicated GitCafe freshness tracking issue."""
    repo_flags = ["-R", repo] if repo else []
    existing = find_open_tracking_issue(repo_flags=repo_flags)

    if not items:
        if existing is not None:
            number = str(existing["number"])
            run_cafe(["issue", "close", number, *repo_flags])
            return f"closed #{number} (0 lagging items)"
        return "no open tracking issue and 0 lagging items"

    body = render_issue_body(items)
    if existing is not None:
        number = str(existing["number"])
        if str(existing.get("description") or "").strip() == body.strip():
            return f"unchanged #{number} ({len(items)} lagging items)"
        run_cafe(["issue", "edit", number, *repo_flags, "--body", body])
        return f"updated #{number} ({len(items)} lagging items)"

    created = run_cafe(
        [
            "issue",
            "create",
            *repo_flags,
            "--title",
            ISSUE_TITLE,
            "--body",
            body,
            "--state",
            "triage",
            "--format",
            "json",
        ]
    )
    created_data = json.loads(created).get("data", {})
    number = created_data.get("number", "?")
    return f"created #{number} ({len(items)} lagging items)"


def main() -> int:
    """Run all freshness checks, emit structured output, and optionally upsert a GitCafe issue."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="Emit structured JSON report.")
    parser.add_argument(
        "--fail-on-outdated",
        action="store_true",
        help="Exit 1 when any dependency or tool pin lags upstream.",
    )
    parser.add_argument(
        "--upsert-issue",
        action="store_true",
        help="Create, update, or close the deduplicated GitCafe tracking issue.",
    )
    parser.add_argument(
        "--repo",
        default=None,
        help="Optional GitCafe owner/repo override for `cafe`.",
    )
    args = parser.parse_args()

    items: list[DriftItem] = []
    items.extend(check_mise_outdated())
    items.extend(check_pypi_doctor_tools())
    items.extend(check_npm_outdated())
    items.extend(check_cargo_direct_outdated())

    issue_status: str | None = None
    if args.upsert_issue:
        issue_status = upsert_tracking_issue(items, repo=args.repo)

    by_source = {
        source: [asdict(item) for item in items if item.source == source]
        for source in ("mise", "pypi-doctor", "npm", "cargo")
    }
    if args.json:
        report = {
            "total_outdated": len(items),
            "counts": {source: len(group) for source, group in by_source.items()},
            "outdated": by_source,
            "issue_status": issue_status,
        }
        print(json.dumps(report, indent=2))
    else:
        for source, group in by_source.items():
            print(f"{source}: {len(group)} outdated")
            for entry in group:
                print(f"  - {entry['name']}: {entry['current']} -> {entry['latest']}")
        if issue_status:
            print(f"tracking issue: {issue_status}")

    if args.fail_on_outdated and items:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
