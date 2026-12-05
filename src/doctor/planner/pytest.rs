//! `pytest` configuration, addopts sanitization, managed `conftest.py`, and AST test-sleep checks for `xpd doctor`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use toml_edit::{Array, DocumentMut, Item, Table, Value};

use super::super::config::{Waiver, nested_table};
use super::super::conftest::{ConftestPlan, ImportContext, plan_conftest_guard};
use super::super::spec::EffectiveSpec;
use super::{
    BoolTarget, DoctorChange, DoctorConflict, DriftSeverity, ManagedFile, PolicyTier, PytestUsage,
    bool_target, ensure_array_contains, ensure_path, ensure_str_array_items, read_string_array,
    set_bool_key, set_str_key, severity_for, severity_for_path, unscoped_waiver_ids,
};

#[expect(
    clippy::too_many_arguments,
    reason = "pytest planning coordinates TOML edits, conflict checks, and managed test files"
)]
pub(super) fn plan_pytest(
    root: &Path,
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    uses_pytest: PytestUsage,
    waivers: &[Waiver],
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    if uses_pytest == PytestUsage::Absent {
        return Ok(());
    }

    let ids = unscoped_waiver_ids(waivers);
    let pt = &spec.pytest;
    let pt_path = &["tool", "pytest"];

    set_str_key(
        doc,
        pt_path,
        "minversion",
        &pt.minversion,
        "pytest",
        "pytest:minversion",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;
    set_bool_key(
        doc,
        pt_path,
        "strict",
        bool_target!(pt.strict),
        "pytest",
        "pytest:strict",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;
    set_str_key(
        doc,
        pt_path,
        "empty_parameter_set_mark",
        &pt.empty_parameter_set_mark,
        "pytest",
        "pytest:empty_parameter_set_mark",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;

    let fw_refs: Vec<&str> = pt
        .filterwarnings_required
        .iter()
        .map(String::as_str)
        .collect();
    ensure_str_array_prepend_items(
        doc,
        pt_path,
        "filterwarnings",
        &fw_refs,
        "pytest",
        "pytest:filterwarnings",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;

    let mk_refs: Vec<&str> = pt.markers_required.iter().map(String::as_str).collect();
    ensure_str_array_items(
        doc,
        pt_path,
        "markers",
        &mk_refs,
        "pytest",
        "pytest:markers",
        PolicyTier::StrictCore,
        &ids,
        changes,
    )?;

    let current_testpaths = read_string_array(doc, pt_path, "testpaths");
    if current_testpaths.is_empty() {
        let tp_refs: Vec<&str> = pt.default_testpaths.iter().map(String::as_str).collect();
        ensure_str_array_items(
            doc,
            pt_path,
            "testpaths",
            &tp_refs,
            "pytest",
            "pytest:testpaths",
            PolicyTier::StrictCore,
            &ids,
            changes,
        )?;
    }

    plan_pytest_addopts_and_forbids(doc, spec, &ids, changes, conflicts)?;

    plan_testpath_dirs(
        root,
        doc,
        spec,
        waivers,
        &ids,
        changes,
        conflicts,
        managed_files,
    )
}

/// Plans managed `conftest.py` guards and AST test-sleep checks for every canonical, existing
/// `[tool.pytest].testpaths` directory and blocks entries that leave the project root.
#[expect(
    clippy::too_many_arguments,
    reason = "testpath planning coordinates conftest management, sleep scanning, and path checks"
)]
fn plan_testpath_dirs(
    root: &Path,
    doc: &DocumentMut,
    spec: &EffectiveSpec,
    waivers: &[Waiver],
    waiver_ids: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    let mut raw = read_string_array(doc, &["tool", "pytest"], "testpaths");
    if raw.is_empty() {
        raw.push("tests".to_owned());
    }
    let (canonical, rejected) = canonical_managed_testpaths(&raw);
    for entry in rejected {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!(
                "`[tool.pytest].testpaths` entry `{entry}` is empty, absolute, or escapes the project root with `..`; xpd doctor manages only relative test directories inside the project"
            ),
            severity: severity_for(
                "pytest:forbid:testpaths-outside-root",
                PolicyTier::StrictCore,
                waiver_ids,
            ),
        });
    }
    for test_dir in canonical {
        if root.join(&test_dir).is_dir() {
            plan_managed_test_files(
                root,
                doc,
                spec,
                &test_dir,
                waivers,
                waiver_ids,
                changes,
                conflicts,
                managed_files,
            )?;
        }
    }
    Ok(())
}

/// Normalizes `testpaths` into sorted, deduplicated, root-relative `/`-joined directories with
/// descendants of another entry pruned, returning `(canonical, rejected)`.
fn canonical_managed_testpaths(raw: &[String]) -> (Vec<String>, Vec<String>) {
    let mut normalized: Vec<Vec<String>> = Vec::new();
    let mut rejected = Vec::new();
    for entry in raw {
        let mut segments = Vec::new();
        let mut unsafe_path = false;
        for component in Path::new(entry.trim()).components() {
            match component {
                Component::Normal(segment) => segments.push(segment.to_string_lossy().into_owned()),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    unsafe_path = true;
                }
            }
        }
        if unsafe_path || segments.is_empty() {
            rejected.push(entry.clone());
        } else {
            normalized.push(segments);
        }
    }
    normalized.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    normalized.dedup();
    let mut kept: Vec<Vec<String>> = Vec::new();
    for candidate in normalized {
        if !kept.iter().any(|ancestor| candidate.starts_with(ancestor)) {
            kept.push(candidate);
        }
    }
    (kept.into_iter().map(|s| s.join("/")).collect(), rejected)
}

/// Like `ensure_str_array_items`, but inserts missing entries at the front so they take the lowest
/// precedence and later user entries (such as scoped `ignore` filters) still win.
#[expect(
    clippy::too_many_arguments,
    reason = "uniform TOML key planner records tier, waiver, and change metadata"
)]
fn ensure_str_array_prepend_items(
    doc: &mut DocumentMut,
    path: &[&str],
    key: &str,
    required: &[&str],
    tool: &'static str,
    id: &str,
    tier: PolicyTier,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<()> {
    let existing = read_string_array(doc, path, key);
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|item| !existing.iter().any(|e| e == item))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let severity = severity_for(id, tier, waivers);
    if severity != DriftSeverity::Waived {
        let table = ensure_path(doc.as_table_mut(), path)?;
        ensure_array_prepends(table, key, &missing)?;
    }
    changes.push(DoctorChange {
        id: id.to_owned(),
        tool,
        tier,
        severity,
        path: format!("{}.{key}", path.join(".")),
        old: format!("{existing:?}"),
        new: format!("prepend {}", missing.join(", ")),
        reason: format!(
            "Ensure `{}.{key}` starts with required entries without reordering user items.",
            path.join(".")
        ),
    });
    Ok(())
}

/// Inserts each absent value at the front of `table[key]`, keeping `values` in their given order.
fn ensure_array_prepends(table: &mut Table, key: &str, values: &[&str]) -> Result<()> {
    if !table.contains_key(key) {
        table.insert(key, toml_edit::value(Array::new()));
    }
    let array = table
        .get_mut(key)
        .and_then(Item::as_array_mut)
        .with_context(|| format!("expected `{key}` to be a TOML array"))?;
    let lead = array
        .get(0)
        .and_then(|first| first.decor().prefix())
        .and_then(|prefix| prefix.as_str())
        .unwrap_or("")
        .to_owned();
    let gap = if lead.contains('\n') {
        lead.clone()
    } else {
        " ".to_owned()
    };
    let mut idx = 0;
    for &value in values {
        let present = array.iter().filter_map(Value::as_str).any(|s| s == value);
        if !present {
            array.insert(idx, value);
            idx += 1;
        }
    }
    for (pos, item) in array.iter_mut().enumerate().take(idx + 1) {
        let prefix = if pos == 0 {
            lead.as_str()
        } else {
            gap.as_str()
        };
        item.decor_mut().set_prefix(prefix);
    }
    Ok(())
}

fn plan_pytest_addopts_and_forbids(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let pt_path = &["tool", "pytest"];
    let mut current_opts = strip_forbidden_pytest_addopts(doc, spec, waivers, changes)?;
    let has_no_doctest = current_opts.iter().any(|t| t == "-p no:doctest")
        || current_opts
            .windows(2)
            .any(|w| w[0] == "-p" && w[1] == "no:doctest");
    let mut missing_opts = Vec::new();
    for required in ["-ra", "--import-mode=importlib"] {
        if !current_opts.iter().any(|t| t == required) {
            missing_opts.push(required);
        }
    }
    if !has_no_doctest {
        missing_opts.push("-p");
        missing_opts.push("no:doctest");
    }
    if !missing_opts.is_empty() {
        let id = "pytest:addopts".to_owned();
        let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
        if severity != DriftSeverity::Waived {
            let tbl = ensure_path(doc.as_table_mut(), pt_path)?;
            ensure_array_contains(tbl, "addopts", &missing_opts)?;
            current_opts.extend(missing_opts.iter().map(|s| (*s).to_owned()));
        }
        changes.push(DoctorChange {
            id,
            tool: "pytest",
            tier: PolicyTier::StrictCore,
            severity,
            path: "tool.pytest.addopts".to_owned(),
            old: current_opts.join(" "),
            new: missing_opts.join(" "),
            reason: "Require `-ra`, `--import-mode=importlib`, and `-p no:doctest`.".to_owned(),
        });
    }
    check_pytest_forbidden_settings(doc, spec, waivers, conflicts);
    Ok(())
}

/// Forbidden `addopts` flags whose value may follow as a separate token (`--reruns 3`).
const VALUE_TAKING_FORBIDDEN_ADDOPTS: [&str; 13] = [
    "--reruns",
    "--reruns-delay",
    "--count",
    "--repeat-scope",
    "--allow-hosts",
    "--cov",
    "--cov-fail-under",
    "-n",
    "--numprocesses",
    "--dist",
    "--doctest-glob",
    "-W",
    "--pythonwarnings",
];

/// Whether forbidden `token` owns the following token as its value.
fn takes_separate_value_token(token: &str) -> bool {
    VALUE_TAKING_FORBIDDEN_ADDOPTS.contains(&token)
}

/// Splits `opts` into kept tokens and forbidden flags, consuming a separate value token after a
/// value-taking forbidden flag only when that token does not start with `-`.
fn partition_forbidden_addopts(
    opts: &[String],
    forbidden: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut kept = Vec::new();
    let mut bad = Vec::new();
    let mut i = 0;
    while i < opts.len() {
        let token = &opts[i];
        let next = opts.get(i + 1);
        if token == "-p" && next.is_some_and(|n| n == "no:warnings") {
            bad.push("-p no:warnings".to_owned());
            i += 2;
            continue;
        }
        if token == "-p no:warnings" || token == "-pno:warnings" {
            bad.push(token.clone());
        } else if is_forbidden_addopt(token, forbidden) {
            bad.push(token.clone());
            if takes_separate_value_token(token) && next.is_some_and(|n| !n.starts_with('-')) {
                i += 1;
            }
        } else {
            kept.push(token.clone());
        }
        i += 1;
    }
    (kept, bad)
}

fn strip_forbidden_pytest_addopts(
    doc: &mut DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
) -> Result<Vec<String>> {
    let pt_path = &["tool", "pytest"];
    let current_opts = read_string_array(doc, pt_path, "addopts");
    let (kept, bad_opts) =
        partition_forbidden_addopts(&current_opts, &spec.pytest.forbidden_addopts);
    if bad_opts.is_empty() {
        return Ok(current_opts);
    }
    let id = format!("pytest:forbid-addopts:{}", bad_opts.join(","));
    let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
    let result = if severity == DriftSeverity::Waived {
        current_opts
    } else {
        let tbl = ensure_path(doc.as_table_mut(), pt_path)?;
        let mut arr = Array::new();
        for opt in &kept {
            arr.push(opt.as_str());
        }
        tbl.insert("addopts", toml_edit::value(arr));
        kept
    };
    changes.push(DoctorChange {
        id,
        tool: "pytest",
        tier: PolicyTier::StrictCore,
        severity,
        path: "tool.pytest.addopts".to_owned(),
        old: bad_opts.join(", "),
        new: "<removed>".to_owned(),
        reason: "Remove forbidden pytest flags and their values (including `--noconftest`, retries, warnings suppression, and coverage/xdist in addopts)."
            .to_owned(),
    });
    Ok(result)
}

fn is_forbidden_addopt(token: &str, forbidden: &[String]) -> bool {
    forbidden.iter().any(|bad| {
        token == bad
            || token.starts_with(&format!("{bad}="))
            || (is_short_flag(bad) && token.starts_with(bad.as_str()))
    })
}

/// Whether `flag` is a single-dash, single-letter option such as `-n` or `-W` that also accepts
/// an attached value (`-n4`, `-Wignore`).
fn is_short_flag(flag: &str) -> bool {
    flag.len() == 2 && flag.starts_with('-') && !flag.starts_with("--")
}

fn check_pytest_forbidden_settings(
    doc: &DocumentMut,
    spec: &EffectiveSpec,
    waivers: &BTreeSet<String>,
    conflicts: &mut Vec<DoctorConflict>,
) {
    let pt_path = &["tool", "pytest"];
    let pt = &spec.pytest;
    let Some(tbl) = nested_table(doc.as_table(), pt_path) else {
        return;
    };
    for key in &pt.forbidden_settings {
        if tbl.get(key).is_some() {
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("forbidden `[tool.pytest]` setting `{key}`"),
                severity: severity_for(
                    &format!("pytest:forbid:{key}"),
                    PolicyTier::StrictCore,
                    waivers,
                ),
            });
        }
    }
    if let Some(mark) = tbl.get("empty_parameter_set_mark").and_then(Item::as_str)
        && pt.forbidden_empty_param_marks.iter().any(|bad| bad == mark)
    {
        conflicts.push(DoctorConflict {
            file: PathBuf::from("pyproject.toml"),
            message: format!(
                "`[tool.pytest].empty_parameter_set_mark = \"{mark}\"` silently hides empty parametrizations"
            ),
            severity: severity_for(
                "pytest:forbid:empty_parameter_set_mark",
                PolicyTier::StrictCore,
                waivers,
            ),
        });
    }
    for key in &pt.forbidden_false_settings {
        if tbl.get(key).and_then(Item::as_bool) == Some(false) {
            conflicts.push(DoctorConflict {
                file: PathBuf::from("pyproject.toml"),
                message: format!("`[tool.pytest].{key} = false` weakens strict testing"),
                severity: severity_for(
                    &format!("pytest:forbid-false:{key}"),
                    PolicyTier::StrictCore,
                    waivers,
                ),
            });
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "managed test files record conftest edits and test-sleep conflicts for one test directory"
)]
fn plan_managed_test_files(
    root: &Path,
    doc: &DocumentMut,
    spec: &EffectiveSpec,
    test_dir: &str,
    waivers: &[Waiver],
    waiver_ids: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    let context = ImportContext {
        first_party: first_party_modules(root, doc),
        line_length: usize::try_from(spec.ruff.line_length).unwrap_or(100),
    };
    plan_conftest_file(
        root,
        test_dir,
        &context,
        waiver_ids,
        changes,
        conflicts,
        managed_files,
    )?;
    scan_test_sleep_calls(
        root,
        test_dir,
        &spec.pytest.test_sleep_banned_api,
        waivers,
        conflicts,
    )
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    if path.is_file() {
        Ok(Some(fs::read_to_string(path)?))
    } else {
        Ok(None)
    }
}

fn plan_conftest_file(
    root: &Path,
    test_dir: &str,
    context: &ImportContext,
    waivers: &BTreeSet<String>,
    changes: &mut Vec<DoctorChange>,
    conflicts: &mut Vec<DoctorConflict>,
    managed_files: &mut Vec<ManagedFile>,
) -> Result<()> {
    let conftest_rel = PathBuf::from(test_dir).join("conftest.py");
    let before_conftest = read_optional(&root.join(&conftest_rel))?;
    let id = "pytest:conftest-monkeypatch-guard".to_owned();
    let severity = severity_for(&id, PolicyTier::StrictCore, waivers);
    let after = match plan_conftest_guard(before_conftest.as_deref(), context) {
        ConftestPlan::Converged => return Ok(()),
        ConftestPlan::Conflict(reason) => {
            conflicts.push(DoctorConflict {
                file: conftest_rel.clone(),
                message: format!("`{}` {reason}", conftest_rel.display()),
                severity,
            });
            return Ok(());
        }
        ConftestPlan::Write(after) => after,
    };
    if severity != DriftSeverity::Waived {
        managed_files.push(ManagedFile {
            path: conftest_rel.clone(),
            before: before_conftest,
            after,
            reason: "Enforce monkeypatch ban at pytest collection and fixture setup.".to_owned(),
        });
    }
    changes.push(DoctorChange {
        id,
        tool: "pytest",
        tier: PolicyTier::StrictCore,
        severity,
        path: conftest_rel.display().to_string(),
        old: "<missing monkeypatch guard>".to_owned(),
        new: "forbid_monkeypatch hooks".to_owned(),
        reason: "Block direct, transitive, autouse, and dynamic `monkeypatch` fixture usage."
            .to_owned(),
    });
    Ok(())
}

/// Scans Python test files under `test_dir` with tree-sitter for banned test sleep APIs.
///
/// Enforces `spec.pytest.test_sleep_banned_api` directly in Rust AST analysis so no secondary
/// `<testpath>/ruff.toml` manifest is created or tolerated alongside `pyproject.toml`.
fn scan_test_sleep_calls(
    root: &Path,
    test_dir: &str,
    banned_api: &BTreeMap<String, String>,
    waivers: &[Waiver],
    conflicts: &mut Vec<DoctorConflict>,
) -> Result<()> {
    let banned: BTreeMap<(&str, &str), (&str, &str)> = banned_api
        .iter()
        .filter_map(|(api, reason)| {
            let (module, member) = api.split_once('.')?;
            Some(((module, member), (api.as_str(), reason.as_str())))
        })
        .collect();
    if banned.is_empty() {
        return Ok(());
    }
    let test_root = root.join(test_dir);
    let files = crate::source::python_files(std::slice::from_ref(&test_root))?;
    for path in files {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if !banned.keys().any(|(_, member)| content.contains(member)) {
            continue;
        }
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let rel_text = rel.to_string_lossy().replace('\\', "/");
        for (line, api, reason) in find_sleep_references(&content, &banned) {
            let id = format!("pytest:forbid-test-sleep:{api}");
            conflicts.push(DoctorConflict {
                file: rel.clone(),
                message: format!("{id}: {rel_text}:{line}: {reason}"),
                severity: severity_for_path(&id, Some(&rel_text), PolicyTier::StrictCore, waivers),
            });
        }
    }
    Ok(())
}

/// Returns sorted unique `(1-based line, api, reason)` hits for banned sleep imports or attributes.
fn find_sleep_references<'a>(
    content: &str,
    banned: &BTreeMap<(&str, &str), (&'a str, &'a str)>,
) -> Vec<(usize, &'a str, &'a str)> {
    let tree = crate::syntax::parse(content);
    let mut module_aliases: BTreeMap<String, String> = BTreeMap::new();
    let mut hits: BTreeSet<(usize, &'a str, &'a str)> = BTreeSet::new();

    for node in tree.root().dfs() {
        if node.kind() == "import_statement" {
            for item in node.field_children("name") {
                match item.kind().as_ref() {
                    "dotted_name" => {
                        let module = item.text().into_owned();
                        module_aliases.insert(module.clone(), module);
                    }
                    "aliased_import" => {
                        if let (Some(name), Some(alias)) = (item.field("name"), item.field("alias"))
                        {
                            module_aliases
                                .insert(alias.text().into_owned(), name.text().into_owned());
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    for node in tree.root().dfs() {
        match node.kind().as_ref() {
            "import_from_statement" => {
                let Some(module) = node.field("module_name") else {
                    continue;
                };
                let module_text = module.text();
                for item in node.field_children("name") {
                    let member_text = match item.kind().as_ref() {
                        "dotted_name" => item.text(),
                        "aliased_import" => match item.field("name") {
                            Some(name) => name.text(),
                            None => continue,
                        },
                        _ => continue,
                    };
                    if let Some(&(api, reason)) =
                        banned.get(&(module_text.as_ref(), member_text.as_ref()))
                    {
                        let (line, _) = item.start_pos().byte_point();
                        hits.insert((line + 1, api, reason));
                    }
                }
            }
            "attribute" => {
                let (Some(obj), Some(attr)) = (node.field("object"), node.field("attribute"))
                else {
                    continue;
                };
                if obj.kind() != "identifier" {
                    continue;
                }
                let Some(module) = module_aliases.get(obj.text().as_ref()) else {
                    continue;
                };
                let attr_text = attr.text();
                if let Some(&(api, reason)) = banned.get(&(module.as_str(), attr_text.as_ref())) {
                    let (line, _) = node.start_pos().byte_point();
                    hits.insert((line + 1, api, reason));
                }
            }
            _ => {}
        }
    }

    hits.into_iter().collect()
}

/// Root Ruff `src` patterns, or Ruff's default `[".", "src"]` when the root sets none.
fn root_ruff_src(doc: &DocumentMut) -> Vec<String> {
    nested_table(doc.as_table(), &["tool", "ruff"])
        .and_then(|ruff| ruff.get("src"))
        .and_then(Item::as_array)
        .map_or_else(
            || vec![".".to_owned(), "src".to_owned()],
            |arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            },
        )
}

/// Top-level module names (package directories and `.py`/`.pyi` stems) under the root Ruff `src`
/// patterns, which Ruff isort classifies as first-party.
fn first_party_modules(root: &Path, doc: &DocumentMut) -> BTreeSet<String> {
    let mut modules = BTreeSet::new();
    for pattern in root_ruff_src(doc) {
        if pattern.starts_with('~') || pattern.starts_with('$') {
            continue;
        }
        let base = root.join(pattern.trim_end_matches("/*"));
        let roots: Vec<PathBuf> = if pattern.ends_with("/*") {
            fs::read_dir(&base)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok().map(|e| e.path()))
                        .filter(|path| path.is_dir())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            vec![base]
        };
        for src_root in roots {
            let Ok(entries) = fs::read_dir(&src_root) else {
                continue;
            };
            for path in entries.filter_map(|entry| entry.ok().map(|e| e.path())) {
                let is_module = path.is_dir()
                    || path
                        .extension()
                        .is_some_and(|ext| ext == "py" || ext == "pyi");
                if let Some(stem) = path.file_stem().filter(|_| is_module) {
                    modules.insert(stem.to_string_lossy().into_owned());
                }
            }
        }
    }
    modules
}
