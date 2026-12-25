"""Check which locked version `check_deps_freshness.py` reports for each direct crate.

A direct crate is current at the version a workspace crate resolves to, never at a newer copy
that only a transitive dependency pulls in. Each row is a named `cargo metadata` boundary.

Usage: check_deps_freshness_cases.py
"""

import json
import sys
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_deps_freshness
from check_deps_freshness import (
    ISSUE_TITLE,
    DriftItem,
    direct_crate_versions,
    parse_created_issue_number,
    render_issue_body,
    upsert_tracking_issue,
)

ROOT_ID = "path+file:///work/app#app@1.0.0"


def registry(name, version):
    return f"registry+https://github.com/rust-lang/crates.io-index#{name}@{version}"


def metadata(direct, transitive=(), members=()):
    """Build a `cargo metadata` payload: `direct` holds (extern name, package, version, kinds).

    The root depends on each crate of `members`, which holds (name, its own `direct` crates).
    """
    packages = []
    nodes = []
    workspace = [(ROOT_ID, "app", direct)]
    workspace += [
        (f"path+file:///work/app/crates/{name}#0.0.0", name, own) for name, own in members
    ]
    for member, member_name, crates in workspace:
        packages.append({"id": member, "name": member_name, "version": "0.0.0"})
        deps = []
        for extern, name, version, kinds in crates:
            packages.append({"id": registry(name, version), "name": name, "version": version})
            deps.append(
                {
                    "name": extern,
                    "pkg": registry(name, version),
                    "dep_kinds": [{"kind": kind, "target": None} for kind in kinds],
                }
            )
        nodes.append({"id": member, "deps": deps})
    nodes[0]["deps"] += [
        {"name": name, "pkg": member, "dep_kinds": [{"kind": None, "target": None}]}
        for member, name, _ in workspace[1:]
    ]
    for parent, name, version in transitive:
        packages.append({"id": registry(name, version), "name": name, "version": version})
        nodes.append(
            {
                "id": registry(*parent),
                "deps": [
                    {
                        "name": name.replace("-", "_"),
                        "pkg": registry(name, version),
                        "dep_kinds": [{"kind": None, "target": None}],
                    }
                ],
            }
        )
    return {
        "packages": packages,
        "workspace_members": [member for member, _, _ in workspace],
        "resolve": {"root": ROOT_ID, "nodes": nodes},
    }


CASES = [
    (
        "direct older copy beside a newer transitive copy",
        metadata(
            [("sha2", "sha2", "0.10.9", [None]), ("rmcp", "rmcp", "3.12.1", [None])],
            [(("rmcp", "3.12.1"), "sha2", "0.11.3")],
        ),
        {"sha2": "0.10.9", "rmcp": "3.12.1"},
    ),
    (
        "single locked copy",
        metadata([("serde", "serde", "1.0.230", [None])]),
        {"serde": "1.0.230"},
    ),
    (
        "hyphenated crate keeps its package name",
        metadata([("serde_saphyr", "serde-saphyr", "3.0.0", [None])]),
        {"serde-saphyr": "3.0.0"},
    ),
    (
        "build dependency counts as direct",
        metadata([("anyhow", "anyhow", "1.0.105", ["build"])]),
        {"anyhow": "1.0.105"},
    ),
    (
        "dev-only dependency is not direct",
        metadata([("tempfile", "tempfile", "3.27.0", ["dev"])]),
        {},
    ),
    (
        "crates of other workspace members count, the members themselves do not",
        metadata(
            [("serde", "serde", "1.0.230", [None])],
            members=[("app_db", [("salsa", "salsa", "0.29.0", [None])])],
        ),
        {"serde": "1.0.230", "salsa": "0.29.0"},
    ),
]


def check_gh_issue_upsert() -> list[str]:
    failures: list[str] = []
    item = DriftItem("cargo", "serde", "1.0.230", "1.0.231")
    body = render_issue_body([item])

    if parse_created_issue_number("https://github.com/bjoernaagaard/xpd/issues/142\n") != "142":
        failures.append("parse_created_issue_number failed on GitHub issue URL")

    calls: list[list[str]] = []

    def fake_create(args: list[str]) -> str:
        calls.append(args)
        if args[:2] == ["issue", "list"]:
            return "[]"
        return "https://github.com/bjoernaagaard/xpd/issues/42\n"

    with patch.object(check_deps_freshness, "run_gh", side_effect=fake_create):
        status = upsert_tracking_issue([item], repo="bjoernaagaard/xpd")
    if status != "created #42 (1 lagging items)":
        failures.append(f"create status mismatch: {status}")
    if len(calls) != 2 or calls[1][:4] != ["issue", "create", "-R", "bjoernaagaard/xpd"]:
        failures.append(f"unexpected create calls: {calls}")

    existing_payload = json.dumps(
        [{"number": 42, "title": ISSUE_TITLE, "body": body, "state": "OPEN"}]
    )
    calls.clear()

    def fake_unchanged(args: list[str]) -> str:
        calls.append(args)
        return existing_payload

    with patch.object(check_deps_freshness, "run_gh", side_effect=fake_unchanged):
        status = upsert_tracking_issue([item])
    if status != "unchanged #42 (1 lagging items)" or len(calls) != 1:
        failures.append(f"unchanged mismatch: status={status!r}, calls={calls}")

    stale_payload = json.dumps(
        [{"number": 42, "title": ISSUE_TITLE, "body": "old body", "state": "OPEN"}]
    )
    calls.clear()

    def fake_update(args: list[str]) -> str:
        calls.append(args)
        return stale_payload if args[:2] == ["issue", "list"] else ""

    with patch.object(check_deps_freshness, "run_gh", side_effect=fake_update):
        status = upsert_tracking_issue([item], repo="bjoernaagaard/xpd")
    if status != "updated #42 (1 lagging items)" or calls[1][:5] != [
        "issue",
        "edit",
        "42",
        "-R",
        "bjoernaagaard/xpd",
    ]:
        failures.append(f"update mismatch: status={status!r}, calls={calls}")

    calls.clear()
    with patch.object(check_deps_freshness, "run_gh", side_effect=fake_update):
        status = upsert_tracking_issue([], repo="bjoernaagaard/xpd")
    if status != "closed #42 (0 lagging items)" or calls[1] != [
        "issue",
        "close",
        "42",
        "-R",
        "bjoernaagaard/xpd",
    ]:
        failures.append(f"close mismatch: status={status!r}, calls={calls}")

    return failures


def main() -> int:
    failures = 0
    for name, payload, expected in CASES:
        actual = direct_crate_versions(payload)
        if actual != expected:
            failures += 1
            print(f"FAIL {name}: expected {expected}, got {actual}", file=sys.stderr)
    gh_failures = check_gh_issue_upsert()
    for failure in gh_failures:
        failures += 1
        print(f"FAIL {failure}", file=sys.stderr)
    print(f"deps freshness cases: {len(CASES)} rows + gh upsert checks, {failures} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
