"""Black-box TDD verifier for xpd optimize pytest capture slices (S02-S24).

Usage:
    check_pytest_capture_tdd.py --binary /abs/path/to/xpd --input-dir /abs/path/to/v1
        [--filter S02,S03] [--receipt-dir /abs/path/to/receipts]
"""

# ruff: noqa: INP001, S603, S607, T201

from __future__ import annotations

import argparse
import collections
import hashlib
import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

REV_A = "1" * 40
REV_B = "2" * 40


class SliceAssertionError(AssertionError):
    """Raised when a slice's behavioral oracle does not match."""


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def init_git_project(project: Path, files: dict[str, str]) -> str:
    project.mkdir(parents=True, exist_ok=True)
    for rel, text in files.items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    for args in [
        ["init", "-q"],
        ["add", "-A"],
        ["commit", "-q", "--no-gpg-sign", "-m", "initial"],
    ]:
        subprocess.run(
            ["git", "-c", "user.name=tdd", "-c", "user.email=tdd@example.invalid", *args],
            cwd=project,
            check=True,
            capture_output=True,
            text=True,
        )
    return subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=project, text=True
    ).strip()


def run_xpd(
    binary: Path,
    args: list[str],
    cwd: Path,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    clean_env = {k: v for k, v in (env or os.environ).items() if not k.startswith("GIT_")}
    return subprocess.run(
        [str(binary), *args],
        cwd=cwd,
        env=clean_env,
        check=False,
        capture_output=True,
        text=True,
    )


def write_manifest(
    folder: Path,
    revision: str,
    mode: str,
    junit_name: str,
    junit_bytes: bytes,
    *,
    log_name: str | None = None,
    log_bytes: bytes | None = None,
    junit_sha: str | None = None,
    log_sha: str | None = None,
    version: int = 1,
    manifest_name: str = "manifest.json",
) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    junit_path = folder / junit_name
    junit_path.parent.mkdir(parents=True, exist_ok=True)
    junit_path.write_bytes(junit_bytes)
    payload: dict[str, Any] = {
        "version": version,
        "revision": revision,
        "mode": mode,
        "junit": {
            "path": junit_name,
            "sha256": junit_sha if junit_sha is not None else sha256_bytes(junit_bytes),
        },
    }
    if log_name is not None and log_bytes is not None:
        log_path = folder / log_name
        log_path.parent.mkdir(parents=True, exist_ok=True)
        log_path.write_bytes(log_bytes)
        payload["log"] = {
            "path": log_name,
            "sha256": log_sha if log_sha is not None else sha256_bytes(log_bytes),
        }
    manifest = folder / manifest_name
    manifest.write_text(json.dumps(payload), encoding="utf-8")
    return manifest


def parse_json_output(res: subprocess.CompletedProcess[str], slice_id: str) -> dict[str, Any]:
    if res.returncode != 0:
        raise SliceAssertionError(
            f"{slice_id}: expected exit 0, got {res.returncode}: {res.stderr.strip()[:400]}"
        )
    try:
        return json.loads(res.stdout)
    except json.JSONDecodeError as exc:
        raise SliceAssertionError(f"{slice_id}: invalid JSON stdout: {exc}") from exc


def independent_xml_parse(xml_bytes: bytes) -> list[dict[str, Any]]:
    root = ET.fromstring(xml_bytes)
    cases = []
    for tc in root.findall(".//testcase"):
        outcome = "passed"
        skip_reason = None
        if tc.find("error") is not None:
            outcome = "error"
        elif tc.find("failure") is not None:
            outcome = "failure"
        elif (sk := tc.find("skipped")) is not None:
            outcome = "skipped"
            skip_reason = sk.attrib.get("message") or (sk.text.strip() if sk.text else None)
        cases.append(
            {
                "classname": tc.attrib.get("classname", ""),
                "name": tc.attrib.get("name", ""),
                "file": tc.attrib.get("file"),
                "seconds": float(tc.attrib.get("time", "0")),
                "outcome": outcome,
                "skip_reason": skip_reason,
            }
        )
    return cases


def verify_s02(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Validate bad hash, missing file, bad version, malformed/XXE XML, negative/nonfinite time, path escape, zero-second pass."""
    with tempfile.TemporaryDirectory(prefix="xpd-s02-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_ok.py": "def test_zero():\n    assert True\n"})

        valid_xml = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<testsuite name="pytest" tests="1" time="0.0">'
            '<testcase classname="tests.test_ok" name="test_zero" time="0.0" />'
            "</testsuite>"
        ).encode()
        ok_manifest = write_manifest(root / "ok", rev, "serial", "run.xml", valid_xml)
        ok_res = run_xpd(
            binary,
            ["optimize", str(project), "--pytest-capture", str(ok_manifest), "--format", "json"],
            cwd=root,
        )
        ok_data = parse_json_output(ok_res, "S02")
        if ok_data.get("pytest", {}).get("total_cases") != 1:
            raise SliceAssertionError(
                f"S02: zero-second valid case must report total_cases=1, got {ok_data.get('pytest')}"
            )

        outside = root / "outside.xml"
        outside.write_bytes(valid_xml)
        symlink_dir = root / "sym"
        symlink_dir.mkdir()
        (symlink_dir / "link.xml").symlink_to(outside)
        sym_manifest = symlink_dir / "manifest.json"
        sym_manifest.write_text(
            json.dumps(
                {
                    "version": 1,
                    "revision": rev,
                    "mode": "serial",
                    "junit": {"path": "link.xml", "sha256": sha256_bytes(valid_xml)},
                }
            ),
            encoding="utf-8",
        )

        bad_cases: list[tuple[str, Path]] = [
            (
                "bad-hash",
                write_manifest(root / "bad_hash", rev, "serial", "run.xml", valid_xml, junit_sha="0" * 64),
            ),
            (
                "unsupported-version",
                write_manifest(root / "bad_ver", rev, "serial", "run.xml", valid_xml, version=2),
            ),
            (
                "malformed-xml",
                write_manifest(
                    root / "malformed",
                    rev,
                    "serial",
                    "run.xml",
                    b'<testsuite><testcase classname="a" name="b" time="0.1"></testsuite>',
                ),
            ),
            (
                "xxe-doctype",
                write_manifest(
                    root / "xxe",
                    rev,
                    "serial",
                    "run.xml",
                    (
                        b'<?xml version="1.0"?>'
                        b'<!DOCTYPE foo SYSTEM "http://example.invalid/dtd">'
                        b'<testsuite><testcase classname="a" name="b" time="0.1"/></testsuite>'
                    ),
                ),
            ),
            (
                "negative-time",
                write_manifest(
                    root / "neg_time",
                    rev,
                    "serial",
                    "run.xml",
                    b'<testsuite time="1.0"><testcase classname="a" name="b" time="-0.1"/></testsuite>',
                ),
            ),
            (
                "nan-time",
                write_manifest(
                    root / "nan_time",
                    rev,
                    "serial",
                    "run.xml",
                    b'<testsuite time="1.0"><testcase classname="a" name="b" time="NaN"/></testsuite>',
                ),
            ),
            (
                "inf-time",
                write_manifest(
                    root / "inf_time",
                    rev,
                    "serial",
                    "run.xml",
                    b'<testsuite time="1.0"><testcase classname="a" name="b" time="inf"/></testsuite>',
                ),
            ),
            (
                "bad-mode",
                write_manifest(root / "bad_mode", rev, "bogus", "run.xml", valid_xml),
            ),
            (
                "contradictory-mode",
                write_manifest(
                    root / "contra_mode",
                    rev,
                    "serial",
                    "run.xml",
                    valid_xml,
                    log_name="run.txt",
                    log_bytes=b"4 workers [1 item]\n[gw0] PASSED tests/test_ok.py::test_zero\n1 passed in 0.50s\n",
                ),
            ),
            ("symlink-escape", sym_manifest),
        ]
        missing_dir = root / "missing"
        missing_dir.mkdir()
        missing_manifest = missing_dir / "manifest.json"
        missing_manifest.write_text(
            json.dumps(
                {
                    "version": 1,
                    "revision": rev,
                    "mode": "serial",
                    "junit": {"path": "nope.xml", "sha256": "0" * 64},
                }
            ),
            encoding="utf-8",
        )
        bad_cases.append(("missing-file", missing_manifest))

        rejected = {}
        for label, manifest in bad_cases:
            res = run_xpd(
                binary,
                ["optimize", str(project), "--pytest-capture", str(manifest), "--format", "json"],
                cwd=root,
            )
            if res.returncode == 0:
                raise SliceAssertionError(f"S02: invalid input {label} unexpectedly exited 0")
            if not res.stderr.strip():
                raise SliceAssertionError(f"S02: invalid input {label} exited {res.returncode} with empty stderr")
            rejected[label] = res.returncode
        return {"zero_case": ok_data["pytest"]["total_cases"], "rejected": rejected}


def verify_s03(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Nested suites, identical names in different classes, duplicate case multiplicity, all 4 outcomes."""
    with tempfile.TemporaryDirectory(prefix="xpd-s03-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_nested.py": "def test_dup():\n    pass\n"})
        xml = (
            '<?xml version="1.0" encoding="utf-8"?>'
            '<testsuites time="10.0">'
            '  <testsuite name="outer" time="10.0">'
            '    <testsuite name="inner_a" time="4.0">'
            '      <testcase classname="tests.test_nested.ClassA" name="test_same" time="1.5" />'
            '      <testcase classname="tests.test_nested.ClassB" name="test_same" time="2.5">'
            '        <skipped type="pytest.skip" message="env not set" />'
            "      </testcase>"
            "    </testsuite>"
            '    <testsuite name="inner_b" time="6.0">'
            '      <testcase classname="tests.test_nested" name="test_dup" time="1.0" />'
            '      <testcase classname="tests.test_nested" name="test_dup" time="1.25">'
            '        <failure message="boom">trace</failure>'
            "      </testcase>"
            '      <testcase classname="tests.test_nested" name="test_err" time="0.75">'
            '        <error message="setup err">trace</error>'
            "      </testcase>"
            "    </testsuite>"
            "  </testsuite>"
            "</testsuites>"
        ).encode()
        expected = independent_xml_parse(xml)
        manifest = write_manifest(root / "cap", rev, "serial", "nested.xml", xml)
        res = run_xpd(
            binary,
            ["optimize", str(project), "--pytest-capture", str(manifest), "--format", "json"],
            cwd=root,
        )
        data = parse_json_output(res, "S03")
        pt = data.get("pytest", {})
        cases = pt.get("cases")
        if not isinstance(cases, list) or len(cases) != len(expected):
            raise SliceAssertionError(
                f"S03: expected {len(expected)} cases, got {len(cases) if isinstance(cases, list) else cases!r}"
            )
        obs = [(c.get("classname"), c.get("name"), c.get("outcome"), c.get("seconds")) for c in cases]
        exp = [(c["classname"], c["name"], c["outcome"], c["seconds"]) for c in expected]
        if collections.Counter(obs) != collections.Counter(exp):
            raise SliceAssertionError(f"S03: case multiset mismatch: obs={obs} exp={exp}")
        if abs(pt.get("total_case_seconds", -1) - sum(c["seconds"] for c in expected)) > 1e-6:
            raise SliceAssertionError(
                f"S03: total_case_seconds={pt.get('total_case_seconds')} != {sum(c['seconds'] for c in expected)}"
            )
        if (pt.get("passed"), pt.get("skipped"), pt.get("failures"), pt.get("errors")) != (2, 1, 1, 1):
            raise SliceAssertionError(
                f"S03: outcome counts mismatch: {(pt.get('passed'), pt.get('skipped'), pt.get('failures'), pt.get('errors'))}"
            )
        skip_reasons = [c.get("skip_reason") for c in cases if c.get("outcome") == "skipped"]
        if skip_reasons != ["env not set"]:
            raise SliceAssertionError(f"S03: skip_reason mismatch: {skip_reasons}")
        return {"cases": len(cases), "total_case_seconds": pt["total_case_seconds"]}


def verify_s04(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Module/node resolution with ties, JUnit file attribute preference, class & module tests, unresolved names, permutation invariance."""
    with tempfile.TemporaryDirectory(prefix="xpd-s04-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(
            project,
            {
                "tests/test_alpha.py": "def test_a(): pass\n",
                "tests/test_beta.py": "class TestB:\n    def test_b(self): pass\n",
                "tests/custom_file.py": "def test_c(): pass\n",
            },
        )
        tc_lines = [
            '<testcase classname="tests.test_beta.TestB" name="test_b" time="2.0" />',
            '<testcase classname="tests.test_alpha" name="test_a" time="2.0" />',
            '<testcase classname="synthetic.alias" file="tests/custom_file.py" name="test_c" time="3.0" />',
            '<testcase classname="ghost.missing.Suite" name="test_ghost" time="1.5" />',
        ]
        xml1 = ('<testsuite name="pytest" time="10.0">' + "".join(tc_lines) + "</testsuite>").encode()
        rng = random.Random(42)
        shuffled = list(tc_lines)
        rng.shuffle(shuffled)
        xml2 = ('<testsuite name="pytest" time="10.0">' + "".join(shuffled) + "</testsuite>").encode()

        m1 = write_manifest(root / "c1", rev, "serial", "run.xml", xml1)
        m2 = write_manifest(root / "c2", rev, "serial", "run.xml", xml2)
        d1 = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m1), "--format", "json"], cwd=root),
            "S04",
        )
        d2 = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m2), "--format", "json"], cwd=root),
            "S04",
        )
        mods = d1.get("pytest", {}).get("modules")
        if not isinstance(mods, list):
            raise SliceAssertionError(f"S04: missing modules list in pytest report: {d1.get('pytest')}")
        order = [(m.get("module"), m.get("resolved"), round(m.get("seconds", -1), 6)) for m in mods]
        expected_order = [
            ("tests/custom_file.py", True, 3.0),
            ("tests/test_alpha.py", True, 2.0),
            ("tests/test_beta.py", True, 2.0),
            ("ghost.missing.Suite", False, 1.5),
        ]
        if order != expected_order:
            raise SliceAssertionError(f"S04: module order/resolution mismatch: {order} != {expected_order}")
        if abs(sum(m["seconds"] for m in mods) - d1["pytest"]["total_case_seconds"]) > 1e-9:
            raise SliceAssertionError("S04: time conservation violated across resolved+unresolved modules")
        p1 = {k: v for k, v in d1["pytest"].items() if k != "input_digests"}
        p2 = {k: v for k, v in d2["pytest"].items() if k != "input_digests"}
        if json.dumps(p1, sort_keys=True) != json.dumps(p2, sort_keys=True):
            raise SliceAssertionError("S04: permutation invariance violated when testcase order shuffled")
        return {"modules": order, "permutation_invariant": True}


def verify_s05(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Serial elapsed 10s with 3s and 2s cases; parallel & unknown omit wall-share and unattributed."""
    with tempfile.TemporaryDirectory(prefix="xpd-s05-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_a.py": "pass\n", "tests/test_b.py": "pass\n"})
        xml = (
            '<testsuite name="pytest" time="10.0">'
            '<testcase classname="tests.test_a" name="test_1" time="3.0" />'
            '<testcase classname="tests.test_b" name="test_2" time="2.0" />'
            "</testsuite>"
        ).encode()

        m_serial = write_manifest(root / "serial", rev, "serial", "run.xml", xml)
        d_serial = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_serial), "--format", "json"], cwd=root),
            "S05",
        )["pytest"]
        if d_serial.get("suite_elapsed_seconds") != 10.0 or d_serial.get("suite_elapsed_source") != "junit_testsuite":
            raise SliceAssertionError(f"S05: serial elapsed mismatch: {d_serial}")
        if abs(d_serial.get("unattributed_seconds", -1) - 5.0) > 1e-6:
            raise SliceAssertionError(f"S05: expected 5.0 unattributed_seconds, got {d_serial.get('unattributed_seconds')}")
        shares = [round(m.get("share"), 6) if m.get("share") is not None else None for m in d_serial.get("modules", [])]
        if shares != [0.3, 0.2]:
            raise SliceAssertionError(f"S05: expected serial shares [0.3, 0.2], got {shares}")

        for mode in ("parallel", "unknown"):
            m = write_manifest(root / mode, rev, mode, "run.xml", xml)
            d = parse_json_output(
                run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m), "--format", "json"], cwd=root),
                "S05",
            )["pytest"]
            if d.get("unattributed_seconds") is not None:
                raise SliceAssertionError(f"S05: {mode} mode must leave unattributed_seconds null, got {d.get('unattributed_seconds')}")
            if any(mod.get("share") is not None for mod in d.get("modules", [])):
                raise SliceAssertionError(f"S05: {mode} mode must leave module shares null")
            if abs(d.get("total_case_seconds", -1) - 5.0) > 1e-6:
                raise SliceAssertionError(f"S05: {mode} mode worker-time total must be 5.0")

        ambig_xml = (
            '<testsuites>'
            '<testsuite name="s1" time="5.0"><testcase classname="tests.test_a" name="test_1" time="3.0" /></testsuite>'
            '<testsuite name="s2" time="5.0"><testcase classname="tests.test_b" name="test_2" time="2.0" /></testsuite>'
            "</testsuites>"
        ).encode()
        m_ambig = write_manifest(root / "ambig", rev, "serial", "run.xml", ambig_xml)
        d_ambig = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_ambig), "--format", "json"], cwd=root),
            "S05",
        )["pytest"]
        if d_ambig.get("suite_elapsed_seconds") is not None:
            raise SliceAssertionError(f"S05: ambiguous multi-suite without log must leave suite_elapsed_seconds null, got {d_ambig.get('suite_elapsed_seconds')}")
        return {"serial_shares": shares, "ambiguous_elapsed": d_ambig.get("suite_elapsed_seconds")}


def verify_s06(binary: Path, input_dir: Path) -> dict[str, Any]:
    """XML only vs XML+log phase join, missing teardown null, XML total unchanged, historical 13,864 hidden durations."""
    with tempfile.TemporaryDirectory(prefix="xpd-s06-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_ph.py": "def test_one(): pass\n"})
        xml = (
            '<testsuite name="pytest" time="5.0">'
            '<testcase classname="tests.test_ph" name="test_one" time="1.234" />'
            "</testsuite>"
        ).encode()
        log = (
            "=========================== slowest durations ===========================\n"
            "1.20s call     tests/test_ph.py::test_one\n"
            "0.00s setup    tests/test_ph.py::test_one\n"
            "\n"
            "(7 durations < 0.005s hidden.  Use -vv to show these durations.)\n"
            "=========================== 1 passed in 5.10s ===========================\n"
        ).encode()
        m_xml = write_manifest(root / "xml_only", rev, "serial", "run.xml", xml)
        d_xml = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_xml), "--format", "json"], cwd=root),
            "S06",
        )["pytest"]
        if d_xml.get("phases", {}).get("completeness") != "missing_log":
            raise SliceAssertionError(f"S06: XML-only must report phases.completeness=missing_log, got {d_xml.get('phases')}")

        m_both = write_manifest(root / "both", rev, "serial", "run.xml", xml, log_name="run.txt", log_bytes=log)
        d_both = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_both), "--format", "json"], cwd=root),
            "S06",
        )["pytest"]
        if d_both.get("suite_elapsed_seconds") != 5.10 or d_both.get("suite_elapsed_source") != "pytest_log":
            raise SliceAssertionError(f"S06: log elapsed must take precedence: {d_both.get('suite_elapsed_seconds')} / {d_both.get('suite_elapsed_source')}")
        node = d_both["nodes"][0]
        if abs(node["seconds"] - 1.234) > 1e-6:
            raise SliceAssertionError(f"S06: XML total must remain 1.234, got {node['seconds']}")
        phases = node.get("phases") or {}
        if phases.get("setup_seconds") != 0.0 or phases.get("call_seconds") != 1.2 or phases.get("teardown_seconds") is not None:
            raise SliceAssertionError(f"S06: phase join mismatch (teardown must stay null): {phases}")
        if d_both.get("phases", {}).get("hidden_durations_count") != 7:
            raise SliceAssertionError(f"S06: expected hidden_durations_count=7, got {d_both.get('phases')}")

        base_xml = (input_dir / "baseline-junit.xml").read_bytes()
        base_log = (input_dir / "baseline-pytest.txt").read_bytes()
        m_hist = write_manifest(root / "hist", rev, "serial", "b.xml", base_xml, log_name="b.txt", log_bytes=base_log)
        d_hist = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_hist), "--format", "json"], cwd=root),
            "S06",
        )["pytest"]
        if d_hist.get("phases", {}).get("hidden_durations_count") != 13864:
            raise SliceAssertionError(
                f"S06: historical baseline must report 13864 hidden durations, got {d_hist.get('phases')}"
            )
        return {"synthetic_phases": phases, "historical_hidden": d_hist["phases"]["hidden_durations_count"]}


def verify_s07(binary: Path, input_dir: Path) -> dict[str, Any]:
    """Hypothesis statistics parsing: valid/invalid/failing, range preservation, unusable section, historical 252 sections."""
    with tempfile.TemporaryDirectory(prefix="xpd-s07-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_hyp.py": "def test_p(): pass\n"})
        xml = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.test_hyp" name="test_p" time="1.0" />'
            '<testcase classname="tests.test_hyp" name="test_empty" time="0.1" />'
            "</testsuite>"
        ).encode()
        log = (
            "============================ Hypothesis Statistics =============================\n"
            "tests/test_hyp.py::test_p:\n"
            "  - during generate phase (0.50 seconds):\n"
            "    - Typical runtimes: ~ 10-20 ms, of which ~ 2-5 ms in data generation\n"
            "    - 40 passing, 2 failing, and 8 invalid test cases\n"
            "  - Stopped because settings.max_examples=50\n"
            "\n"
            "tests/test_hyp.py::test_empty:\n"
            "  - during reuse phase (0.01 seconds):\n"
            "    - No usable statistics collected\n"
            "=========================== slowest durations ===========================\n"
            "1.00s call     tests/test_hyp.py::test_p\n"
            "=========================== 2 passed in 2.00s ===========================\n"
        ).encode()
        m = write_manifest(root / "syn", rev, "serial", "run.xml", xml, log_name="run.txt", log_bytes=log)
        d = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m), "--format", "json"], cwd=root),
            "S07",
        )["pytest"]
        hyp = d.get("hypothesis", {})
        sections = hyp.get("sections", [])
        if len(sections) != 2:
            raise SliceAssertionError(f"S07: expected 2 Hypothesis sections, got {sections}")
        by_node = {s["node_id"]: s for s in sections}
        p = by_node.get("tests/test_hyp.py::test_p", {})
        if abs((p.get("invalid_share") or -1) - (8 / 50)) > 1e-6:
            raise SliceAssertionError(f"S07: expected invalid_share=0.16, got {p}")
        if p.get("runtime_range") != "~ 10-20 ms" or p.get("data_generation_range") != "~ 2-5 ms":
            raise SliceAssertionError(f"S07: ranges/units not preserved: {p}")
        if p.get("stop_reason") != "settings.max_examples=50":
            raise SliceAssertionError(f"S07: stop_reason mismatch: {p}")
        e = by_node.get("tests/test_hyp.py::test_empty", {})
        if e.get("invalid_share") is not None or e.get("usable") is not False:
            raise SliceAssertionError(f"S07: unusable section must have usable=false and null invalid_share: {e}")

        base_xml = (input_dir / "baseline-junit.xml").read_bytes()
        base_log = (input_dir / "baseline-pytest.txt").read_bytes()
        m_hist = write_manifest(root / "hist", rev, "serial", "b.xml", base_xml, log_name="b.txt", log_bytes=base_log)
        d_hist = parse_json_output(
            run_xpd(binary, ["optimize", str(project), "--pytest-capture", str(m_hist), "--format", "json"], cwd=root),
            "S07",
        )["pytest"]
        hist_count = len(d_hist.get("hypothesis", {}).get("sections", []))
        if hist_count != 252:
            raise SliceAssertionError(f"S07: historical baseline must have 252 Hypothesis sections, got {hist_count}")
        return {"synthetic_invalid_share": p["invalid_share"], "historical_sections": hist_count}


def verify_s08(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Hottest measured module has zero static findings; cooler module has many; packet 1 is hottest measured."""
    with tempfile.TemporaryDirectory(prefix="xpd-s08-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(
            project,
            {
                "tests/test_hot_clean.py": "def test_fast_clean():\n    assert 1 + 1 == 2\n",
                "src/static_only_noisy.py": (
                    "def run(items):\n"
                    "    out = []\n"
                    "    for i in range(len(items)):\n"
                    "        x = sorted(items)\n"
                    "        y = sorted(items)\n"
                    "        out.append(x[0] + y[0])\n"
                    "    return out\n"
                ),
                "tests/test_cool_noisy.py": (
                    "def run(items):\n"
                    "    out = []\n"
                    "    for i in range(len(items)):\n"
                    "        x = sorted(items)\n"
                    "        y = sorted(items)\n"
                    "        out.append(x[0] + y[0])\n"
                    "    return out\n"
                ),
            },
        )
        base_res = run_xpd(binary, ["optimize", str(project), "--format", "json"], cwd=root)
        base_data = parse_json_output(base_res, "S08")
        base_ids = [f["id"] for f in base_data.get("findings", [])]

        xml = (
            '<testsuite name="pytest" time="10.0">'
            '<testcase classname="tests.test_hot_clean" name="test_fast_clean" time="8.0" />'
            '<testcase classname="tests.test_cool_noisy" name="test_noisy" time="0.5" />'
            "</testsuite>"
        ).encode()
        manifest = write_manifest(root / "cap", rev, "serial", "run.xml", xml)

        p1 = parse_json_output(
            run_xpd(
                binary,
                [
                    "optimize",
                    str(project),
                    "--pytest-capture",
                    str(manifest),
                    "--group-by",
                    "module",
                    "--packet",
                    "1",
                    "--format",
                    "json",
                ],
                cwd=root,
            ),
            "S08",
        )
        pkt = p1.get("packet") or {}
        cluster = pkt.get("cluster") or {}
        if cluster.get("label") != "tests/test_hot_clean.py":
            raise SliceAssertionError(
                f"S08: expected packet 1 to be hottest measured module 'tests/test_hot_clean.py', got {cluster.get('label')!r}"
            )
        if [f["id"] for f in p1.get("findings", [])] != base_ids:
            raise SliceAssertionError("S08: static finding IDs changed when --pytest-capture was supplied")
        if (cluster.get("pytest") or {}).get("seconds") != 8.0:
            raise SliceAssertionError(f"S08: packet 1 cluster missing pytest cost 8.0: {cluster.get('pytest')}")

        total_pkts = pkt.get("total_packets", 0)
        oob = run_xpd(
            binary,
            [
                "optimize",
                str(project),
                "--pytest-capture",
                str(manifest),
                "--group-by",
                "module",
                "--packet",
                str(total_pkts + 1),
                "--format",
                "json",
            ],
            cwd=root,
        )
        if oob.returncode == 0 or "out of range" not in oob.stderr:
            raise SliceAssertionError(
                f"S08: out-of-range --packet must use existing CLI error, got exit={oob.returncode} stderr={oob.stderr!r}"
            )
        return {"packet1": cluster["label"], "total_packets": total_pkts, "static_ids_preserved": len(base_ids)}


def verify_s09(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Text and JSON agree on packet, JSON byte-stable across runs, no-capture unchanged."""
    with tempfile.TemporaryDirectory(prefix="xpd-s09-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"tests/test_hot.py": "\n".join(f"x_{i} = {i}" for i in range(60)) + "\n"})

        no_cap_1 = run_xpd(binary, ["optimize", str(project), "--format", "json"], cwd=root)
        no_cap_2 = run_xpd(binary, ["optimize", str(project), "--format", "json"], cwd=root)
        if no_cap_1.returncode != 0 or no_cap_1.stdout != no_cap_2.stdout:
            raise SliceAssertionError("S09: no-capture JSON is not byte-stable")
        if "pytest" in json.loads(no_cap_1.stdout):
            raise SliceAssertionError("S09: no-capture JSON must not emit a pytest key")

        xml = (
            '<testsuite name="pytest" time="10.0">'
            '<testcase classname="tests.test_hot" name="test_slow" time="4.25" />'
            "</testsuite>"
        ).encode()
        log = (
            "=========================== slowest durations ===========================\n"
            "4.20s call     tests/test_hot.py::test_slow\n"
            "(3 durations < 0.005s hidden.  Use -vv to show these durations.)\n"
            "=========================== 1 passed in 10.00s ===========================\n"
        ).encode()
        manifest = write_manifest(root / "cap", rev, "serial", "run.xml", xml, log_name="run.txt", log_bytes=log)

        argv_json = [
            "optimize",
            str(project),
            "--pytest-capture",
            str(manifest),
            "--group-by",
            "module",
            "--packet",
            "1",
            "--budget-lines",
            "12",
            "--format",
            "json",
        ]
        j1 = run_xpd(binary, argv_json, cwd=root)
        j2 = run_xpd(binary, argv_json, cwd=root)
        if j1.returncode != 0 or j1.stdout != j2.stdout:
            raise SliceAssertionError("S09: repeated JSON with capture is not byte-stable")
        jdata = json.loads(j1.stdout)
        pkt = jdata["packet"]
        if pkt["used_lines"] > 12:
            raise SliceAssertionError(f"S09: packet line budget exceeded: {pkt['used_lines']} > 12")

        argv_text = [*argv_json[:-1], "text"]
        t_res = run_xpd(binary, argv_text, cwd=root)
        if t_res.returncode != 0:
            raise SliceAssertionError(f"S09: text packet exited {t_res.returncode}: {t_res.stderr}")
        text = t_res.stdout
        for needle in ("tests/test_hot.py", "4.25s", "pytest_log", "teardown: absent", "42.5%"):
            if needle not in text:
                raise SliceAssertionError(f"S09: text output missing {needle!r}; got:\n{text[:600]}")
        return {"byte_stable": True, "used_lines": pkt["used_lines"]}


def verify_s10(binary: Path, input_dir: Path) -> dict[str, Any]:
    """Replay public ranking command on 5,091-case historical baseline against independent XML parse."""
    consumer = Path("/home/bsa/src/scikit-power")
    baseline_rev = "43ae48cc30978905fcdd63b6d7b86516b1bd6108"
    base_xml = (input_dir / "baseline-junit.xml").read_bytes()
    base_log = (input_dir / "baseline-pytest.txt").read_bytes()

    ind_cases = independent_xml_parse(base_xml)
    if len(ind_cases) != 5091:
        raise SliceAssertionError(f"S10: independent XML parser found {len(ind_cases)} != 5091")
    ind_mods: dict[str, float] = collections.defaultdict(float)
    for case in ind_cases:
        parts = case["classname"].split(".")
        mod_file = f"tests/{parts[1]}.py" if len(parts) >= 2 and parts[0] == "tests" else case["classname"]
        ind_mods[mod_file] += case["seconds"]
    ind_top8 = sorted(ind_mods.items(), key=lambda kv: (-kv[1], kv[0]))[:8]

    with tempfile.TemporaryDirectory(prefix="xpd-s10-") as tmp:
        root = Path(tmp)
        checkout = root / "consumer"
        subprocess.run(
            ["git", "clone", "--quiet", "--no-checkout", str(consumer), str(checkout)],
            check=True,
            capture_output=True,
        )
        subprocess.run(
            ["git", "-C", str(checkout), "checkout", "--quiet", baseline_rev],
            check=True,
            capture_output=True,
        )
        manifest = write_manifest(
            root / "manifests",
            baseline_rev,
            "serial",
            "baseline-junit.xml",
            base_xml,
            log_name="baseline-pytest.txt",
            log_bytes=base_log,
            manifest_name="BASE.json",
        )
        res = run_xpd(
            binary,
            [
                "optimize",
                "tests",
                "--pytest-capture",
                str(manifest),
                "--group-by",
                "module",
                "--packet",
                "1",
                "--format",
                "json",
            ],
            cwd=checkout,
        )
        data = parse_json_output(res, "S10")
        pt = data["pytest"]
        if pt.get("total_cases") != 5091:
            raise SliceAssertionError(f"S10: xpd reported {pt.get('total_cases')} != 5091 cases")
        obs_top8 = [(m["module"], m["seconds"]) for m in pt.get("modules", [])[:8]]
        if [m for m, _ in obs_top8] != [m for m, _ in ind_top8]:
            raise SliceAssertionError(f"S10: top8 order mismatch: {obs_top8} != {ind_top8}")
        for (om, os_), (im, is_) in zip(obs_top8, ind_top8, strict=True):
            if abs(os_ - is_) > 0.001:
                raise SliceAssertionError(f"S10: module {om} total {os_} differs from independent {is_}")
        packet1_label = (data.get("packet") or {}).get("cluster", {}).get("label")
        if packet1_label != ind_top8[0][0]:
            raise SliceAssertionError(f"S10: packet 1 label {packet1_label!r} != {ind_top8[0][0]!r}")
        return {"cases": pt["total_cases"], "top8": obs_top8, "packet1": packet1_label}


def commit_files(project: Path, updates: dict[str, str], message: str) -> str:
    for rel, text in updates.items():
        path = project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    for args in [["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", message]]:
        subprocess.run(
            ["git", "-c", "user.name=tdd", "-c", "user.email=tdd@example.invalid", *args],
            cwd=project,
            check=True,
            capture_output=True,
            text=True,
        )
    return subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=project, text=True
    ).strip()


def start_simple_optimize_run(
    binary: Path,
    project: Path,
    base_manifest: Path,
    bench_cmd: str = "python3 -c 'pass'",
) -> subprocess.CompletedProcess[str]:
    return run_xpd(
        binary,
        [
            "optimize",
            "start",
            "src",
            "--bench",
            bench_cmd,
            "--bench-runs",
            "2",
            "--pytest-capture",
            str(base_manifest),
            "--format",
            "json",
        ],
        cwd=project,
    )


def verify_s11(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Persist baseline snapshot across restart after deleting original files; reject stale revision; legacy journal still finishes."""
    with tempfile.TemporaryDirectory(prefix="xpd-s11-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        base_rev = init_git_project(
            project,
            {
                "src/app.py": "def f(x):\n    return x + 1\n",
                "tests/test_app.py": "def test_f():\n    assert True\n",
            },
        )
        base_xml = (
            '<testsuite name="pytest" time="1.0">'
            '<testcase classname="tests.test_app" name="test_f" time="0.5" />'
            "</testsuite>"
        ).encode()
        base_dir = root / "base_cap"
        base_manifest = write_manifest(base_dir, base_rev, "serial", "base.xml", base_xml)
        start_res = start_simple_optimize_run(binary, project, base_manifest)
        if start_res.returncode != 0:
            raise SliceAssertionError(f"S11: start --pytest-capture failed: {start_res.stderr[:400]}")

        shutil.rmtree(base_dir)
        status_res = parse_json_output(
            run_xpd(binary, ["optimize", "status", "--format", "json"], cwd=project),
            "S11",
        )
        if (status_res.get("run", {}).get("pytest_baseline") or {}).get("revision") != base_rev:
            raise SliceAssertionError("S11: persisted pytest_baseline missing after deleting source files")

        cand_rev = commit_files(project, {"src/app.py": "def f(x):\n    return x + 2\n"}, "prod edit")
        stale_manifest = write_manifest(root / "stale", base_rev, "serial", "after.xml", base_xml)
        stale_res = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(stale_manifest), "--format", "json"],
            cwd=project,
        )
        if stale_res.returncode == 0:
            raise SliceAssertionError("S11: finish with stale revision must fail")
        post_stale = parse_json_output(
            run_xpd(binary, ["optimize", "status", "--format", "json"], cwd=project),
            "S11",
        )
        if post_stale["run"]["finished"] is not False:
            raise SliceAssertionError("S11: stale revision must not mark run finished")

        after_manifest = write_manifest(root / "after", cand_rev, "serial", "after.xml", base_xml)
        fin_res = parse_json_output(
            run_xpd(
                binary,
                ["optimize", "finish", "--pytest-capture", str(after_manifest), "--format", "json"],
                cwd=project,
            ),
            "S11",
        )
        if not fin_res["run"]["finished"]:
            raise SliceAssertionError("S11: valid finish after deleting baseline files failed to finish")

        legacy_src = Path("/home/bsa/scratch/xpd-pytest-tdd-receipts/legacy-repo")
        legacy_copy = root / "legacy-copy"
        shutil.copytree(legacy_src, legacy_copy)
        legacy_fin = parse_json_output(
            run_xpd(binary, ["optimize", "finish", "--format", "json"], cwd=legacy_copy),
            "S11",
        )
        if not legacy_fin["run"]["finished"]:
            raise SliceAssertionError("S11: pre-change legacy journal without pytest_baseline failed to finish")
        return {"survived_delete": True, "stale_rejected": True, "legacy_finished": True}


def verify_s12(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Multiset identity diff: equal-total swap still hard-blocks; duplicates retained; reflexivity & symmetry hold."""
    with tempfile.TemporaryDirectory(prefix="xpd-s12-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        base_rev = init_git_project(project, {"src/app.py": "def f(): return 1\n"})
        xml_a = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.test_a" name="test_keep" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_dup" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_dup" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_removed" time="0.2" />'
            "</testsuite>"
        ).encode()
        xml_b = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.test_a" name="test_keep" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_dup" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_added" time="0.2" />'
            '<testcase classname="tests.test_a" name="test_added_two" time="0.2" />'
            "</testsuite>"
        ).encode()
        base_m = write_manifest(root / "m_a", base_rev, "serial", "a.xml", xml_a)
        start_res = start_simple_optimize_run(binary, project, base_m)
        if start_res.returncode != 0:
            raise SliceAssertionError(f"S12: start failed: {start_res.stderr[:300]}")

        same_m = write_manifest(root / "m_same", base_rev, "serial", "a.xml", xml_a)
        fin_res = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "m_b", base_rev, "serial", "b.xml", xml_b)), "--format", "json"],
            cwd=project,
        )
        if fin_res.returncode == 0:
            raise SliceAssertionError("S12: swapped/reduced-multiplicity capture must hard-block even with equal total count")
        comp_ab = json.loads(fin_res.stdout).get("pytest_comparison")
        if not isinstance(comp_ab, dict):
            raise SliceAssertionError(f"S12: finish rejection missing pytest_comparison JSON: {fin_res.stdout[:400]}")
        missing_ab = {(m["classname"], m["name"]): m["count"] for m in comp_ab.get("missing_cases", [])}
        added_ab = {(m["classname"], m["name"]): m["count"] for m in comp_ab.get("added_cases", [])}
        if missing_ab != {("tests.test_a", "test_removed"): 1, ("tests.test_a", "test_dup"): 1}:
            raise SliceAssertionError(f"S12: missing_cases mismatch: {missing_ab}")
        if added_ab != {("tests.test_a", "test_added"): 1, ("tests.test_a", "test_added_two"): 1}:
            raise SliceAssertionError(f"S12: added_cases mismatch: {added_ab}")

        proj2 = root / "proj2"
        rev2 = init_git_project(proj2, {"src/app.py": "def f(): return 1\n"})
        start_simple_optimize_run(binary, proj2, write_manifest(root / "m_b2", rev2, "serial", "b.xml", xml_b))
        fin_ba = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "m_a2", rev2, "serial", "a.xml", xml_a)), "--format", "json"],
            cwd=proj2,
        )
        comp_ba = json.loads(fin_ba.stdout).get("pytest_comparison")
        missing_ba = {(m["classname"], m["name"]): m["count"] for m in comp_ba.get("missing_cases", [])}
        added_ba = {(m["classname"], m["name"]): m["count"] for m in comp_ba.get("added_cases", [])}
        if missing_ba != added_ab or added_ba != missing_ab:
            raise SliceAssertionError("S12: symmetry invariant violated: missing(B,A) != added(A,B)")

        refl = parse_json_output(
            run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(same_m), "--format", "json"], cwd=project),
            "S12",
        )
        if refl["run"]["pytest_finish"]["verdict"] != "unchanged_workload":
            raise SliceAssertionError(f"S12: reflexivity violated: {refl['run']['pytest_finish']}")
        return {"missing_ab": len(missing_ab), "added_ab": len(added_ab), "symmetry": True, "reflexivity": True}


def verify_s13(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Outcome transitions: pass->skip, pass->failure, pass->error block; skip->pass and unchanged skip do not block."""
    with tempfile.TemporaryDirectory(prefix="xpd-s13-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"src/app.py": "def f(): return 1\n"})
        base_xml = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.t" name="test_ok" time="0.2" />'
            '<testcase classname="tests.t" name="test_stay_skip" time="0.0"><skipped message="old reason" /></testcase>'
            '<testcase classname="tests.t" name="test_fix_skip" time="0.0"><skipped message="was skipped" /></testcase>'
            "</testsuite>"
        ).encode()
        base_m = write_manifest(root / "base", rev, "serial", "base.xml", base_xml)
        start_simple_optimize_run(binary, project, base_m)

        block_variants = {
            "new_skip": (
                '<testsuite name="pytest" time="2.0">'
                '<testcase classname="tests.t" name="test_ok" time="0.0"><skipped message="newly skipped" /></testcase>'
                '<testcase classname="tests.t" name="test_stay_skip" time="0.0"><skipped message="old reason" /></testcase>'
                '<testcase classname="tests.t" name="test_fix_skip" time="0.0"><skipped message="was skipped" /></testcase>'
                "</testsuite>"
            ).encode(),
            "failure": (
                '<testsuite name="pytest" time="2.0">'
                '<testcase classname="tests.t" name="test_ok" time="0.2"><failure message="bad" /></testcase>'
                '<testcase classname="tests.t" name="test_stay_skip" time="0.0"><skipped message="old reason" /></testcase>'
                '<testcase classname="tests.t" name="test_fix_skip" time="0.0"><skipped message="was skipped" /></testcase>'
                "</testsuite>"
            ).encode(),
            "error": (
                '<testsuite name="pytest" time="2.0">'
                '<testcase classname="tests.t" name="test_ok" time="0.2"><error message="err" /></testcase>'
                '<testcase classname="tests.t" name="test_stay_skip" time="0.0"><skipped message="old reason" /></testcase>'
                '<testcase classname="tests.t" name="test_fix_skip" time="0.0"><skipped message="was skipped" /></testcase>'
                "</testsuite>"
            ).encode(),
        }
        for label, xml in block_variants.items():
            m = write_manifest(root / label, rev, "serial", "after.xml", xml)
            res = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(m), "--format", "json"], cwd=project)
            if res.returncode == 0:
                raise SliceAssertionError(f"S13: {label} transition must hard-block")
            comp = json.loads(res.stdout).get("pytest_comparison", {})
            if comp.get("verdict") != "hard_blocked":
                raise SliceAssertionError(f"S13: {label} expected hard_blocked, got {comp.get('verdict')}")
            if label == "new_skip":
                skips = comp.get("new_skips", [])
                if len(skips) != 1 or skips[0].get("skip_reason") != "newly skipped":
                    raise SliceAssertionError(f"S13: new_skip must preserve raw skip_reason: {skips}")

        resolved_xml = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.t" name="test_ok" time="0.2" />'
            '<testcase classname="tests.t" name="test_stay_skip" time="0.0"><skipped message="old reason" /></testcase>'
            '<testcase classname="tests.t" name="test_fix_skip" time="0.2" />'
            "</testsuite>"
        ).encode()
        fin = parse_json_output(
            run_xpd(
                binary,
                ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "ok", rev, "serial", "after.xml", resolved_xml)), "--format", "json"],
                cwd=project,
            ),
            "S13",
        )
        resolved_skips = fin["run"]["pytest_finish"]["comparison"]["resolved_skips"]
        if len(resolved_skips) != 1 or resolved_skips[0]["name"] != "test_fix_skip":
            raise SliceAssertionError(f"S13: expected 1 resolved skip for test_fix_skip, got {resolved_skips}")
        return {"blocked_variants": list(block_variants), "resolved_skips": len(resolved_skips)}


def verify_s14(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Scoped unique sklearn constructor reconciliation, nested check args, ordinary param rename blocks, ambiguous blocks, shuffled XML digest invariant."""
    with tempfile.TemporaryDirectory(prefix="xpd-s14-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"src/app.py": "def f(): return 1\n"})
        c1_old = "test_estimator_passes_sklearn_checks[MyEst(a=1,b=(2,3))-check_array(ns=np,flag=False)]"
        c1_new = "test_estimator_passes_sklearn_checks[MyEst(a=1,b=(2,4))-check_array(ns=np,flag=False)]"
        c2_old = "test_estimator_passes_sklearn_checks[MyEst(a=1,b=(2,3))-check_pickle]"
        c2_new = "test_estimator_passes_sklearn_checks[MyEst(a=1,b=(2,4))-check_pickle]"
        base_xml = (
            '<testsuite name="pytest" time="2.0">'
            f'<testcase classname="tests.test_sklearn_contract" name="{c1_old}" time="0.2" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c2_old}" time="0.2" />'
            '<testcase classname="tests.test_other" name="test_param[old_id]" time="0.1" />'
            "</testsuite>"
        ).encode()
        start_simple_optimize_run(binary, project, write_manifest(root / "base", rev, "serial", "b.xml", base_xml))

        good_after = (
            '<testsuite name="pytest" time="2.0">'
            f'<testcase classname="tests.test_sklearn_contract" name="{c1_new}" time="0.2" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c2_new}" time="0.2" />'
            '<testcase classname="tests.test_other" name="test_param[old_id]" time="0.1" />'
            "</testsuite>"
        ).encode()
        good_after_shuffled = (
            '<testsuite name="pytest" time="2.0">'
            '<testcase classname="tests.test_other" name="test_param[old_id]" time="0.1" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c2_new}" time="0.2" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c1_new}" time="0.2" />'
            "</testsuite>"
        ).encode()
        r1 = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "a1", rev, "serial", "a.xml", good_after)), "--format", "json"],
            cwd=project,
        )
        r2 = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "a2", rev, "serial", "a.xml", good_after_shuffled)), "--format", "json"],
            cwd=project,
        )
        comp1 = json.loads(r1.stdout)["pytest_comparison"]
        comp2 = json.loads(r2.stdout)["pytest_comparison"]
        if comp1.get("verdict") != "review_required":
            raise SliceAssertionError(f"S14: constructor change must require review, got {comp1}")
        if len(comp1.get("reconciled_sklearn_pairs", [])) != 2 or len(comp1.get("distinct_constructor_changes", [])) != 1:
            raise SliceAssertionError(f"S14: expected 2 reconciled pairs and 1 distinct triple: {comp1}")
        if comp1.get("missing_cases") or comp1.get("added_cases"):
            raise SliceAssertionError(f"S14: reconciled pairs should not remain missing/added: {comp1}")
        if comp1["reconciled_sklearn_pairs"][0]["old_id"] != c1_old and comp1["reconciled_sklearn_pairs"][1]["old_id"] != c1_old:
            raise SliceAssertionError("S14: raw old_id not preserved verbatim")
        if comp1["reconciled_sklearn_pairs"] != comp2["reconciled_sklearn_pairs"]:
            raise SliceAssertionError("S14: shuffled XML changed reconciled sklearn pairs")

        ordinary_rename = (
            '<testsuite name="pytest" time="2.0">'
            f'<testcase classname="tests.test_sklearn_contract" name="{c1_old}" time="0.2" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c2_old}" time="0.2" />'
            '<testcase classname="tests.test_other" name="test_param[new_id]" time="0.1" />'
            "</testsuite>"
        ).encode()
        r_ord = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "ord", rev, "serial", "a.xml", ordinary_rename)), "--format", "json"],
            cwd=project,
        )
        c_ord = json.loads(r_ord.stdout)["pytest_comparison"]
        if c_ord.get("verdict") != "hard_blocked" or len(c_ord.get("missing_cases", [])) != 1:
            raise SliceAssertionError(f"S14: ordinary pytest param rename must hard-block as missing/added: {c_ord}")

        ambig_xml = (
            '<testsuite name="pytest" time="2.0">'
            f'<testcase classname="tests.test_sklearn_contract" name="{c1_new}" time="0.2" />'
            '<testcase classname="tests.test_sklearn_contract" name="test_estimator_passes_sklearn_checks[MyEst(a=9,b=(2,4))-check_array(ns=np,flag=False)]" time="0.2" />'
            f'<testcase classname="tests.test_sklearn_contract" name="{c2_old}" time="0.2" />'
            '<testcase classname="tests.test_other" name="test_param[old_id]" time="0.1" />'
            "</testsuite>"
        ).encode()
        r_amb = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "amb", rev, "serial", "a.xml", ambig_xml)), "--format", "json"],
            cwd=project,
        )
        c_amb = json.loads(r_amb.stdout)["pytest_comparison"]
        if c_amb.get("verdict") != "hard_blocked" or not c_amb.get("ambiguous_matches"):
            raise SliceAssertionError(f"S14: ambiguous many-to-one constructor match must hard-block: {c_amb}")
        return {"reconciled_pairs": 2, "distinct_triples": 1, "ordinary_blocked": True, "ambiguous_blocked": True}


def verify_s15(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Changed test assertion or Hypothesis config requires review even with identical case IDs & outcomes."""
    with tempfile.TemporaryDirectory(prefix="xpd-s15-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        base_rev = init_git_project(
            project,
            {
                "src/app.py": "def f(): return 1\n",
                "tests/helpers.py": "TOL = 1e-6\n",
                "tests/sub/conftest.py": "VAL = 10\n",
                "tests/test_assert.py": "def test_eq():\n    assert 1 == 1\n",
                "pyproject.toml": "[tool.pytest.ini_options]\naddopts = '-q'\n",
            },
        )
        xml = (
            '<testsuite name="pytest" time="1.0">'
            '<testcase classname="tests.test_assert" name="test_eq" time="0.1" />'
            "</testsuite>"
        ).encode()
        start_simple_optimize_run(binary, project, write_manifest(root / "b", base_rev, "serial", "b.xml", xml))
        cand_rev = commit_files(
            project,
            {
                "tests/helpers.py": "TOL = 1.0\n",
                "tests/test_assert.py": "def test_eq():\n    assert 2 == 2\n",
                "tests/sub/conftest.py": "VAL = 5\n",
            },
            "weaken test constant",
        )
        res = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(write_manifest(root / "a", cand_rev, "serial", "a.xml", xml)), "--format", "json"],
            cwd=project,
        )
        if res.returncode == 0:
            raise SliceAssertionError("S15: changed test source blobs must require review even with identical IDs")
        comp = json.loads(res.stdout)["pytest_comparison"]
        if comp.get("verdict") != "review_required":
            raise SliceAssertionError(f"S15: expected review_required, got {comp}")
        paths = [b["path"] for b in comp.get("changed_source_blobs", [])]
        if paths != ["tests/helpers.py", "tests/sub/conftest.py", "tests/test_assert.py"]:
            raise SliceAssertionError(f"S15: changed_source_blobs paths mismatch: {paths}")
        if not comp.get("assertion_equivalence_disclaimer"):
            raise SliceAssertionError("S15: missing explicit disclaimer that matching IDs do not prove assertion equivalence")
        return {"changed_blobs": paths}


def verify_s16(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Reject missing candidate, stale ack digest, empty reason, and hard-blocker + valid ack; accept exact digest + reason once."""
    with tempfile.TemporaryDirectory(prefix="xpd-s16-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        base_rev = init_git_project(
            project,
            {"src/app.py": "def f(): return 1\n", "tests/test_a.py": "def test_1(): assert True\n"},
        )
        xml = '<testsuite name="pytest" time="1.0"><testcase classname="tests.test_a" name="test_1" time="0.1" /></testsuite>'.encode()
        start_simple_optimize_run(binary, project, write_manifest(root / "b", base_rev, "serial", "b.xml", xml))
        cand_rev = commit_files(project, {"tests/test_a.py": "def test_1(): assert 1 == 1\n"}, "edit test")
        after_m = write_manifest(root / "a", cand_rev, "serial", "a.xml", xml)

        r_no_cand = run_xpd(binary, ["optimize", "finish", "--format", "json"], cwd=project)
        if r_no_cand.returncode == 0:
            raise SliceAssertionError("S16: finish omitting --pytest-capture must be rejected")

        r_rev = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(after_m), "--format", "json"], cwd=project)
        digest = json.loads(r_rev.stdout)["pytest_comparison"]["comparison_digest"]

        r_stale = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(after_m), "--ack-workload", "0" * 64, "--reason", "reviewed", "--format", "json"],
            cwd=project,
        )
        if r_stale.returncode == 0:
            raise SliceAssertionError("S16: stale acknowledgement digest must be rejected")

        r_empty = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(after_m), "--ack-workload", digest, "--reason", "   ", "--format", "json"],
            cwd=project,
        )
        if r_empty.returncode == 0:
            raise SliceAssertionError("S16: empty acknowledgement reason must be rejected")

        hard_xml = '<testsuite name="pytest" time="1.0"></testsuite>'.encode()
        hard_m = write_manifest(root / "hard", cand_rev, "serial", "h.xml", hard_xml)
        r_h1 = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(hard_m), "--format", "json"], cwd=project)
        hard_digest = json.loads(r_h1.stdout)["pytest_comparison"]["comparison_digest"]
        r_h2 = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(hard_m), "--ack-workload", hard_digest, "--reason", "try force", "--format", "json"],
            cwd=project,
        )
        if r_h2.returncode == 0:
            raise SliceAssertionError("S16: hard blocker must still be rejected even with matching digest and reason")

        st_open = parse_json_output(run_xpd(binary, ["optimize", "status", "--format", "json"], cwd=project), "S16")
        if st_open["run"]["finished"] is not False:
            raise SliceAssertionError("S16: rejected finish attempts must leave run open")

        fin_ok = parse_json_output(
            run_xpd(
                binary,
                ["optimize", "finish", "--pytest-capture", str(after_m), "--ack-workload", digest, "--reason", "reviewed test edit", "--format", "json"],
                cwd=project,
            ),
            "S16",
        )
        pf = fin_ok["run"]["pytest_finish"]
        if not fin_ok["run"]["finished"] or pf.get("verdict") != "reviewed_workload_change":
            raise SliceAssertionError(f"S16: expected verdict='reviewed_workload_change', got {pf}")
        if pf.get("acknowledgement", {}).get("digest") != digest or pf.get("acknowledgement", {}).get("reason") != "reviewed test edit":
            raise SliceAssertionError(f"S16: acknowledgement metadata mismatch: {pf}")
        return {"digest": digest, "verdict": pf["verdict"]}


def verify_s17(binary: Path, input_dir: Path) -> dict[str, Any]:
    """Replay both 5,091-case historical captures across actual commits in a disposable scikit-power clone."""
    consumer = Path("/home/bsa/src/scikit-power")
    base_rev = "43ae48cc30978905fcdd63b6d7b86516b1bd6108"
    cand_rev = "04b7e19496333f147437c5db7af38f3107f5b56d"
    base_xml = (input_dir / "baseline-junit.xml").read_bytes()
    base_log = (input_dir / "baseline-pytest.txt").read_bytes()
    after_xml = (input_dir / "after-junit.xml").read_bytes()
    after_log = (input_dir / "after-pytest.txt").read_bytes()

    with tempfile.TemporaryDirectory(prefix="xpd-s17-") as tmp:
        root = Path(tmp)
        checkout = root / "consumer"
        subprocess.run(["git", "clone", "--quiet", "--no-checkout", str(consumer), str(checkout)], check=True)
        subprocess.run(["git", "-C", str(checkout), "checkout", "--quiet", base_rev], check=True)
        base_m = write_manifest(root / "m_base", base_rev, "serial", "base.xml", base_xml, log_name="base.txt", log_bytes=base_log)
        after_m = write_manifest(root / "m_after", cand_rev, "serial", "after.xml", after_xml, log_name="after.txt", log_bytes=after_log)

        st = run_xpd(
            binary,
            [
                "optimize",
                "start",
                "src/skpower",
                "--bench",
                "python3 -c 'pass'",
                "--bench-runs",
                "2",
                "--pytest-capture",
                str(base_m),
                "--format",
                "json",
            ],
            cwd=checkout,
        )
        if st.returncode != 0:
            raise SliceAssertionError(f"S17: start failed on disposable baseline checkout: {st.stderr[:400]}")

        subprocess.run(["git", "-C", str(checkout), "checkout", "--quiet", cand_rev], check=True)
        fin = run_xpd(
            binary,
            ["optimize", "finish", "--pytest-capture", str(after_m), "--format", "json"],
            cwd=checkout,
        )
        if fin.returncode == 0:
            raise SliceAssertionError("S17: unacknowledged historical finish must require review (never auto-approve)")
        comp = json.loads(fin.stdout).get("pytest_comparison")
        if not isinstance(comp, dict):
            raise SliceAssertionError(f"S17: missing pytest_comparison: {fin.stdout[:400]}")
        if comp.get("verdict") != "review_required":
            raise SliceAssertionError(f"S17: expected verdict='review_required', got {comp.get('verdict')}")
        if comp.get("baseline_passed") != 5032 or comp.get("baseline_skipped") != 59:
            raise SliceAssertionError(f"S17: baseline counts mismatch: {comp.get('baseline_passed')}/{comp.get('baseline_skipped')}")
        if comp.get("candidate_passed") != 5032 or comp.get("candidate_skipped") != 59:
            raise SliceAssertionError(f"S17: candidate counts mismatch: {comp.get('candidate_passed')}/{comp.get('candidate_skipped')}")
        if len(comp.get("reconciled_sklearn_pairs", [])) != 205:
            raise SliceAssertionError(f"S17: expected 205 reconciled sklearn pairs, got {len(comp.get('reconciled_sklearn_pairs', []))}")
        if len(comp.get("distinct_constructor_changes", [])) != 5:
            raise SliceAssertionError(f"S17: expected 5 distinct constructor changes, got {comp.get('distinct_constructor_changes')}")
        if comp.get("missing_cases") or comp.get("new_skips") or comp.get("failures") or comp.get("errors"):
            raise SliceAssertionError("S17: expected 0 lost checks / 0 new skips / 0 failures / 0 errors")

        raw_diff = subprocess.check_output(
            ["git", "-C", str(checkout), "diff-tree", "-r", "--no-commit-id", "--raw", "--no-renames", base_rev, cand_rev],
            text=True,
        )
        expected_test_paths = sorted(
            line.split("\t", 1)[1]
            for line in raw_diff.splitlines()
            if line.split("\t", 1)[1].startswith("tests/")
        )
        obs_paths = [b["path"] for b in comp.get("changed_source_blobs", [])]
        if obs_paths != expected_test_paths:
            raise SliceAssertionError(f"S17: changed_source_blobs {obs_paths} != git diff-tree {expected_test_paths}")
        return {
            "reconciled_pairs": 205,
            "distinct_constructors": 5,
            "changed_test_blobs": obs_paths,
            "comparison_digest": comp["comparison_digest"],
        }


def verify_s21(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Interrupted/repeated finish and concurrent clients: at most one finish succeeds, missing evidence cannot bypass."""
    with tempfile.TemporaryDirectory(prefix="xpd-s21-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        rev = init_git_project(project, {"src/app.py": "def f(): return 1\n"})
        xml = '<testsuite name="pytest" time="1.0"><testcase classname="tests.t" name="test_1" time="0.1" /></testsuite>'.encode()
        base_m = write_manifest(root / "b", rev, "serial", "b.xml", xml)
        after_m = write_manifest(root / "a", rev, "serial", "a.xml", xml)
        start_simple_optimize_run(binary, project, base_m)

        omit = run_xpd(binary, ["optimize", "finish", "--format", "json"], cwd=project)
        if omit.returncode == 0:
            raise SliceAssertionError("S21: omitting --pytest-capture bypassed opted-in baseline")

        p1 = subprocess.Popen(
            [str(binary), "optimize", "finish", "--pytest-capture", str(after_m), "--format", "json"],
            cwd=project,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        p2 = subprocess.Popen(
            [str(binary), "optimize", "finish", "--pytest-capture", str(after_m), "--format", "json"],
            cwd=project,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        o1, e1 = p1.communicate(timeout=30)
        o2, e2 = p2.communicate(timeout=30)
        codes = [p1.returncode, p2.returncode]
        if codes.count(0) != 1:
            raise SliceAssertionError(f"S21: expected exactly 1 concurrent finish to succeed, got codes={codes}, e1={e1[:200]}, e2={e2[:200]}")

        replay = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(after_m), "--format", "json"], cwd=project)
        if replay.returncode == 0:
            raise SliceAssertionError("S21: replaying finish after completion must fail without duplicate receipt")

        st = parse_json_output(run_xpd(binary, ["optimize", "status", "--format", "json"], cwd=project), "S21")
        if not st["run"]["finished"] or st["run"]["pytest_finish"]["verdict"] != "unchanged_workload":
            raise SliceAssertionError(f"S21: final status corrupted after concurrent finish: {st}")
        return {"concurrent_codes": codes, "replay_rejected": True}


def verify_s18(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Fresh benchmark retains raw ordered samples (excluding warmup) with units; legacy ledger reports raw samples unavailable."""
    with tempfile.TemporaryDirectory(prefix="xpd-s18-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        init_git_project(project, {"src/app.py": "def work(n):\n    return sum(range(n))\n"})
        st = parse_json_output(
            run_xpd(
                binary,
                [
                    "optimize",
                    "start",
                    "src",
                    "--bench",
                    "python3 -c 'import src.app; src.app.work(1000)'",
                    "--bench-runs",
                    "3",
                    "--format",
                    "json",
                ],
                cwd=project,
            ),
            "S18",
        )
        baseline = st["run"]["bench"]["baseline"]
        samples = baseline.get("samples_ms")
        if not isinstance(samples, list) or len(samples) != 3:
            raise SliceAssertionError(f"S18: expected 3 raw samples_ms, got {baseline}")
        if baseline.get("unit") != "ms":
            raise SliceAssertionError(f"S18: expected unit='ms', got {baseline.get('unit')!r}")
        ordered = sorted(samples)
        if abs(baseline["min_ms"] - ordered[0]) > 0.011 or abs(baseline["max_ms"] - ordered[-1]) > 0.011:
            raise SliceAssertionError(f"S18: min/max mismatch with samples {samples}: {baseline}")
        if abs(baseline["median_ms"] - ordered[1]) > 0.011:
            raise SliceAssertionError(f"S18: median mismatch with samples {samples}: {baseline}")

        legacy_copy = root / "legacy"
        shutil.copytree(Path("/home/bsa/scratch/xpd-pytest-tdd-receipts/legacy-repo"), legacy_copy)
        leg_json = parse_json_output(
            run_xpd(binary, ["optimize", "status", "--format", "json"], cwd=legacy_copy),
            "S18",
        )
        leg_base = leg_json["run"]["bench"]["baseline"]
        if leg_base.get("samples_ms") is not None:
            raise SliceAssertionError(f"S18: legacy ledger must not invent samples_ms: {leg_base}")
        leg_text = run_xpd(binary, ["optimize", "status", "--format", "text"], cwd=legacy_copy)
        if leg_text.returncode != 0 or "raw samples unavailable" not in leg_text.stdout:
            raise SliceAssertionError(
                f"S18: legacy ledger text must say 'raw samples unavailable'; got:\n{leg_text.stdout[:500]}"
            )
        return {"fresh_samples": samples, "legacy_samples": leg_base.get("samples_ms")}


def verify_s19(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Structured verdict for overlap vs slower-median rejection preserving exact precedence."""
    xtask = binary.parent / "examples" / "xtask"
    if not xtask.is_file():
        raise SliceAssertionError(f"S19: xtask differential verifier missing at {xtask}")

    overlap_payload = {
        "before": {
            "median_ms": 57066.73,
            "min_ms": 56956.45,
            "max_ms": 57177.01,
            "runs": 2,
            "samples_ms": [56956.45, 57177.01],
            "unit": "ms",
        },
        "after": {
            "median_ms": 54595.65,
            "min_ms": 47930.51,
            "max_ms": 61260.80,
            "runs": 2,
            "samples_ms": [47930.51, 61260.80],
            "unit": "ms",
        },
    }
    res_ov = run_xpd(xtask, ["judge-timing", "--json", json.dumps(overlap_payload)], cwd=binary.parent)
    ov = parse_json_output(res_ov, "S19")
    if ov.get("kept") is not False or ov.get("verdict") != "inconclusive_overlap":
        raise SliceAssertionError(f"S19: overlap case must return inconclusive_overlap (kept=false), got {ov}")
    if abs(ov.get("before_spread_ms", -1) - (57177.01 - 56956.45)) > 0.02:
        raise SliceAssertionError(f"S19: before_spread_ms wrong: {ov}")
    if abs(ov.get("after_spread_ms", -1) - (61260.80 - 47930.51)) > 0.02:
        raise SliceAssertionError(f"S19: after_spread_ms wrong: {ov}")

    slower_payload = {
        "before": {
            "median_ms": 57066.73,
            "min_ms": 56956.45,
            "max_ms": 57177.01,
            "runs": 2,
            "samples_ms": [56956.45, 57177.01],
            "unit": "ms",
        },
        "after": {
            "median_ms": 58500.0,
            "min_ms": 55000.0,
            "max_ms": 62000.0,
            "runs": 2,
            "samples_ms": [55000.0, 62000.0],
            "unit": "ms",
        },
    }
    res_sl = run_xpd(xtask, ["judge-timing", "--json", json.dumps(slower_payload)], cwd=binary.parent)
    sl = parse_json_output(res_sl, "S19")
    if sl.get("kept") is not False or sl.get("verdict") != "insufficient_speedup":
        raise SliceAssertionError(f"S19: slower median must retain median rejection (insufficient_speedup), not overlap: {sl}")
    return {"overlap_verdict": ov["verdict"], "slower_verdict": sl["verdict"]}


def verify_s20(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Boundary cases via differential verifier (no sleeps): 2% kept, <2% not kept, touching not kept + real public gate."""
    xtask = binary.parent / "examples" / "xtask"
    if not xtask.is_file():
        raise SliceAssertionError(f"S20: xtask differential verifier missing at {xtask}")
    cases = [
        ("exact_2pct", [100.0, 100.0], [98.0, 98.0], True, "kept"),
        ("under_2pct", [100.0, 100.0], [98.1, 98.1], False, "insufficient_speedup"),
        ("touching", [100.0, 100.0], [90.0, 100.0], False, "inconclusive_overlap"),
    ]
    observed = {}
    for name, b_range, a_range, exp_kept, exp_verdict in cases:
        payload = {
            "before": {
                "median_ms": (b_range[0] + b_range[1]) / 2.0,
                "min_ms": b_range[0],
                "max_ms": b_range[1],
                "runs": 2,
                "samples_ms": b_range,
                "unit": "ms",
            },
            "after": {
                "median_ms": (a_range[0] + a_range[1]) / 2.0,
                "min_ms": a_range[0],
                "max_ms": a_range[1],
                "runs": 2,
                "samples_ms": a_range,
                "unit": "ms",
            },
        }
        res = parse_json_output(
            run_xpd(xtask, ["judge-timing", "--json", json.dumps(payload)], cwd=binary.parent),
            "S20",
        )
        if res.get("kept") is not exp_kept or res.get("verdict") != exp_verdict:
            raise SliceAssertionError(
                f"S20: boundary {name} expected kept={exp_kept}, verdict={exp_verdict}; got {res}"
            )
        observed[name] = res["verdict"]

    with tempfile.TemporaryDirectory(prefix="xpd-s20-") as tmp:
        root = Path(tmp)
        project = root / "proj"
        init_git_project(
            project,
            {
                "src/work.py": "def work():\n    return sum(i * i for i in range(60000))\n",
            },
        )
        st = run_xpd(
            binary,
            [
                "optimize",
                "start",
                "src",
                "--bench",
                "python3 -c 'import src.work; src.work.work()'",
                "--bench-runs",
                "3",
                "--format",
                "json",
            ],
            cwd=project,
        )
        if st.returncode != 0:
            raise SliceAssertionError(f"S20: real benchmark start failed: {st.stderr[:300]}")
        plan_file = root / "plan.json"
        plan_file.write_text(
            json.dumps({"fixes": [{"id": "noop-check", "title": "Check no-op rejection", "goal": "faster"}]}),
            encoding="utf-8",
        )
        pl = run_xpd(binary, ["optimize", "plan", str(plan_file), "--format", "json"], cwd=project)
        if pl.returncode != 0:
            raise SliceAssertionError(f"S20: plan failed: {pl.stderr[:300]}")
        commit_files(project, {"src/work.py": "def work():\n    return sum(i * i for i in range(60000))\n\nX = 1\n"}, "no speedup")
        gate_json = run_xpd(binary, ["optimize", "gate", "noop-check", "--format", "json"], cwd=project)
        if gate_json.returncode == 0:
            raise SliceAssertionError("S20: no-op commit should not pass faster gate")
        gj = json.loads(gate_json.stdout)
        verdicts = gj["run"]["rounds"][0][0].get("timing_verdicts", [])
        if not verdicts or verdicts[-1]["verdict"] not in ("insufficient_speedup", "inconclusive_overlap", "regressed"):
            raise SliceAssertionError(f"S20: structured timing_verdicts missing on gate JSON: {gj['run']['rounds']}")
        st_text = run_xpd(binary, ["optimize", "status", "--format", "text"], cwd=project)
        if st_text.returncode != 0 or verdicts[-1]["verdict"] not in st_text.stdout:
            raise SliceAssertionError(f"S20: status text missing verdict {verdicts[-1]['verdict']!r}:\n{st_text.stdout[:500]}")
        observed["public_gate_verdict"] = verdicts[-1]["verdict"]
    return observed


def run_real_pytest(project: Path, xml_path: Path, log_path: Path) -> int:
    res = subprocess.run(
        [
            "uv",
            "run",
            "--no-project",
            "--with",
            "pytest",
            "--with",
            "hypothesis",
            "python",
            "-m",
            "pytest",
            "-vv",
            "--durations=0",
            "--hypothesis-show-statistics",
            f"--junitxml={xml_path}",
        ],
        cwd=project,
        check=False,
        capture_output=True,
        text=True,
    )
    log_path.write_text(res.stdout + ("\n" + res.stderr if res.stderr else ""), encoding="utf-8")
    return res.returncode


def verify_s22(binary: Path, input_dir: Path) -> dict[str, Any]:
    """Controlled latency gate: 1 priming + 5 fresh sequential release runs on 5,091-case baseline, each < 1.000s."""
    consumer = Path("/home/bsa/src/scikit-power")
    baseline_rev = "43ae48cc30978905fcdd63b6d7b86516b1bd6108"
    base_xml = (input_dir / "baseline-junit.xml").read_bytes()
    base_log = (input_dir / "baseline-pytest.txt").read_bytes()
    with tempfile.TemporaryDirectory(prefix="xpd-s22-") as tmp:
        root = Path(tmp)
        checkout = root / "consumer"
        subprocess.run(["git", "clone", "--quiet", "--no-checkout", str(consumer), str(checkout)], check=True)
        subprocess.run(["git", "-C", str(checkout), "checkout", "--quiet", baseline_rev], check=True)
        manifest = write_manifest(
            root / "manifests",
            baseline_rev,
            "serial",
            "baseline-junit.xml",
            base_xml,
            log_name="baseline-pytest.txt",
            log_bytes=base_log,
            manifest_name="BASE.json",
        )
        argv = [
            "optimize",
            "tests",
            "--pytest-capture",
            str(manifest),
            "--group-by",
            "module",
            "--packet",
            "1",
            "--format",
            "json",
        ]
        prime = run_xpd(binary, argv, cwd=checkout)
        parse_json_output(prime, "S22")

        wall_times: list[float] = []
        for _ in range(5):
            started = time.perf_counter()
            res = run_xpd(binary, argv, cwd=checkout)
            elapsed = time.perf_counter() - started
            parse_json_output(res, "S22")
            wall_times.append(round(elapsed, 4))

        no_cap_started = time.perf_counter()
        no_cap_res = run_xpd(binary, ["optimize", "tests", "--group-by", "module", "--packet", "1", "--format", "json"], cwd=checkout)
        no_cap_elapsed = round(time.perf_counter() - no_cap_started, 4)

        sorted_times = sorted(wall_times)
        median = sorted_times[2]
        if any(t >= 1.0 for t in wall_times) or median >= 1.0:
            raise SliceAssertionError(
                f"S22: latency gate missed (<1.000s required): runs={wall_times}, median={median}, scan_only={no_cap_elapsed}"
            )
        return {
            "runs_s": wall_times,
            "median_s": median,
            "scan_only_s": no_cap_elapsed if no_cap_res.returncode == 0 else None,
        }


def verify_s23(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Independent tiny real-pytest project proving unchanged, review_required, and hard_blocked with zero scikit-power bytes."""
    with tempfile.TemporaryDirectory(prefix="xpd-s23-") as tmp:
        root = Path(tmp)
        project = root / "tiny"
        base_rev = init_git_project(
            project,
            {
                ".gitignore": "__pycache__/\n*.pyc\n.pytest_cache/\n.hypothesis/\n",
                "src/calc.py": "def total(n: int) -> int:\n    s = 0\n    for i in range(n):\n        s += i\n    return s\n",
                "tests/test_calc.py": (
                    "import pytest\n"
                    "from hypothesis import given, settings, strategies as st\n"
                    "from src.calc import total\n\n"
                    "class ClassA:\n"
                    "    def test_same(self):\n"
                    "        assert total(5) == 10\n\n"
                    "class ClassB:\n"
                    "    def test_same(self):\n"
                    "        assert total(4) == 6\n\n"
                    "@pytest.mark.parametrize('val', [1, 2])\n"
                    "def test_param(val):\n"
                    "    assert total(val) >= 0\n\n"
                    "@pytest.mark.skip(reason='baseline skip')\n"
                    "def test_skipped():\n"
                    "    assert False\n\n"
                    "@pytest.mark.parametrize('label', ['DemoEst(steps=10)-check_fit'])\n"
                    "def test_estimator_passes_sklearn_checks(label):\n"
                    "    assert label.endswith('check_fit')\n\n"
                    "@settings(max_examples=10)\n"
                    "@given(st.integers(min_value=0, max_value=20))\n"
                    "def test_prop_nonneg(n):\n"
                    "    assert total(n) >= 0\n"
                ),
            },
        )
        base_dir = root / "cap_base"
        base_dir.mkdir()
        rc = run_real_pytest(project, base_dir / "base.xml", base_dir / "base.txt")
        if rc != 0:
            raise SliceAssertionError(f"S23: real pytest baseline exited {rc}: {(base_dir / 'base.txt').read_text()[:400]}")
        base_m = write_manifest(
            base_dir,
            base_rev,
            "serial",
            "base.xml",
            (base_dir / "base.xml").read_bytes(),
            log_name="base.txt",
            log_bytes=(base_dir / "base.txt").read_bytes(),
        )
        rank = parse_json_output(
            run_xpd(binary, ["optimize", "tests", "--pytest-capture", str(base_m), "--group-by", "module", "--packet", "1", "--format", "json"], cwd=project),
            "S23",
        )
        if not rank["pytest"]["hypothesis"]["sections"]:
            raise SliceAssertionError("S23: real pytest Hypothesis section was not parsed")

        if start_simple_optimize_run(binary, project, base_m).returncode != 0:
            raise SliceAssertionError("S23: optimize start failed on tiny real pytest project")

        prod_rev = commit_files(project, {"src/calc.py": "def total(n: int) -> int:\n    return n * (n - 1) // 2\n"}, "prod speedup")
        prod_dir = root / "cap_prod"
        prod_dir.mkdir()
        if run_real_pytest(project, prod_dir / "prod.xml", prod_dir / "prod.txt") != 0:
            raise SliceAssertionError("S23: real pytest failed after prod speedup")
        prod_m = write_manifest(
            prod_dir,
            prod_rev,
            "serial",
            "prod.xml",
            (prod_dir / "prod.xml").read_bytes(),
            log_name="prod.txt",
            log_bytes=(prod_dir / "prod.txt").read_bytes(),
        )
        fin_unchanged = parse_json_output(
            run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(prod_m), "--format", "json"], cwd=project),
            "S23",
        )
        if fin_unchanged["run"]["pytest_finish"]["verdict"] != "unchanged_workload":
            raise SliceAssertionError(f"S23: prod-only edit must be unchanged_workload, got {fin_unchanged['run']['pytest_finish']}")

        if run_xpd(
            binary,
            ["optimize", "start", "src", "--restart", "--bench", "python3 -c 'pass'", "--bench-runs", "2", "--pytest-capture", str(prod_m), "--format", "json"],
            cwd=project,
        ).returncode != 0:
            raise SliceAssertionError("S23: restart for constructor-change check failed")
        ctor_rev = commit_files(
            project,
            {
                "tests/test_calc.py": (project / "tests/test_calc.py").read_text(encoding="utf-8").replace(
                    "DemoEst(steps=10)-check_fit", "DemoEst(steps=5)-check_fit"
                )
            },
            "shrink constructor",
        )
        ctor_dir = root / "cap_ctor"
        ctor_dir.mkdir()
        if run_real_pytest(project, ctor_dir / "ctor.xml", ctor_dir / "ctor.txt") != 0:
            raise SliceAssertionError("S23: real pytest failed after constructor edit")
        ctor_m = write_manifest(
            ctor_dir,
            ctor_rev,
            "serial",
            "ctor.xml",
            (ctor_dir / "ctor.xml").read_bytes(),
            log_name="ctor.txt",
            log_bytes=(ctor_dir / "ctor.txt").read_bytes(),
        )
        r_ctor = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(ctor_m), "--format", "json"], cwd=project)
        c_ctor = json.loads(r_ctor.stdout)["pytest_comparison"]
        if r_ctor.returncode == 0 or c_ctor.get("verdict") != "review_required":
            raise SliceAssertionError(f"S23: constructor change must require review, got {c_ctor}")

        skip_rev = commit_files(
            project,
            {
                "tests/test_calc.py": (project / "tests/test_calc.py").read_text(encoding="utf-8").replace(
                    "def test_param(val):", "@pytest.mark.skip(reason='dropped')\ndef test_param(val):"
                )
            },
            "add new skip",
        )
        skip_dir = root / "cap_skip"
        skip_dir.mkdir()
        if run_real_pytest(project, skip_dir / "skip.xml", skip_dir / "skip.txt") != 0:
            raise SliceAssertionError("S23: real pytest failed after new skip")
        skip_m = write_manifest(
            skip_dir,
            skip_rev,
            "serial",
            "skip.xml",
            (skip_dir / "skip.xml").read_bytes(),
            log_name="skip.txt",
            log_bytes=(skip_dir / "skip.txt").read_bytes(),
        )
        r_skip = run_xpd(binary, ["optimize", "finish", "--pytest-capture", str(skip_m), "--format", "json"], cwd=project)
        c_skip = json.loads(r_skip.stdout)["pytest_comparison"]
        if r_skip.returncode == 0 or c_skip.get("verdict") != "hard_blocked":
            raise SliceAssertionError(f"S23: new skip on real pytest must hard-block, got {c_skip}")
        return {
            "prod_verdict": "unchanged_workload",
            "ctor_verdict": c_ctor["verdict"],
            "skip_verdict": c_skip["verdict"],
        }


def verify_s24(binary: Path, _input_dir: Path) -> dict[str, Any]:
    """Verify CLI help, reference docs, and fresh-checkout replay of the documented pytest capture example."""
    repo_root = Path(__file__).resolve().parents[2]
    for sub in (["optimize", "--help"], ["optimize", "start", "--help"], ["optimize", "finish", "--help"]):
        res = run_xpd(binary, sub, cwd=repo_root)
        if res.returncode != 0 or "--pytest-capture" not in res.stdout:
            raise SliceAssertionError(f"S24: help for {' '.join(sub)} missing --pytest-capture")
    fin_help = run_xpd(binary, ["optimize", "finish", "--help"], cwd=repo_root).stdout
    if "--ack-workload" not in fin_help or "--reason" not in fin_help:
        raise SliceAssertionError("S24: finish --help missing --ack-workload or --reason")

    doc_files = [
        repo_root / "skills/xpd/references/enhance-and-audit.md",
        repo_root / "website/reference/commands/optimize.md",
        repo_root / "website/reference/commands/optimize/start.md",
        repo_root / "website/reference/commands/optimize/finish.md",
    ]
    for doc in doc_files:
        text = doc.read_text(encoding="utf-8")
        if "--pytest-capture" not in text:
            raise SliceAssertionError(f"S24: {doc.relative_to(repo_root)} missing --pytest-capture documentation")

    opt_doc = (repo_root / "website/reference/commands/optimize.md").read_text(encoding="utf-8")
    for required in ("--ack-workload", "reviewed_workload_change", "semantic assertion equivalence"):
        if required not in opt_doc:
            raise SliceAssertionError(f"S24: optimize.md missing required doc topic {required!r}")

    with tempfile.TemporaryDirectory(prefix="xpd-s24-") as tmp:
        root = Path(tmp)
        project = root / "fresh"
        rev = init_git_project(project, {"tests/test_demo.py": "def test_demo():\n    assert True\n"})
        xml = '<testsuite name="pytest" time="1.0"><testcase classname="tests.test_demo" name="test_demo" time="0.25" /></testsuite>'.encode()
        manifest = write_manifest(root / "cap", rev, "serial", "run.xml", xml)
        replay = parse_json_output(
            run_xpd(
                binary,
                ["optimize", "tests", "--pytest-capture", str(manifest), "--group-by", "module", "--packet", "1", "--format", "json"],
                cwd=project,
            ),
            "S24",
        )
        if replay["packet"]["cluster"]["label"] != "tests/test_demo.py":
            raise SliceAssertionError(f"S24: fresh-checkout documented example replay failed: {replay['packet']}")
    return {"docs_checked": [str(p.relative_to(repo_root)) for p in doc_files], "replay_passed": True}


SLICES = {
    "S02": verify_s02,
    "S03": verify_s03,
    "S04": verify_s04,
    "S05": verify_s05,
    "S06": verify_s06,
    "S07": verify_s07,
    "S08": verify_s08,
    "S09": verify_s09,
    "S10": verify_s10,
    "S11": verify_s11,
    "S12": verify_s12,
    "S13": verify_s13,
    "S14": verify_s14,
    "S15": verify_s15,
    "S16": verify_s16,
    "S17": verify_s17,
    "S18": verify_s18,
    "S19": verify_s19,
    "S20": verify_s20,
    "S21": verify_s21,
    "S22": verify_s22,
    "S23": verify_s23,
    "S24": verify_s24,
}


def drop_git_environment() -> None:
    """Drop every GIT_ variable exported when invoked inside a git hook."""
    for key in [k for k in os.environ if k.startswith("GIT_")]:
        os.environ.pop(key, None)


def main() -> int:
    drop_git_environment()
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--input-dir", required=True, type=Path)
    parser.add_argument("--filter", default="")
    parser.add_argument("--receipt-dir", type=Path, default=None)
    args = parser.parse_args()

    selected = [s.strip() for s in args.filter.split(",") if s.strip()] if args.filter else list(SLICES)
    failed = False
    for slice_id in selected:
        if slice_id not in SLICES:
            print(f"Unknown slice: {slice_id}", file=sys.stderr)
            return 2
        started = time.perf_counter()
        try:
            detail = SLICES[slice_id](args.binary.resolve(), args.input_dir.resolve())
        except SliceAssertionError as exc:
            elapsed = round(time.perf_counter() - started, 4)
            print(f"{slice_id} FAIL ({elapsed}s): {exc}", file=sys.stderr)
            print(f"{slice_id} ASSERTION")
            failed = True
            continue
        except Exception as exc:
            print(f"{slice_id} ERROR: {exc}", file=sys.stderr)
            return 2
        elapsed = round(time.perf_counter() - started, 4)
        if args.receipt_dir is not None:
            args.receipt_dir.mkdir(parents=True, exist_ok=True)
            (args.receipt_dir / f"{slice_id}.json").write_text(
                json.dumps({"slice": slice_id, "elapsed_s": elapsed, "detail": detail}, indent=2),
                encoding="utf-8",
            )
        print(f"{slice_id} PASS ({elapsed}s)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
