//! Ruff policy, runtime skip, and live overlay recomputation oracles (U08-U15).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use toml_edit::{DocumentMut, Item};

use crate::{COOLDOWN_TY_FIXTURE, Harness, SuiteEntry, has_blocking_change, xpd_json};

/// Exact ordered Ruff 0.17.6 preview-only rules `xpd doctor` opts into via `extend-select`.
const PREVIEW_EXTEND_SELECT: [&str; 16] = [
    "B901", "B909", "PLC2701", "PLE0211", "PLE1141", "PLE4703", "PLW0244", "RUF027", "RUF029",
    "RUF045", "RUF066", "RUF073", "RUF074", "RUF075", "RUF077", "RUF202",
];

/// Strict rules that an unwaived `lint.ignore` entry must never silence.
const PROTECTED_IGNORE_PROBES: [&str; 4] = ["PYI033", "RUF045", "TC004", "TC005"];

/// Exact `banned-api` keys and messages the `py314` overlay adds.
const PY314_BANS: [(&str, &str); 2] = [
    (
        "__future__.annotations",
        "Python 3.14 evaluates annotations lazily (PEP 649). Remove this import.",
    ),
    (
        "typing.TYPE_CHECKING",
        "Python 3.14 evaluates annotations lazily (PEP 649); use only for heavy/cyclic imports with # ruff: ignore[TID251].",
    ),
];

const BANNED_API_PATH: [&str; 5] = ["tool", "ruff", "lint", "flake8-tidy-imports", "banned-api"];

const REQUESTS_BAN: &str = "\n[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\"requests\".msg = \"Use httpx instead.\"\n";

/// Whether a fixture leaves `project.requires-python` out or writes the given specifier.
#[derive(Clone, Copy)]
enum Floor<'a> {
    Absent,
    Declared(&'a str),
}

/// Whether a plan is expected to activate the `py314` overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Py314 {
    Active,
    Inactive,
}

pub(crate) fn suites() -> Vec<SuiteEntry> {
    vec![
        ("ruff_u08_extend_select", case_u08_extend_select),
        ("ruff_u09_pyi033_protected", case_u09_pyi033_protected),
        ("ruff_u10_runtime_pytest_skip", case_u10_runtime_pytest_skip),
        ("ruff_u11_core_bans", case_u11_core_bans),
        (
            "ruff_u12_requires_python_py314",
            case_u12_requires_python_py314,
        ),
        (
            "ruff_u13_live_overlay_recompute",
            case_u13_live_overlay_recompute,
        ),
        (
            "ruff_u14_single_apply_fixed_point",
            case_u14_single_apply_fixed_point,
        ),
        ("ruff_u15_overlay_boundaries", case_u15_overlay_boundaries),
    ]
}

fn project_pyproject(name: &str, floor: Floor<'_>, extra: &str) -> String {
    let floor_line = match floor {
        Floor::Absent => String::new(),
        Floor::Declared(spec) => format!("requires-python = \"{spec}\"\n"),
    };
    format!(
        "[project]\nname = \"{name}\"\nversion = \"0.1.0\"\n{floor_line}{COOLDOWN_TY_FIXTURE}{extra}"
    )
}

fn write_project(h: &Harness, name: &str, pyproject: &str) -> Result<PathBuf> {
    let dir = h.repo(name)?;
    let pkg = name.replace('-', "_");
    fs::create_dir_all(dir.join("src").join(&pkg))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src").join(&pkg).join("__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_add.py"),
        format!("from {pkg} import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n"),
    )?;
    fs::write(dir.join("pyproject.toml"), pyproject)?;
    Ok(dir)
}

fn apply(h: &Harness, dir: &Path) -> Result<()> {
    let out = h.xpd(&["doctor", "--apply", "--format", "json"], dir)?;
    ensure!(
        out.status.success(),
        "`xpd doctor --apply` in {} exited {:?}: {}{}",
        dir.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn plan(h: &Harness, dir: &Path, overlay: Option<&str>) -> Result<Value> {
    let mut args = vec!["doctor", "--format", "json"];
    if let Some(list) = overlay {
        args.extend(["--overlay", list]);
    }
    xpd_json(h, dir, &args, 0)
}

fn dump_spec(h: &Harness, overlay: Option<&str>) -> Result<Value> {
    let mut args = vec!["doctor", "--dump-spec"];
    if let Some(list) = overlay {
        args.extend(["--overlay", list]);
    }
    xpd_json(h, &h.scratch, &args, 0)
}

fn assert_converged(h: &Harness, dir: &Path, label: &str) -> Result<()> {
    let check = xpd_json(h, dir, &["doctor", "--check", "--format", "json"], 0)
        .with_context(|| format!("{label}: second run must be clean"))?;
    ensure!(
        check["diff"].as_str() == Some(""),
        "{label}: second run must have an empty diff, got:\n{}",
        check["diff"]
    );
    let blocking: Vec<&Value> = check["changes"]
        .as_array()
        .context("plan missing changes")?
        .iter()
        .filter(|c| c["severity"].as_str() == Some("blocking"))
        .collect();
    ensure!(
        blocking.is_empty(),
        "{label}: second run must have zero blocking changes: {blocking:?}"
    );
    Ok(())
}

fn read_doc(dir: &Path) -> Result<DocumentMut> {
    fs::read_to_string(dir.join("pyproject.toml"))?
        .parse()
        .context("cannot parse pyproject.toml")
}

fn item_at<'a>(doc: &'a DocumentMut, path: &[&str]) -> Option<&'a Item> {
    let mut item = doc.as_item();
    for segment in path {
        item = item.get(segment)?;
    }
    Some(item)
}

fn str_array(doc: &DocumentMut, path: &[&str]) -> Vec<String> {
    item_at(doc, path)
        .and_then(Item::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn banned_map(doc: &DocumentMut, path: &[&str]) -> BTreeMap<String, String> {
    item_at(doc, path)
        .and_then(Item::as_table_like)
        .map(|table| {
            table
                .iter()
                .map(|(api, item)| {
                    let msg = item
                        .as_table_like()
                        .and_then(|t| t.get("msg"))
                        .and_then(Item::as_str)
                        .unwrap_or_default();
                    (api.to_owned(), msg.to_owned())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn root_bans(dir: &Path) -> Result<BTreeMap<String, String>> {
    Ok(banned_map(&read_doc(dir)?, &BANNED_API_PATH))
}

fn child_bans(dir: &Path) -> Result<BTreeMap<String, String>> {
    let child: DocumentMut = fs::read_to_string(dir.join("tests/ruff.toml"))?
        .parse()
        .context("cannot parse tests/ruff.toml")?;
    Ok(banned_map(
        &child,
        &["lint", "flake8-tidy-imports", "banned-api"],
    ))
}

fn edit_pyproject(dir: &Path, edit: impl FnOnce(&mut DocumentMut) -> Result<()>) -> Result<()> {
    let mut doc = read_doc(dir)?;
    edit(&mut doc)?;
    fs::write(dir.join("pyproject.toml"), doc.to_string())?;
    Ok(())
}

fn set_requires_python(dir: &Path, spec: &str) -> Result<()> {
    edit_pyproject(dir, |doc| {
        doc["project"]["requires-python"] = toml_edit::value(spec);
        Ok(())
    })?;
    let pin = dir.join(".python-version");
    if pin.is_file()
        && let Some(ver) = spec.strip_prefix(">=")
    {
        fs::write(&pin, format!("{ver}\n"))?;
    }
    Ok(())
}

/// One Ruff diagnostic reduced to its rule code, row, and message.
struct Hit {
    code: String,
    row: u64,
    message: String,
}

fn ruff_hits(h: &Harness, dir: &Path, rel: &str) -> Result<Vec<Hit>> {
    let out = h.cmd(
        "ruff",
        &["check", "--no-cache", "--output-format", "json", rel],
        dir,
    )?;
    ensure!(
        matches!(out.status.code(), Some(0 | 1)),
        "`ruff check {rel}` crashed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("`ruff check {rel}` emitted invalid JSON"))?;
    Ok(parsed
        .as_array()
        .context("ruff JSON output must be an array")?
        .iter()
        .map(|d| Hit {
            code: d["code"].as_str().unwrap_or_default().to_owned(),
            row: d["location"]["row"].as_u64().unwrap_or_default(),
            message: d["message"].as_str().unwrap_or_default().to_owned(),
        })
        .collect())
}

fn codes_of(hits: &[Hit], code: &str) -> Vec<u64> {
    hits.iter()
        .filter(|h| h.code == code)
        .map(|h| h.row)
        .collect()
}

fn overlays_of(plan: &Value) -> Result<BTreeSet<String>> {
    Ok(plan["overlays"]
        .as_array()
        .context("plan missing overlays")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect())
}

fn json_strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn case_u08_extend_select(h: &Harness) -> Result<()> {
    let catalog_out = h.cmd(
        "ruff",
        &["rule", "--all", "--output-format", "json"],
        &h.scratch,
    )?;
    ensure!(catalog_out.status.success(), "`ruff rule --all` failed");
    let catalog: Value = serde_json::from_slice(&catalog_out.stdout)?;
    let preview: BTreeMap<String, bool> = catalog
        .as_array()
        .context("ruff rule catalog must be an array")?
        .iter()
        .filter_map(|r| Some((r["code"].as_str()?.to_owned(), r["preview"].as_bool()?)))
        .collect();
    let spec = dump_spec(h, None)?;
    let dumped = json_strings(&spec["ruff"]["extend_select"]);
    for code in &dumped {
        ensure!(
            preview.get(code) == Some(&true),
            "dump-spec extend_select `{code}` is not a preview=true rule in the live Ruff catalog (preview={:?})",
            preview.get(code)
        );
    }
    ensure!(
        dumped == PREVIEW_EXTEND_SELECT,
        "dump-spec extend_select must equal the exact 16 preview rules, got {dumped:?}"
    );

    let fresh = write_project(
        h,
        "ruff-u08-fresh",
        &project_pyproject("ruff-u08-fresh", Floor::Declared(">=3.14"), ""),
    )?;
    let drifted = write_project(
        h,
        "ruff-u08-drifted",
        &project_pyproject(
            "ruff-u08-drifted",
            Floor::Declared(">=3.14"),
            "\n[tool.ruff.lint]\nextend-select = [\"PYI033\", \"RUF027\", \"B901\", \"RUF027\"]\n",
        ),
    )?;
    for dir in [&fresh, &drifted] {
        apply(h, dir)?;
        let written = str_array(&read_doc(dir)?, &["tool", "ruff", "lint", "extend-select"]);
        ensure!(
            written == PREVIEW_EXTEND_SELECT,
            "{}: applied extend-select must be the exact ordered 16 preview rules, got {written:?}",
            dir.display()
        );
        assert_converged(h, dir, "U08")?;
    }
    Ok(())
}

fn case_u09_pyi033_protected(h: &Harness) -> Result<()> {
    let spec = dump_spec(h, None)?;
    let ruff = &spec["ruff"];
    ensure!(
        json_strings(&ruff["select"]) == ["ALL"],
        "ruff.select must stay [\"ALL\"]"
    );
    ensure!(
        ruff["preview"] == true
            && ruff["explicit_preview_rules"] == true
            && ruff["format_preview"] == false,
        "lint preview + explicit-preview-rules on, formatter preview off"
    );
    let ignore = json_strings(&ruff["ignore"]);
    for code in ["TC001", "TC002", "TC003"] {
        ensure!(
            ignore.iter().any(|c| c == code),
            "ruff.ignore must keep `{code}`"
        );
    }
    for code in PROTECTED_IGNORE_PROBES {
        ensure!(
            !ignore.iter().any(|c| c == code),
            "ruff.ignore must not hold `{code}`"
        );
    }

    let dir = write_project(
        h,
        "ruff-u09",
        &project_pyproject("ruff-u09", Floor::Declared(">=3.14"), ""),
    )?;
    apply(h, &dir)?;
    let clean = fs::read_to_string(dir.join("pyproject.toml"))?;
    for code in PROTECTED_IGNORE_PROBES {
        edit_pyproject(&dir, |doc| {
            let ignore = doc["tool"]["ruff"]["lint"]["ignore"]
                .as_array_mut()
                .context("applied lint.ignore must be an array")?;
            ignore.push(code);
            Ok(())
        })?;
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)
            .with_context(|| format!("unwaived ignore of `{code}` must exit 1"))?;
        let id = format!("ruff:forbid-ignore:{code}");
        ensure!(
            has_blocking_change(&check, &id),
            "unwaived ignore of `{code}` must raise blocking `{id}`"
        );
        fs::write(dir.join("pyproject.toml"), &clean)?;
    }
    assert_converged(h, &dir, "U09 control")?;

    let pkg = dir.join("src/ruff_u09");
    fs::write(pkg.join("legacy.py"), "x = 1  # type: int\n")?;
    fs::write(pkg.join("modern.py"), "x: int = 1\n")?;
    let legacy = codes_of(&ruff_hits(h, &dir, "src/ruff_u09/legacy.py")?, "PYI033");
    ensure!(
        legacy == [1],
        "live Ruff must emit exactly one PYI033 at line 1 of `x = 1  # type: int`, got {legacy:?}"
    );
    let modern = codes_of(&ruff_hits(h, &dir, "src/ruff_u09/modern.py")?, "PYI033");
    ensure!(
        modern.is_empty(),
        "live Ruff must emit zero PYI033 on `x: int = 1`, got {modern:?}"
    );
    Ok(())
}

const CONDITIONAL_SKIP_SRC: &str = "import sys\n\nimport pytest\n\n\ndef gate() -> None:\n    if sys.platform == \"win32\":\n        pytest.skip(\"needs fork\")\n";

const CONDITIONAL_SKIP_TEST: &str = "import sys\n\nimport pytest\n\n\ndef test_gate() -> None:\n    if sys.platform == \"win32\":\n        pytest.skip(\"needs fork\")\n    assert sys.platform\n";

fn case_u10_runtime_pytest_skip(h: &Harness) -> Result<()> {
    let spec = dump_spec(h, None)?;
    let banned = spec["ruff"]["banned_api"]
        .as_object()
        .context("dump-spec missing ruff.banned_api")?;
    ensure!(
        !banned.contains_key("pytest.skip"),
        "strict core banned_api must allow runtime pytest.skip()"
    );

    let stale =
        format!("{REQUESTS_BAN}\"pytest.skip\".msg = \"arbitrary text from an older doctor\"\n");
    let dir = write_project(
        h,
        "ruff-u10",
        &project_pyproject("ruff-u10", Floor::Declared(">=3.14"), &stale),
    )?;
    fs::write(
        dir.join("tests/ruff.toml"),
        "extend = \"../pyproject.toml\"\n\n[lint.flake8-tidy-imports.banned-api]\n\"pytest.skip\".msg = \"old child text\"\n",
    )?;
    let planned = plan(h, &dir, None)?;
    ensure!(
        has_blocking_change(&planned, "ruff:banned-api-retired:pytest.skip"),
        "plan must retire the stale root pytest.skip ban as blocking drift"
    );
    apply(h, &dir)?;
    let root = root_bans(&dir)?;
    let child = child_bans(&dir)?;
    for (label, map) in [
        ("root pyproject.toml", &root),
        ("child tests/ruff.toml", &child),
    ] {
        ensure!(
            !map.contains_key("pytest.skip"),
            "{label} must drop pytest.skip regardless of message: {map:?}"
        );
        ensure!(
            map.get("requests").map(String::as_str) == Some("Use httpx instead."),
            "{label} must keep the project-owned requests ban"
        );
        ensure!(
            map.contains_key("pytest.importorskip"),
            "{label} must keep pytest.importorskip banned"
        );
    }
    assert_converged(h, &dir, "U10")?;

    fs::write(dir.join("src/ruff_u10/gate.py"), CONDITIONAL_SKIP_SRC)?;
    fs::write(dir.join("tests/test_gate.py"), CONDITIONAL_SKIP_TEST)?;
    for rel in ["src/ruff_u10/gate.py", "tests/test_gate.py"] {
        let rows = codes_of(&ruff_hits(h, &dir, rel)?, "TID251");
        ensure!(
            rows.is_empty(),
            "conditional pytest.skip() in `{rel}` must not trigger TID251, got rows {rows:?}"
        );
    }
    Ok(())
}

const BANNED_CALLS: &str = "import _pytest.monkeypatch\nimport pytest\nimport requests\n\n\n@pytest.mark.skip(reason=\"later\")\ndef test_a(mp: pytest.MonkeyPatch) -> None:\n    pytest.importorskip(\"foo\")\n    pytest.xfail(\"broken\")\n";

const BANNED_CALL_ROWS: [(&str, u64); 6] = [
    ("_pytest.monkeypatch", 1),
    ("requests", 3),
    ("pytest.mark.skip", 6),
    ("pytest.MonkeyPatch", 7),
    ("pytest.importorskip", 8),
    ("pytest.xfail", 9),
];

fn case_u11_core_bans(h: &Harness) -> Result<()> {
    let dir = write_project(
        h,
        "ruff-u11",
        &project_pyproject("ruff-u11", Floor::Declared(">=3.14"), REQUESTS_BAN),
    )?;
    apply(h, &dir)?;
    fs::write(dir.join("tests/test_bans.py"), BANNED_CALLS)?;
    fs::write(dir.join("src/ruff_u11/bans.py"), BANNED_CALLS)?;
    for rel in ["tests/test_bans.py", "src/ruff_u11/bans.py"] {
        let hits = ruff_hits(h, &dir, rel)?;
        for (api, row) in BANNED_CALL_ROWS {
            let needle = format!("`{api}` is banned");
            ensure!(
                hits.iter().any(|hit| hit.code == "TID251"
                    && hit.row == row
                    && hit.message.contains(&needle)),
                "`{rel}` must raise TID251 `{needle}` at line {row}; TID251 rows: {:?}",
                codes_of(&hits, "TID251")
            );
        }
    }

    let spec = dump_spec(h, Some("py314"))?;
    let mut expected: BTreeMap<String, String> = spec["ruff"]["banned_api"]
        .as_object()
        .context("dump-spec missing ruff.banned_api")?
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
        .collect();
    expected.insert("requests".to_owned(), "Use httpx instead.".to_owned());
    let root = root_bans(&dir)?;
    ensure!(
        root == expected,
        "root banned-api must equal strict core + py314 + project requests ban\nexpected {expected:?}\ngot {root:?}"
    );
    Ok(())
}

const PY314_VARIANTS: [(&str, Floor<'static>, Py314); 10] = [
    ("ge313", Floor::Declared(">=3.13"), Py314::Inactive),
    ("ge314", Floor::Declared(">=3.14"), Py314::Active),
    ("ge315", Floor::Declared(">=3.15"), Py314::Active),
    ("eq314star", Floor::Declared("==3.14.*"), Py314::Active),
    (
        "ge314ne3141",
        Floor::Declared(">=3.14,!=3.14.1"),
        Py314::Active,
    ),
    ("gt313", Floor::Declared(">3.13"), Py314::Inactive),
    ("lt315", Floor::Declared("<3.15"), Py314::Inactive),
    ("absent", Floor::Absent, Py314::Inactive),
    (
        "invalid",
        Floor::Declared(">=three.fourteen"),
        Py314::Inactive,
    ),
    ("ge39", Floor::Declared(">=3.9"), Py314::Inactive),
];

const WAIVE_REQUIRES_PYTHON: &str = "\n[tool.xpd.doctor]\n\n[[tool.xpd.doctor.waivers]]\nid = \"packaging:requires-python\"\nreason = \"floor left to the consumer\"\n";

fn case_u12_requires_python_py314(h: &Harness) -> Result<()> {
    for (label, floor, expected) in PY314_VARIANTS {
        let name = format!("ruff-u12-{label}");
        let dir = write_project(
            h,
            &name,
            &project_pyproject(&name, floor, WAIVE_REQUIRES_PYTHON),
        )?;
        let planned = plan(h, &dir, None)?;
        let overlays = overlays_of(&planned)?;
        let actual = if overlays.contains("py314") {
            Py314::Active
        } else {
            Py314::Inactive
        };
        ensure!(
            actual == expected,
            "requires-python variant `{label}` must classify py314 as {expected:?}, got {actual:?} (overlays {overlays:?})"
        );
        let diff = planned["diff"].as_str().unwrap_or_default();
        for (api, msg) in PY314_BANS {
            let id = format!("ruff:banned-api:{api}");
            let emitted = has_blocking_change(&planned, &id)
                && diff.contains(&format!("\"{api}\""))
                && diff.contains(msg);
            ensure!(
                emitted == (expected == Py314::Active),
                "variant `{label}`: qualified ban `{api}` with its exact message emitted={emitted}, expected py314 {expected:?}"
            );
        }
    }
    Ok(())
}

const U13_STORED: &str = "\n[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\"requests\".msg = \"Use httpx instead.\"\n\"__future__.annotations\".msg = \"old py314 text\"\n\"typing.TYPE_CHECKING\".msg = \"old py314 text\"\n\n[tool.xpd.doctor]\noverlays = [\"uv-build\", \"pure-python\", \"py314\"]\n\n[[tool.xpd.doctor.waivers]]\nid = \"ruff:S608\"\nreason = \"table name is a module constant\"\n";

fn verify_u13_state(h: &Harness, dir: &Path, step: &str, expected: Py314) -> Result<()> {
    let planned = plan(h, dir, None)?;
    let overlays = overlays_of(&planned)?;
    for opt_in in ["uv-build", "pure-python"] {
        ensure!(
            overlays.contains(opt_in),
            "{step}: stored opt-in overlay `{opt_in}` must survive, got {overlays:?}"
        );
    }
    ensure!(
        overlays.contains("py314") == (expected == Py314::Active),
        "{step}: py314 must be {expected:?}, got {overlays:?}"
    );
    let doc = read_doc(dir)?;
    let stored = str_array(&doc, &["tool", "xpd", "doctor", "overlays"]);
    ensure!(
        stored == ["uv-build", "pure-python"],
        "{step}: stored [tool.xpd.doctor].overlays must hold only the opt-in overlays (stale py314 dropped, live py314 recomputed), got {stored:?}"
    );
    let waiver = item_at(&doc, &["tool", "xpd", "doctor", "waivers"])
        .and_then(|w| w.as_array_of_tables())
        .and_then(|w| w.get(0))
        .and_then(|w| w.get("id"))
        .and_then(Item::as_str);
    ensure!(
        waiver == Some("ruff:S608"),
        "{step}: S608 waiver must survive"
    );
    for (label, map) in [("root", root_bans(dir)?), ("child", child_bans(dir)?)] {
        ensure!(
            map.contains_key("requests"),
            "{step}: {label} must keep requests ban"
        );
        for (api, msg) in PY314_BANS {
            let present = map.get(api).map(String::as_str);
            let ok = match expected {
                Py314::Active => present == Some(msg),
                Py314::Inactive => present.is_none(),
            };
            ensure!(
                ok,
                "{step}: {label} banned-api `{api}` must be {expected:?} with exact message, got {present:?}"
            );
        }
    }
    assert_converged(h, dir, step)
}

fn case_u13_live_overlay_recompute(h: &Harness) -> Result<()> {
    let dir = write_project(
        h,
        "ruff-u13",
        &project_pyproject("ruff-u13", Floor::Declared(">=3.13"), U13_STORED),
    )?;
    apply(h, &dir)?;
    verify_u13_state(h, &dir, "stale stored py314 on 3.13", Py314::Inactive)?;
    set_requires_python(&dir, ">=3.14")?;
    apply(h, &dir)?;
    verify_u13_state(h, &dir, "3.13 -> 3.14", Py314::Active)?;
    set_requires_python(&dir, ">=3.13")?;
    apply(h, &dir)?;
    verify_u13_state(h, &dir, "3.14 -> 3.13", Py314::Inactive)
}

fn case_u14_single_apply_fixed_point(h: &Harness) -> Result<()> {
    let variants: [(&str, Floor<'_>, &str, Py314); 3] = [
        ("missing", Floor::Absent, ">=3.14", Py314::Active),
        (
            "existing313",
            Floor::Declared(">=3.13"),
            ">=3.13",
            Py314::Inactive,
        ),
        ("purelib", Floor::Absent, ">=3.13", Py314::Inactive),
    ];
    for (label, floor, written_floor, expected) in variants {
        let name = format!("ruff-u14-{label}");
        let extra = if label == "purelib" {
            "\n[project.urls]\nHomepage = \"https://example.invalid\"\n"
        } else {
            ""
        };
        let dir = write_project(h, &name, &project_pyproject(&name, floor, extra))?;
        if label == "purelib" {
            edit_pyproject(&dir, |doc| {
                doc["project"]["license"] = toml_edit::value("MIT");
                let mut files = toml_edit::Array::new();
                files.push("LICENSE");
                doc["project"]["license-files"] = toml_edit::value(files);
                Ok(())
            })?;
            fs::write(dir.join("LICENSE"), "MIT\n")?;
            fs::write(dir.join("src/ruff_u14_purelib/py.typed"), "")?;
        }
        apply(h, &dir).with_context(|| format!("U14 `{label}` must converge in one --apply"))?;
        let doc = read_doc(&dir)?;
        let written = item_at(&doc, &["project", "requires-python"]).and_then(Item::as_str);
        ensure!(
            written == Some(written_floor),
            "U14 `{label}`: written requires-python must be {written_floor}, got {written:?}"
        );
        let overlays = overlays_of(&plan(h, &dir, None)?)?;
        ensure!(
            overlays.contains("py314") == (expected == Py314::Active),
            "U14 `{label}`: effective py314 must agree with written floor {written_floor}, got {overlays:?}"
        );
        let bans = root_bans(&dir)?;
        ensure!(
            bans.contains_key("__future__.annotations") == (expected == Py314::Active),
            "U14 `{label}`: root py314 bans must agree with written floor {written_floor}"
        );
        assert_converged(h, &dir, &format!("U14 `{label}`"))?;
    }
    Ok(())
}

fn ensure_same_section(base: &Value, other: &Value, overlay: &str, section: &str) -> Result<()> {
    ensure!(
        base[section] == other[section],
        "overlay `{overlay}` must leave `{section}` equal to the base spec"
    );
    Ok(())
}

fn verify_overlay_specs(h: &Harness) -> Result<()> {
    let base = dump_spec(h, None)?;
    let base_ignore = json_strings(&base["ruff"]["ignore"]);
    ensure!(
        base_ignore.iter().any(|c| c == "ANN401")
            && base["packaging"]["python_floor"] == ">=3.14"
            && base["packaging"]["exclude_newer"] == "3 days"
            && base["ty"]["respect_type_ignore_comments"] == false
            && base["ty"]["project_manager_project"] == "uv"
            && base["pytest"]["strict"] == true,
        "base spec must ignore ANN401, floor >=3.14, uv exclude-newer 3 days, ty ignores type: ignore comments with uv project manager, strict pytest"
    );
    let lib = dump_spec(h, Some("pure-lib"))?;
    ensure!(
        !json_strings(&lib["ruff"]["ignore"])
            .iter()
            .any(|c| c == "ANN401")
            && lib["packaging"]["python_floor"] == ">=3.13"
            && lib["packaging"]["require_py_typed"] == true,
        "pure-lib must enforce ANN401, floor >=3.13, and py.typed"
    );
    let cli = dump_spec(h, Some("cli-app"))?;
    ensure!(
        json_strings(&cli["ruff"]["ignore"])
            .iter()
            .any(|c| c == "T20")
            && cli["packaging"].get("uv_environments").is_none(),
        "cli-app must ignore T20 and leave uv environments user-owned"
    );
    let sci = dump_spec(h, Some("scientific"))?;
    let sci_ignore = json_strings(&sci["ruff"]["ignore"]);
    let sci_unfixable = json_strings(&sci["ruff"]["unfixable"]);
    ensure!(
        ["N803", "N806", "PD010", "PD013", "PERF401", "TRY004"]
            .iter()
            .all(|c| sci_ignore.iter().any(|i| i == c))
            && ["PLW0108", "FURB192", "FURB171", "SIM114"]
                .iter()
                .all(|c| sci_unfixable.iter().any(|i| i == c))
            && sci["ruff"]["pydocstyle_convention"] == "numpy"
            && sci["ty"]["overrides"][0]["include"][0] == "src/**/api/**",
        "scientific must add its ignores, unfixables, numpy convention, and ty boundary override"
    );
    for (overlay, spec) in [("pure-lib", &lib), ("cli-app", &cli), ("scientific", &sci)] {
        ensure_same_section(&base, spec, overlay, "pytest")?;
        ensure_same_section(&base, spec, overlay, "pins")?;
        ensure!(
            base["ruff"]["extend_select"] == spec["ruff"]["extend_select"]
                && base["ruff"]["banned_api"] == spec["ruff"]["banned_api"],
            "overlay `{overlay}` must not change extend-select or banned-api"
        );
    }
    for overlay in ["pure-lib", "cli-app"] {
        let spec = if overlay == "pure-lib" { &lib } else { &cli };
        ensure_same_section(&base, spec, overlay, "ty")?;
    }
    Ok(())
}

fn verify_backend_precedence(h: &Harness) -> Result<()> {
    let stored = "\n[tool.xpd.doctor]\noverlays = [\"hatch-vcs\", \"pure-python\"]\n";
    let dir = write_project(
        h,
        "ruff-u15-backend",
        &project_pyproject("ruff-u15-backend", Floor::Declared(">=3.14"), stored),
    )?;
    let kept = overlays_of(&plan(h, &dir, None)?)?;
    let expected_kept: BTreeSet<String> = ["hatch-vcs", "pure-python", "py314"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    ensure!(
        kept == expected_kept,
        "stored backend must beat the detected uv-build fallback, got {kept:?}"
    );
    let overridden = overlays_of(&plan(h, &dir, Some("uv-build"))?)?;
    let expected_override: BTreeSet<String> = ["uv-build", "pure-python", "py314"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    ensure!(
        overridden == expected_override,
        "explicit CLI --overlay uv-build must replace stored hatch-vcs, got {overridden:?}"
    );

    let detected = write_project(
        h,
        "ruff-u15-maturin",
        &project_pyproject("ruff-u15-maturin", Floor::Declared(">=3.14"), ""),
    )?;
    fs::write(detected.join("Cargo.toml"), "[package]\nname = \"x\"\n")?;
    let auto = overlays_of(&plan(h, &detected, None)?)?;
    ensure!(
        auto.contains("maturin"),
        "Cargo.toml must detect maturin, got {auto:?}"
    );
    let cli = overlays_of(&plan(h, &detected, Some("uv-build"))?)?;
    ensure!(
        cli.contains("uv-build") && !cli.contains("maturin"),
        "explicit CLI --overlay uv-build must replace detected maturin, got {cli:?}"
    );

    let markers = write_project(
        h,
        "ruff-u15-markers",
        &project_pyproject(
            "ruff-u15-markers",
            Floor::Declared(">=3.14"),
            "\n[project.scripts]\nmarkers = \"ruff_u15_markers:add\"\n\n[tool.xpd.doctor]\noverlays = [\"uv-build\"]\n",
        ),
    )?;
    let live_plan = plan(h, &markers, None)?;
    let live = overlays_of(&live_plan)?;
    ensure!(
        live.contains("cli-app") && live.contains("uv-build") && live.contains("py314"),
        "newly detected cli-app marker must join stored overlays, got {live:?}"
    );
    ensure!(
        !crate::has_change_id(&live_plan, "xpd:doctor-table"),
        "live markers must not rewrite a stored [tool.xpd.doctor] table: {}",
        live_plan["diff"]
    );
    Ok(())
}

fn verify_legacy_profile_boundary(h: &Harness) -> Result<()> {
    let dir = write_project(
        h,
        "ruff-u15-legacy",
        &project_pyproject(
            "ruff-u15-legacy",
            Floor::Declared(">=3.14"),
            "\n[tool.xpd.profile]\noverlays = [\"pure-lib\"]\n",
        ),
    )?;
    let planned = plan(h, &dir, None)?;
    ensure!(
        crate::has_conflict_matching(&planned, "xpd:legacy-profile"),
        "legacy [tool.xpd.profile] must surface a blocking xpd:legacy-profile conflict"
    );
    let migrate = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/doctor/migrate.rs");
    ensure!(
        !migrate.exists(),
        "legacy-profile rejection must not depend on {}",
        migrate.display()
    );
    Ok(())
}

fn case_u15_overlay_boundaries(h: &Harness) -> Result<()> {
    verify_overlay_specs(h)?;
    verify_backend_precedence(h)?;
    verify_legacy_profile_boundary(h)
}
