//! `ty` 1.1.0 policy, PEP 723 scripts, waiver globs, and comment-token scanning oracles (U39-U46).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::{
    Harness, SuiteEntry, has_blocking_change, has_change_id, has_conflict_matching, sha256_hex,
    xpd_json,
};

pub(crate) fn suites() -> Vec<SuiteEntry> {
    vec![
        ("ty_u39_pep723_script", case_u39_pep723_script),
        ("ty_u40_dev_floor", case_u40_dev_floor),
        ("ty_u41_baseline_and_scope", case_u41_baseline_and_scope),
        ("ty_u42_override_precedence", case_u42_override_precedence),
        (
            "ty_u43_embedded_script_config",
            case_u43_embedded_script_config,
        ),
        ("ty_u44_rule_policy", case_u44_rule_policy),
        ("ty_u45_waiver_globs", case_u45_waiver_globs),
        ("ty_u46_comment_tokens", case_u46_comment_tokens),
    ]
}

const PEP723_SCRIPT: &str =
    "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n# ///\nprint(1)\n";

const BARE_IGNORE_LINE: &str = "VALUE = int(\"1\")  # type: ignore\n";

fn package_name(name: &str) -> String {
    name.replace('-', "_")
}

fn packaged_pyproject(name: &str, extra: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\n{extra}"
    )
}

fn packaged_repo(h: &Harness, name: &str, extra: &str) -> Result<PathBuf> {
    let dir = h.repo(name)?;
    let pkg = dir.join("src").join(package_name(name));
    fs::create_dir_all(&pkg)?;
    fs::write(
        pkg.join("__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(dir.join("pyproject.toml"), packaged_pyproject(name, extra))?;
    Ok(dir)
}

fn converged_repo(h: &Harness, name: &str, extra: &str) -> Result<PathBuf> {
    let dir = packaged_repo(h, name, extra)?;
    xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)
        .with_context(|| format!("`{name}` fixture must converge"))?;
    Ok(dir)
}

fn pyproject_doc(dir: &Path) -> Result<toml_edit::DocumentMut> {
    fs::read_to_string(dir.join("pyproject.toml"))?
        .parse()
        .context("cannot parse pyproject.toml")
}

fn live_tool(
    h: &Harness,
    program: &str,
    args: &[&str],
    dir: &Path,
) -> Result<(Option<i32>, String)> {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", &h.xdg)
        .env("UV_CACHE_DIR", &h.uv_cache)
        .output()
        .with_context(|| format!("cannot execute live `{program}`"))?;
    Ok((
        out.status.code(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    ))
}

fn conflict_severity(plan: &Value, needle: &str) -> Option<String> {
    plan["conflicts"].as_array().and_then(|items| {
        items
            .iter()
            .find(|c| c["message"].as_str().is_some_and(|m| m.contains(needle)))
            .and_then(|c| c["severity"].as_str().map(str::to_owned))
    })
}

fn change_by_id<'a>(plan: &'a Value, id: &str) -> Option<&'a Value> {
    plan["changes"]
        .as_array()
        .and_then(|items| items.iter().find(|c| c["id"].as_str() == Some(id)))
}

fn project_manager_keys(doc: &toml_edit::DocumentMut) -> Vec<String> {
    doc.get("tool")
        .and_then(|t| t.get("ty"))
        .and_then(|t| t.get("project-manager"))
        .and_then(toml_edit::Item::as_table_like)
        .map(|t| {
            t.iter()
                .map(|(k, v)| format!("{k}={}", v.to_string().trim()))
                .collect()
        })
        .unwrap_or_default()
}

fn case_u39_pep723_script(h: &Harness) -> Result<()> {
    let spec = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "pep723-script"],
        0,
    )?;
    ensure!(
        spec["ty"]["project_manager_project"].is_null()
            && spec["ty"]["project_manager_script"].as_str() == Some("uv"),
        "pep723-script dump-spec must select only script = uv, got {}",
        spec["ty"]
    );
    let dir = h.repo("ty-u39-script")?;
    fs::write(dir.join("run.py"), PEP723_SCRIPT)?;
    fs::write(
        dir.join("pyproject.toml"),
        "[tool.ty.project-manager]\nproject = \"uv\"\n",
    )?;
    let plan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
    ensure!(
        has_blocking_change(&plan, "ty:project-manager.project"),
        "tool-only script plan must remove stale project = uv, got {}",
        plan["changes"]
    );
    xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)?;
    let keys = project_manager_keys(&pyproject_doc(&dir)?);
    ensure!(
        keys == ["script=\"uv\""],
        "applied tool-only pyproject must hold only script = uv, got {keys:?}"
    );
    let replan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
    ensure!(
        replan["changes"].as_array().is_some_and(Vec::is_empty),
        "applied tool-only script project must converge, got {}",
        replan["changes"]
    );
    let (_, ty_out) = live_tool(h, "ty", &["check"], &dir)?;
    ensure!(
        !ty_out.contains("[project-manager]"),
        "live ty 1.1.0 must emit zero project-manager warnings on the script project: {ty_out}"
    );

    let packaged = converged_repo(h, "ty-u39-packaged", "")?;
    let packaged_keys = project_manager_keys(&pyproject_doc(&packaged)?);
    ensure!(
        packaged_keys == ["project=\"uv\""],
        "packaged project must keep project = uv, got {packaged_keys:?}"
    );
    let core = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "uv-build"],
        0,
    )?;
    ensure!(
        core["ty"]["project_manager_project"].as_str() == Some("uv"),
        "Core dump-spec must retain project = uv, got {}",
        core["ty"]
    );
    Ok(())
}

fn dev_group(entry: &str) -> String {
    format!(
        "\n[dependency-groups]\ndev = [\"ruff{}\", \"{entry}\"]\n",
        xpd::doctor::spec::RUFF_VERSION_SPEC
    )
}

fn dev_entries(dir: &Path) -> Result<Vec<String>> {
    let doc = pyproject_doc(dir)?;
    Ok(doc["dependency-groups"]["dev"]
        .as_array()
        .context("dependency-groups.dev must be an array")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect())
}

fn locked_ty_release(lock: &str) -> Result<Vec<u64>> {
    let doc: toml_edit::DocumentMut = lock.parse().context("cannot parse uv.lock")?;
    let version = doc["package"]
        .as_array_of_tables()
        .context("uv.lock lacks [[package]]")?
        .iter()
        .find(|p| p["name"].as_str() == Some("ty"))
        .and_then(|p| p["version"].as_str())
        .context("uv.lock does not resolve ty")?;
    Ok(version.split('.').filter_map(|s| s.parse().ok()).collect())
}

fn case_u40_dev_floor(h: &Harness) -> Result<()> {
    let ty_release = xpd::doctor::spec::TY_RELEASE;
    let ty_exact = format!("ty{}", xpd::doctor::spec::TY_VERSION_SPEC);
    let ty_stricter = format!("{ty_exact},<2");
    let ty_marker = format!("{ty_exact}; sys_platform == 'linux'");
    let ty_release_parts: Vec<u64> = ty_release
        .split('.')
        .filter_map(|s| s.parse().ok())
        .collect();
    let blocked = [
        ("ty-u40-pin", "ty==0.0.113", "at or above the floor"),
        ("ty-u40-upper", "ty<0.0.84", "at or above the floor"),
        (
            "ty-u40-contradictory",
            "ty>=1.2,<1.1",
            "no ty version at all",
        ),
        ("ty-u40-marker", ty_marker.as_str(), "only under markers"),
    ];
    for (name, entry, needle) in blocked {
        let dir = packaged_repo(h, name, &dev_group(entry))?;
        let before = fs::read_to_string(dir.join("pyproject.toml"))?;
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
        ensure!(
            has_conflict_matching(&check, "ty:dev-floor") && has_conflict_matching(&check, needle),
            "`{entry}` must block with ty:dev-floor `{needle}`, got {}",
            check["conflicts"]
        );
        let out = h.xpd(&["doctor", "--apply", "--format", "json"], &dir)?;
        ensure!(
            !out.status.success(),
            "`{entry}` apply must refuse while ty:dev-floor blocks"
        );
        ensure!(
            fs::read_to_string(dir.join("pyproject.toml"))? == before,
            "`{entry}` refused apply must leave pyproject.toml untouched"
        );
    }

    let weak = packaged_repo(h, "ty-u40-weak", &dev_group("ty>=0.0.100,<2"))?;
    let weak_plan = xpd_json(h, &weak, &["doctor", "--format", "json"], 0)?;
    ensure!(
        change_by_id(&weak_plan, "ty:dev-floor").and_then(|c| c["new"].as_str())
            == Some(ty_stricter.as_str()),
        "weak floor must tighten to {ty_stricter} without widening, got {}",
        weak_plan["changes"]
    );

    let bare = packaged_repo(h, "ty-u40-bare", &dev_group("ty"))?;
    let bare_plan = xpd_json(h, &bare, &["doctor", "--format", "json"], 0)?;
    ensure!(
        has_blocking_change(&bare_plan, "ty:dev-floor"),
        "bare ty must plan blocking ty:dev-floor, got {}",
        bare_plan["changes"]
    );
    xpd_json(h, &bare, &["doctor", "--apply", "--format", "json"], 0)?;
    let entries = dev_entries(&bare)?;
    ensure!(
        entries.iter().any(|e| e == &ty_exact) && !entries.iter().any(|e| e == "ty"),
        "bare ty must tighten to {ty_exact}, got {entries:?}"
    );
    let lock = fs::read_to_string(bare.join("uv.lock"))?;
    let resolved = locked_ty_release(&lock)?;
    let expected_lock_spec = format!("{{ name = \"ty\", specifier = \">={ty_release}\" }}");
    ensure!(
        lock.contains(&expected_lock_spec) && resolved >= ty_release_parts,
        "uv must lock the tightened {ty_exact} floor, resolved {resolved:?}"
    );
    xpd_json(h, &bare, &["doctor", "--check", "--format", "json"], 0)?;

    for (name, entry) in [
        ("ty-u40-exact", ty_exact.as_str()),
        ("ty-u40-stricter", ty_stricter.as_str()),
    ] {
        let dir = packaged_repo(h, name, &dev_group(entry))?;
        let plan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
        ensure!(
            !has_change_id(&plan, "ty:dev-floor") && !has_conflict_matching(&plan, "ty:dev-floor"),
            "`{entry}` must satisfy the floor untouched, got {} / {}",
            plan["changes"],
            plan["conflicts"]
        );
        xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)?;
        ensure!(
            dev_entries(&dir)?.iter().any(|e| e == entry),
            "`{entry}` must survive apply verbatim"
        );
        xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    }
    Ok(())
}

const SCOPE_TABLES: &str = "\n# keep: ty source scope comment\n\
[tool.ty.src]\n\
exclude = [\"generated/**\"]  # generated code stays out\n\
\n\
[tool.ty.analysis]\n\
replace-imports-with-any = [\"clarabel\"]\n\
\n\
[tool.unrelated]\n\
keep = 1\n";

const SCOPE_LINES: [&str; 4] = [
    "# keep: ty source scope comment",
    "exclude = [\"generated/**\"]  # generated code stays out",
    "replace-imports-with-any = [\"clarabel\"]",
    "keep = 1",
];

fn verify_custom_baseline(h: &Harness) -> Result<()> {
    let dir = packaged_repo(
        h,
        "ty-u41-custom",
        "\n[tool.ty]\nbaseline = \"custom.json\"\n",
    )?;
    let pkg = dir.join("src/ty_u41_custom");
    fs::write(pkg.join("legacy.py"), "VALUE: int = \"text\"\n")?;
    let (code, out) = live_tool(h, "ty", &["check", "--update-baseline"], &dir)?;
    ensure!(code == Some(0), "live ty --update-baseline failed: {out}");
    let digest = sha256_hex(&fs::read(dir.join("custom.json"))?);
    let plan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
    ensure!(
        !has_change_id(&plan, "ty:baseline"),
        "custom nonempty baseline must not plan ty:baseline, got {}",
        plan["changes"]
    );
    xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)?;
    let doc = pyproject_doc(&dir)?;
    ensure!(
        doc["tool"]["ty"]["baseline"].as_str() == Some("custom.json"),
        "apply must keep baseline = custom.json"
    );
    ensure!(
        sha256_hex(&fs::read(dir.join("custom.json"))?) == digest,
        "apply must keep custom.json bytes"
    );
    ensure!(
        !dir.join("ty-baseline.json").exists(),
        "apply must not create ty-baseline.json beside a custom baseline"
    );
    xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    Ok(())
}

fn verify_default_baseline(h: &Harness) -> Result<()> {
    let absent = packaged_repo(h, "ty-u41-default", "")?;
    fs::write(
        absent.join("ty-baseline.json"),
        "{\n  \"version\": 0,\n  \"files\": {}\n}\n",
    )?;
    xpd_json(h, &absent, &["doctor", "--apply", "--format", "json"], 0)?;
    ensure!(
        pyproject_doc(&absent)?["tool"]["ty"]["baseline"].as_str() == Some("ty-baseline.json"),
        "absent baseline key must default to ty-baseline.json"
    );
    let empty = packaged_repo(h, "ty-u41-empty", "\n[tool.ty]\nbaseline = \"\"\n")?;
    let plan = xpd_json(h, &empty, &["doctor", "--format", "json"], 0)?;
    ensure!(
        change_by_id(&plan, "ty:baseline").and_then(|c| c["new"].as_str())
            == Some("ty-baseline.json"),
        "empty baseline must plan ty-baseline.json, got {}",
        plan["changes"]
    );
    Ok(())
}

fn verify_scope_round_trip(h: &Harness, name: &str, overlay: Option<&str>) -> Result<()> {
    let dir = packaged_repo(h, name, SCOPE_TABLES)?;
    let mut args = vec!["doctor", "--apply", "--format", "json"];
    if let Some(overlay) = overlay {
        args.extend(["--overlay", overlay]);
    }
    xpd_json(h, &dir, &args, 0)?;
    let after = fs::read_to_string(dir.join("pyproject.toml"))?;
    for line in SCOPE_LINES {
        ensure!(
            after.lines().any(|l| l.trim() == line),
            "`{name}` apply dropped `{line}`:\n{after}"
        );
    }
    let clean = packaged_repo(h, &format!("{name}-clean"), "")?;
    xpd_json(h, &clean, &args, 0)?;
    let clean_after = fs::read_to_string(clean.join("pyproject.toml"))?;
    ensure!(
        !clean_after.contains("[tool.ty.src]") && !clean_after.contains("replace-imports-with-any"),
        "`{name}` clean apply must not introduce src.exclude or replace-imports-with-any"
    );
    if overlay == Some("scientific") {
        let includes = override_includes(&clean)?;
        ensure!(
            includes
                .iter()
                .any(|i| i.starts_with("[\"src/**/api/**\", \"src/**/contracts/**\"]")),
            "`{name}` clean apply must write the scientific boundary override, got {includes:?}"
        );
        xpd_json(h, &clean, &["doctor", "--format", "json"], 0).and_then(|replan| {
            ensure!(
                !has_change_id(&replan, "ty:override:src/**/api/**,src/**/contracts/**"),
                "`{name}` scientific boundary override must converge, got {}",
                replan["changes"]
            );
            Ok(())
        })?;
    }
    Ok(())
}

fn case_u41_baseline_and_scope(h: &Harness) -> Result<()> {
    verify_custom_baseline(h)?;
    verify_default_baseline(h)?;
    verify_scope_round_trip(h, "ty-u41-core", None)?;
    verify_scope_round_trip(h, "ty-u41-scientific", Some("scientific"))?;
    Ok(())
}

const DEFEATED_OVERRIDES: &str = "\n[[tool.ty.overrides]]\n\
include = [\"*.pyi\", \"**/*.pyi\"]\n\
rules = { useless-overload-body = \"ignore\" }\n\
\n\
[[tool.ty.overrides]]\n\
include = [\"**/*.pyi\"]\n\
rules = { useless-overload-body = \"error\" }\n\
\n\
[[tool.ty.overrides]]\n\
include = [\"scripts/**\"]\n\
rules = { useless-overload-body = \"error\", division-by-zero = \"ignore\" }\n";

const OVERLOAD_STUB: &str = "from typing import overload\n\n@overload\ndef f(x: int) -> int:\n    return x\n@overload\ndef f(x: str) -> str:\n    return x\n";

const OVERLOAD_IMPL: &str = "from typing import overload\n\n\n@overload\ndef g(x: int) -> int:\n    return x\n\n\n@overload\ndef g(x: str) -> str:\n    return x\n\n\ndef g(x: int | str) -> int | str:\n    return x\n";

fn overload_findings(output: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut lines = output.lines();
    while let Some(line) = lines.next() {
        if line.contains("[useless-overload-body]")
            && let Some(location) = lines.next()
            && let Some(path) = location.trim().strip_prefix("--> ")
        {
            found.insert(path.split(':').next().unwrap_or(path).to_owned());
        }
    }
    found
}

fn override_includes(dir: &Path) -> Result<Vec<String>> {
    let doc = pyproject_doc(dir)?;
    let aot = doc["tool"]["ty"]["overrides"]
        .as_array_of_tables()
        .context("tool.ty.overrides must be an array of tables")?;
    Ok(aot
        .iter()
        .map(|t| {
            format!(
                "{} {}",
                t["include"].to_string().trim(),
                t["rules"].to_string().trim()
            )
        })
        .collect())
}

fn case_u42_override_precedence(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "ty-u42-overrides", DEFEATED_OVERRIDES)?;
    let pkg = dir.join("src/ty_u42_overrides");
    fs::write(dir.join("root.pyi"), OVERLOAD_STUB)?;
    fs::write(pkg.join("nested.pyi"), OVERLOAD_STUB)?;
    fs::write(pkg.join("impl.py"), OVERLOAD_IMPL)?;
    let stubs = ["root.pyi", "src/ty_u42_overrides/nested.pyi"];
    let (_, before) = live_tool(h, "ty", &["check"], &dir)?;
    ensure!(
        stubs
            .iter()
            .all(|s| overload_findings(&before).contains(*s)),
        "defeated override must let live ty flag both stubs: {before}"
    );
    let plan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
    let change = change_by_id(&plan, "ty:override:*.pyi,**/*.pyi")
        .context("defeated stub override must plan ty:override drift")?;
    ensure!(
        change["severity"].as_str() == Some("blocking")
            && change["old"]
                .as_str()
                .is_some_and(|o| o.contains("= error")),
        "defeated override drift must be blocking and cite the effective error, got {change}"
    );
    xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)?;
    let order = override_includes(&dir)?;
    let expected = [
        "[\"**/*.pyi\"] { useless-overload-body = \"error\" }",
        "[\"scripts/**\"] { useless-overload-body = \"error\", division-by-zero = \"ignore\" }",
        "[\"*.pyi\", \"**/*.pyi\"] { useless-overload-body = \"ignore\" }",
    ];
    ensure!(
        order == expected,
        "apply must keep unrelated overrides in order and make the stub override last, got {order:?}"
    );
    xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    let (code, after) = live_tool(h, "ty", &["check"], &dir)?;
    let findings = overload_findings(&after);
    ensure!(
        code == Some(0) && findings == BTreeSet::from(["src/ty_u42_overrides/impl.py".to_owned()]),
        "live ty must exit 0, stay silent on stubs, and still flag impl.py, got {code:?} {findings:?}: {after}"
    );
    let mut ruff_args = vec![
        "check",
        "--isolated",
        "--select",
        "PYI010",
        "--output-format",
        "concise",
    ];
    ruff_args.extend(stubs);
    let (_, ruff_out) = live_tool(h, "ruff", &ruff_args, &dir)?;
    ensure!(
        stubs.iter().all(|s| ruff_out
            .lines()
            .any(|l| l.starts_with(s) && l.contains("PYI010"))),
        "Ruff PYI010 must own the stub overload bodies: {ruff_out}"
    );
    Ok(())
}

const EMBEDDED_TY: &str = "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n#\n# [tool.ty]\n# environment = { python-version = \"3.14\" }\n# ///\nprint(1)\n";

const EMBEDDED_TY_RULES: &str = "\"\"\"Script with nested ty rules.\"\"\"\n\n# /// script\n# dependencies = []\n#\n# [tool.ty.rules]\n# division-by-zero = \"error\"\n# ///\nprint(1)\n";

const SCRIPT_CONTROLS: [(&str, &str); 3] = [
    (
        "string_control.py",
        "TEXT = \"\"\"\n# /// script\n# [tool.ty]\n# ///\n\"\"\"\nprint(TEXT)\n",
    ),
    (
        "prose_control.py",
        "# The [tool.ty] table belongs in pyproject.toml, never a # /// script block.\nprint(1)\n",
    ),
    (
        "unrelated_control.py",
        "# /// script\n# dependencies = []\n#\n# [tool.uv]\n# exclude-newer = \"2026-01-01T00:00:00Z\"\n# ///\nprint(1)\n",
    ),
];

fn case_u43_embedded_script_config(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "ty-u43-scripts", "")?;
    for (file, text) in SCRIPT_CONTROLS {
        fs::write(dir.join(file), text)?;
    }
    let (lock_code, lock_out) =
        live_tool(h, "uv", &["lock", "--script", "unrelated_control.py"], &dir)?;
    ensure!(
        lock_code == Some(0),
        "uv lock --script unrelated_control.py failed ({lock_code:?}): {lock_out}"
    );
    let clean = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    ensure!(
        !has_conflict_matching(&clean, "ty:embedded-script-config"),
        "string, prose, and unrelated metadata controls must stay clean, got {}",
        clean["conflicts"]
    );
    for (file, text, cite) in [
        ("tool_ty.py", EMBEDDED_TY, "tool_ty.py:1:"),
        ("tool_ty_rules.py", EMBEDDED_TY_RULES, "tool_ty_rules.py:3:"),
    ] {
        fs::write(dir.join(file), text)?;
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
        ensure!(
            has_conflict_matching(&check, &format!("ty:embedded-script-config: {cite}")),
            "`{file}` must block citing `{cite}`, got {}",
            check["conflicts"]
        );
        fs::remove_file(dir.join(file))?;
    }
    Ok(())
}

fn with_rules_line(base: &str, line: &str) -> String {
    base.replacen(
        "[tool.ty.rules]\n",
        &format!("[tool.ty.rules]\n{line}\n"),
        1,
    )
}

fn case_u44_rule_policy(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "ty-u44-rules", "")?;
    let base = fs::read_to_string(dir.join("pyproject.toml"))?;
    let (_, explain) = live_tool(
        h,
        "ty",
        &["explain", "rule", "--output-format", "json"],
        &dir,
    )?;
    let live_rules: Vec<Value> = serde_json::from_str(&explain).context("ty explain rule JSON")?;
    let live_names: BTreeSet<&str> = live_rules
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    ensure!(
        live_names.contains("unsound-return") && !live_names.contains("unsound-return-statement"),
        "live ty 1.1.0 must list unsound-return and not unsound-return-statement"
    );
    let mut negatives = vec![(
        "unsound-return-statement = \"error\"".to_owned(),
        "ty:renamed-rule: `[tool.ty.rules].unsound-return-statement` was renamed to `unsound-return`".to_owned(),
    )];
    for rule in [
        "possibly-missing-attribute",
        "dynamic-function-decorator-return",
        "missing-override-decorator",
        "division-by-zero",
        "possibly-missing-import",
        "invalid-legacy-positional-parameter",
    ] {
        ensure!(
            live_names.contains(rule),
            "live ty must know noisy rule `{rule}`"
        );
        for level in ["warn", "error"] {
            negatives.push((
                format!("{rule} = \"{level}\""),
                format!("ty:noisy-global-rule: `[tool.ty.rules].{rule} = \"{level}\"`"),
            ));
        }
    }
    for (line, needle) in &negatives {
        fs::write(dir.join("pyproject.toml"), with_rules_line(&base, line))?;
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)
            .with_context(|| format!("`{line}` must exit 1"))?;
        ensure!(
            has_conflict_matching(&check, needle),
            "`{line}` must block naming `{needle}`, got {}",
            check["conflicts"]
        );
    }
    let scoped = format!(
        "{base}\n[[tool.ty.overrides]]\ninclude = [\"tests/**\"]\nrules = {{ possibly-missing-attribute = \"warn\" }}\n"
    );
    for (label, text) in [
        (
            "valid current rule",
            with_rules_line(&base, "unsound-return = \"error\""),
        ),
        (
            "explicit ignore",
            with_rules_line(&base, "division-by-zero = \"ignore\""),
        ),
        ("override-scoped", scoped),
    ] {
        fs::write(dir.join("pyproject.toml"), text)?;
        xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)
            .with_context(|| format!("{label} control must exit 0"))?;
    }
    Ok(())
}

fn append_waiver(dir: &Path, id: &str, files: Option<&str>) -> Result<()> {
    let text = fs::read_to_string(dir.join("pyproject.toml"))?;
    let scope = files.map(|f| format!("files = {f}\n")).unwrap_or_default();
    fs::write(
        dir.join("pyproject.toml"),
        format!(
            "{text}\n[[tool.xpd.doctor.waivers]]\nid = \"{id}\"\nreason = \"oracle fixture\"\n{scope}"
        ),
    )?;
    Ok(())
}

fn ignore_severities(plan: &Value, files: &[&str]) -> Vec<String> {
    files
        .iter()
        .map(|f| {
            conflict_severity(plan, &format!("{f}:1: bare `# type: ignore`")).unwrap_or_default()
        })
        .collect()
}

fn case_u45_waiver_globs(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "ty-u45-globs", "")?;
    let converged = fs::read_to_string(dir.join("pyproject.toml"))?;
    fs::create_dir_all(dir.join("pkg"))?;
    let files = ["a.py", "b.py", "pkg/c.py"];
    for file in files {
        fs::write(dir.join(file), BARE_IGNORE_LINE)?;
    }
    let cases: [(Option<&str>, [&str; 3], i32); 4] = [
        (None, ["blocking", "blocking", "blocking"], 1),
        (Some("[\"a.py\"]"), ["waived", "blocking", "blocking"], 1),
        (
            Some("[\"pkg/*.py\"]"),
            ["blocking", "blocking", "waived"],
            1,
        ),
        (Some(""), ["waived", "waived", "waived"], 0),
    ];
    for (scope, expected, exit) in cases {
        fs::write(dir.join("pyproject.toml"), &converged)?;
        if let Some(scope) = scope {
            append_waiver(&dir, "ruff:PGH003", (!scope.is_empty()).then_some(scope))?;
        }
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], exit)
            .with_context(|| format!("waiver scope {scope:?}"))?;
        let got = ignore_severities(&check, &files);
        ensure!(
            got == expected,
            "waiver scope {scope:?} must yield {expected:?} for {files:?}, got {got:?}"
        );
    }

    let drifted = converged.replace("error-on-warning = false", "error-on-warning = true");
    for (label, scope, exit, severity) in [
        ("file-only", Some("[\"a.py\"]"), 1, "blocking"),
        ("unscoped", None, 0, "waived"),
    ] {
        fs::write(dir.join("pyproject.toml"), &drifted)?;
        append_waiver(&dir, "ruff:PGH003", None)?;
        append_waiver(&dir, "ty:terminal.error-on-warning", scope)?;
        let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], exit)
            .with_context(|| format!("{label} project-wide waiver"))?;
        ensure!(
            change_by_id(&check, "ty:terminal.error-on-warning")
                .and_then(|c| c["severity"].as_str())
                == Some(severity),
            "{label} waiver must leave project-wide error-on-warning {severity}, got {}",
            check["changes"]
        );
    }
    Ok(())
}

const COMMENT_TOKENS: &str = "import os\n\
\n\
BARE = os.getcwd()  # type: ignore\n\
INDEXED = os.getcwd()  # type: ignore[attr-defined]\n\
SINGLE = \"# type: ignore\"\n\
QUOTED = '# type: ignore'\n\
TRIPLE = \"\"\"\n\
# type: ignore\n\
\"\"\"\n\
TRAILING = \"# type: ignore[x]\"  # type: ignore\n\
NOQA = os.getcwd()  # noqa: E501  # type: ignore\n\
TIGHT = os.getcwd()  #type:ignore\n";

fn doctor_ignore_lines(plan: &Value) -> BTreeSet<usize> {
    plan["conflicts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["message"].as_str())
        .filter_map(|m| m.strip_prefix("tokens.py:"))
        .filter(|m| m.contains("bare `# type: ignore`"))
        .filter_map(|m| m.split(':').next()?.parse().ok())
        .collect()
}

fn case_u46_comment_tokens(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "ty-u46-tokens", "")?;
    let converged = fs::read_to_string(dir.join("pyproject.toml"))?;
    fs::write(dir.join("tokens.py"), COMMENT_TOKENS)?;
    let (_, ruff_json) = live_tool(
        h,
        "ruff",
        &[
            "check",
            "--isolated",
            "--select",
            "PGH003",
            "--output-format",
            "json",
            "tokens.py",
        ],
        &dir,
    )?;
    let ruff: Vec<Value> = serde_json::from_str(&ruff_json).context("ruff PGH003 JSON")?;
    let ruff_lines: BTreeSet<usize> = ruff
        .iter()
        .filter_map(|d| d["location"]["row"].as_u64())
        .filter_map(|row| usize::try_from(row).ok())
        .collect();
    ensure!(
        ruff_lines == BTreeSet::from([3, 10, 11, 12]),
        "live Ruff PGH003 oracle drifted: {ruff_lines:?}"
    );
    let check = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
    let doctor_lines = doctor_ignore_lines(&check);
    ensure!(
        doctor_lines == ruff_lines,
        "doctor bare-ignore lines {doctor_lines:?} must equal live Ruff PGH003 lines {ruff_lines:?}"
    );

    for (id, files, exit) in [
        ("ruff:PGH003", Some("[\"tokens.py\"]"), 0),
        ("ruff:PGH003", Some("[\"other.py\"]"), 1),
        ("ty:blanket-ignore-comment", None, 1),
    ] {
        fs::write(dir.join("pyproject.toml"), &converged)?;
        append_waiver(&dir, id, files)?;
        xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], exit)
            .with_context(|| format!("waiver {id} files {files:?} must exit {exit}"))?;
    }

    let drifted = converged.replace(
        "blanket-ignore-comment = \"error\"",
        "blanket-ignore-comment = \"warn\"",
    );
    fs::write(dir.join("pyproject.toml"), &drifted)?;
    append_waiver(&dir, "ruff:PGH003", None)?;
    append_waiver(&dir, "ty:blanket-ignore-comment", None)?;
    let rule = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
    ensure!(
        change_by_id(&rule, "ty:blanket-ignore-comment").and_then(|c| c["severity"].as_str())
            == Some("waived"),
        "ty:blanket-ignore-comment must still waive [tool.ty.rules].blanket-ignore-comment, got {}",
        rule["changes"]
    );
    Ok(())
}
