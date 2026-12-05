//! Composable overlay algebra and evidence-based repository overlay detection.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use toml_edit::{DocumentMut, Item};

use super::config::{Overlay, nested_table, validate_overlays};
use super::spec::{EffectiveSpec, TyOverride, strict_core};

/// Scientific/numerical dependencies that trigger automatic `scientific` overlay detection.
const SCIENTIFIC_DEPS: &[&str] = &[
    "numpy",
    "scipy",
    "pandas",
    "geopandas",
    "torch",
    "scikit-learn",
    "polars",
    "cvxpy",
];

/// Composes `StrictCore` with `overlays` in deterministic order, failing on incompatible pairs.
///
/// # Errors
///
/// Returns an error if mutually exclusive overlays are requested.
pub fn compose(overlays: &BTreeSet<Overlay>) -> Result<EffectiveSpec> {
    validate_overlays(overlays)?;
    let mut spec = strict_core();
    spec.overlays.clone_from(overlays);

    if let Some(backend) = overlays.iter().copied().find(|o| o.is_backend()) {
        spec.packaging.backend = Some(backend);
    }

    for &overlay in overlays {
        apply_overlay(&mut spec, overlay);
    }

    if spec.overlays.contains(&Overlay::PureLib) && spec.packaging.backend == Some(Overlay::UvBuild)
    {
        spec.packaging.uv_source_include = vec!["tests/**".to_owned()];
    }

    Ok(spec)
}

/// Detects repository overlays from `pyproject.toml` and workspace marker files without mutating disk.
pub fn detect_overlays(root: &Path, doc: &DocumentMut) -> BTreeSet<Overlay> {
    let mut overlays = BTreeSet::new();
    let has_project = nested_table(doc.as_table(), &["project"]).is_some();
    let has_build_system = nested_table(doc.as_table(), &["build-system"]).is_some();

    if !has_project && !has_build_system && has_pep723_scripts(root) {
        overlays.insert(Overlay::Pep723Script);
    } else if let Some(backend) = detect_backend(root, doc) {
        overlays.insert(backend);
    } else if has_project || has_build_system {
        overlays.insert(Overlay::UvBuild);
    }

    if has_scripts_entry(doc) {
        overlays.insert(Overlay::CliApp);
    }

    if has_py_typed(root)
        || (has_license_and_urls(doc)
            && !overlays.contains(&Overlay::CliApp)
            && !is_maturin_binary(doc))
    {
        overlays.insert(Overlay::PureLib);
    }

    if root.join("Dockerfile").is_file() {
        overlays.insert(Overlay::Container);
    }

    if has_dependency(doc, SCIENTIFIC_DEPS) {
        overlays.insert(Overlay::Scientific);
    }

    if root.join("ty-baseline.json").is_file()
        || nested_table(doc.as_table(), &["tool", "ty"])
            .and_then(|t| t.get("baseline"))
            .is_some()
    {
        overlays.insert(Overlay::LegacyBaseline);
    }

    if has_dep_group(doc, "perf") {
        overlays.insert(Overlay::Perf);
    }

    if has_dep_group(doc, "bench") {
        overlays.insert(Overlay::Bench);
    }

    if nested_table(doc.as_table(), &["project"])
        .and_then(|project| project.get("requires-python"))
        .and_then(Item::as_str)
        .is_some_and(requires_python_implies_py314)
    {
        overlays.insert(Overlay::Py314);
    }

    overlays
}

/// Whether `overlay` is recomputed from live project inputs on every run instead of preserved from `[tool.xpd.doctor].overlays`.
pub const fn is_auto_detected(overlay: Overlay) -> bool {
    matches!(overlay, Overlay::Py314)
}

/// Lowest Python release the `py314` overlay requires every supported interpreter to meet.
const PY314_FLOOR: [u64; 2] = [3, 14];

/// Whether a PEP 440 `requires-python` specifier set admits at least one release and no release below 3.14.
///
/// Invalid, arbitrary-equality (`===`), pre/post/dev/local, and epoch specifiers are unprovable and return `false`.
pub fn requires_python_implies_py314(specifier: &str) -> bool {
    let Some(clauses) = parse_specifier_set(specifier) else {
        return false;
    };
    let samples = release_samples(&clauses);
    let admitted: Vec<&Vec<u64>> = samples
        .iter()
        .filter(|release| clauses.iter().all(|clause| clause.admits(release)))
        .collect();
    !admitted.is_empty()
        && admitted
            .iter()
            .all(|release| cmp_release(release, &PY314_FLOOR) != Ordering::Less)
}

/// Comparison operator of one PEP 440 version-specifier clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecOp {
    Compatible,
    Equal,
    NotEqual,
    LessEqual,
    GreaterEqual,
    Less,
    Greater,
}

/// Whether a `==`/`!=` clause carries a trailing `.*` prefix wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wildcard {
    Prefix,
    Exact,
}

/// One parsed PEP 440 clause over numeric release segments.
#[derive(Debug, Clone)]
struct SpecClause {
    op: SpecOp,
    release: Vec<u64>,
    wildcard: Wildcard,
}

impl SpecClause {
    fn admits(&self, version: &[u64]) -> bool {
        let ord = cmp_release(version, &self.release);
        match (self.op, self.wildcard) {
            (SpecOp::Equal, Wildcard::Prefix) => has_prefix(version, &self.release),
            (SpecOp::NotEqual, Wildcard::Prefix) => !has_prefix(version, &self.release),
            (SpecOp::Equal, Wildcard::Exact) => ord == Ordering::Equal,
            (SpecOp::NotEqual, Wildcard::Exact) => ord != Ordering::Equal,
            (SpecOp::Compatible, _) => {
                ord != Ordering::Less
                    && has_prefix(version, &self.release[..self.release.len() - 1])
            }
            (SpecOp::LessEqual, _) => ord != Ordering::Greater,
            (SpecOp::GreaterEqual, _) => ord != Ordering::Less,
            (SpecOp::Less, _) => ord == Ordering::Less,
            (SpecOp::Greater, _) => ord == Ordering::Greater,
        }
    }

    /// Release boundaries where this clause's admitted set can change.
    fn boundaries(&self) -> Vec<Vec<u64>> {
        let mut out = vec![self.release.clone()];
        let prefix = match (self.op, self.wildcard) {
            (SpecOp::Compatible, _) => Some(&self.release[..self.release.len() - 1]),
            (SpecOp::Equal | SpecOp::NotEqual, Wildcard::Prefix) => Some(&self.release[..]),
            _ => None,
        };
        if let Some(prefix) = prefix {
            let mut next = prefix.to_vec();
            if let Some(last) = next.last_mut() {
                *last += 1;
            }
            out.push(next);
        }
        out
    }
}

fn parse_specifier_set(specifier: &str) -> Option<Vec<SpecClause>> {
    specifier
        .split(',')
        .map(str::trim)
        .filter(|clause| !clause.is_empty())
        .map(parse_clause)
        .collect()
}

fn parse_clause(clause: &str) -> Option<SpecClause> {
    if clause.starts_with("===") {
        return None;
    }
    let (op, rest) = [
        ("~=", SpecOp::Compatible),
        ("==", SpecOp::Equal),
        ("!=", SpecOp::NotEqual),
        ("<=", SpecOp::LessEqual),
        (">=", SpecOp::GreaterEqual),
        ("<", SpecOp::Less),
        (">", SpecOp::Greater),
    ]
    .into_iter()
    .find_map(|(token, op)| clause.strip_prefix(token).map(|rest| (op, rest.trim())))?;
    let (text, wildcard) = match rest.strip_suffix(".*") {
        Some(prefix) => (prefix, Wildcard::Prefix),
        None => (rest, Wildcard::Exact),
    };
    if wildcard == Wildcard::Prefix && !matches!(op, SpecOp::Equal | SpecOp::NotEqual) {
        return None;
    }
    let release = text
        .split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                part.parse::<u64>().ok()
            }
        })
        .collect::<Option<Vec<u64>>>()?;
    if op == SpecOp::Compatible && release.len() < 2 {
        return None;
    }
    Some(SpecClause {
        op,
        release,
        wildcard,
    })
}

/// One release per region between sorted clause boundaries (plus each boundary), so every
/// distinct admitted/rejected region of the clause set is represented.
fn release_samples(clauses: &[SpecClause]) -> Vec<Vec<u64>> {
    let mut boundaries: Vec<Vec<u64>> = clauses.iter().flat_map(SpecClause::boundaries).collect();
    boundaries.push(PY314_FLOOR.to_vec());
    boundaries.sort_by(|a, b| cmp_release(a, b));
    boundaries.dedup_by(|a, b| cmp_release(a, b) == Ordering::Equal);
    let depth = boundaries.iter().map(Vec::len).max().unwrap_or(0) + 1;
    let mut samples = vec![vec![0]];
    for boundary in &boundaries {
        samples.push(boundary.clone());
        let mut above = boundary.clone();
        above.resize(depth, 0);
        above.push(1);
        samples.push(above);
    }
    if let Some(first) = boundaries.last().and_then(|max| max.first()) {
        samples.push(vec![first + 1]);
    }
    samples
}

fn cmp_release(a: &[u64], b: &[u64]) -> Ordering {
    let len = a.len().max(b.len());
    (0..len)
        .map(|i| {
            a.get(i)
                .copied()
                .unwrap_or(0)
                .cmp(&b.get(i).copied().unwrap_or(0))
        })
        .find(|ord| *ord != Ordering::Equal)
        .unwrap_or(Ordering::Equal)
}

fn has_prefix(version: &[u64], prefix: &[u64]) -> bool {
    prefix
        .iter()
        .enumerate()
        .all(|(i, part)| version.get(i).copied().unwrap_or(0) == *part)
}

fn apply_overlay(spec: &mut EffectiveSpec, overlay: Overlay) {
    match overlay {
        Overlay::UvBuild
        | Overlay::HatchVcs
        | Overlay::Maturin
        | Overlay::ScikitBuildCore
        | Overlay::MesonPython => {}
        Overlay::PureLib => {
            spec.ruff.ignore.retain(|code| code != "ANN401");
            spec.packaging.require_pep639_license = true;
            spec.packaging.require_urls = true;
            spec.packaging.require_py_typed = true;
            ">=3.13".clone_into(&mut spec.packaging.python_floor);
        }
        Overlay::CliApp => {
            push_unique(&mut spec.ruff.ignore, "T20");
            if let Some(ignores) = spec.ruff.per_file_ignores.get_mut("scripts/**/*.py") {
                ignores.retain(|code| code != "T20");
            }
            spec.packaging.uv_environments = vec![
                "sys_platform == 'linux' and platform_machine == 'x86_64'".to_owned(),
                "sys_platform == 'darwin' and platform_machine == 'arm64'".to_owned(),
            ];
        }
        Overlay::Pep723Script => {
            spec.packaging.backend = None;
            spec.packaging.tool_only_pyproject = true;
            spec.ty.project_manager_project = None;
            spec.ty.project_manager_script = Some("uv".to_owned());
        }
        Overlay::Container => {
            spec.packaging.require_container_files = true;
        }
        Overlay::PurePython => {
            spec.ty.return_type_inference = Some("always".to_owned());
            spec.ty.strict_generic_narrowing = Some(true);
            spec.ty.strict_equality_semantics = Some(true);
            for (rule, level) in [
                ("unsound-return", "error"),
                ("unsound-assignment", "error"),
                ("unsound-yield", "error"),
                ("possibly-unresolved-reference", "error"),
                ("missing-direct-dependency", "error"),
                ("truthiness-test-of-none-union", "warn"),
            ] {
                spec.ty.rules.insert(rule.to_owned(), level.to_owned());
            }
        }
        Overlay::Scientific => {
            for code in ["N803", "N806", "PD010", "PD013", "PERF401", "TRY004"] {
                push_unique(&mut spec.ruff.ignore, code);
            }
            for code in ["PLW0108", "FURB192", "FURB171", "SIM114"] {
                push_unique(&mut spec.ruff.unfixable, code);
            }
            "numpy".clone_into(&mut spec.ruff.pydocstyle_convention);
            let mut boundary_rules = BTreeMap::new();
            boundary_rules.insert("unsound-return".to_owned(), "error".to_owned());
            boundary_rules.insert("unsound-assignment".to_owned(), "error".to_owned());
            spec.ty.overrides.insert(
                0,
                TyOverride {
                    include: vec!["src/**/api/**".to_owned(), "src/**/contracts/**".to_owned()],
                    rules: boundary_rules,
                },
            );
        }
        Overlay::LegacyBaseline => {
            spec.ty.baseline = Some("ty-baseline.json".to_owned());
        }
        Overlay::Py314 => {
            spec.ruff.banned_api.insert(
                "__future__.annotations".to_owned(),
                "Python 3.14 evaluates annotations lazily (PEP 649). Remove this import."
                    .to_owned(),
            );
            spec.ruff.banned_api.insert(
                "typing.TYPE_CHECKING".to_owned(),
                "Python 3.14 evaluates annotations lazily (PEP 649); use only for heavy/cyclic imports with # ruff: ignore[TID251].".to_owned(),
            );
        }
        Overlay::Perf => {
            spec.packaging.extra_groups.insert(
                "perf".to_owned(),
                vec![
                    "memray>=1.21.0; sys_platform != 'win32'".to_owned(),
                    "scalene>=2.4.0".to_owned(),
                    "viztracer>=1.1.1".to_owned(),
                    "line-profiler>=5.1.0".to_owned(),
                ],
            );
            spec.advice_notes.push(
                "Profiling playbook: default Py 3.15 sampler is `python3.15 -m profiling.sampling run --mode wall --binary -o base.bin script.py`; attach/diff via `uvx py-spy` or `memray run --native`.".to_owned(),
            );
        }
        Overlay::Bench => {
            spec.packaging.extra_groups.insert(
                "bench".to_owned(),
                vec![
                    "pyperf>=2.11.0".to_owned(),
                    "pytest-benchmark>=5.3.1".to_owned(),
                    "pytest-codspeed>=5.0.4".to_owned(),
                    "pytest-memray>=1.11.0; sys_platform != 'win32'".to_owned(),
                ],
            );
            spec.bench_hints.push(
                "uv run --group bench python bench.py --inherit-environ BENCH_MODE -o base.json"
                    .to_owned(),
            );
            spec.bench_hints
                .push("uv run --group bench pytest --codspeed".to_owned());
            spec.bench_hints
                .push("hyperfine --warmup 3 --export-json out.json".to_owned());
        }
    }
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_owned());
    }
}

fn detect_backend(root: &Path, doc: &DocumentMut) -> Option<Overlay> {
    if let Some(backend) = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("build-backend"))
        .and_then(Item::as_str)
        .and_then(Overlay::from_build_backend)
    {
        return Some(backend);
    }
    if root.join("Cargo.toml").is_file() {
        return Some(Overlay::Maturin);
    }
    if root.join("CMakeLists.txt").is_file()
        || nested_table(doc.as_table(), &["tool", "scikit-build"]).is_some()
    {
        return Some(Overlay::ScikitBuildCore);
    }
    if root.join("meson.build").is_file() {
        return Some(Overlay::MesonPython);
    }
    None
}

fn has_scripts_entry(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["project", "scripts"]).is_some_and(|table| !table.is_empty())
}

fn has_license_and_urls(doc: &DocumentMut) -> bool {
    let Some(project) = nested_table(doc.as_table(), &["project"]) else {
        return false;
    };
    project.get("license").is_some() && nested_table(doc.as_table(), &["project", "urls"]).is_some()
}

fn is_maturin_binary(doc: &DocumentMut) -> bool {
    nested_table(doc.as_table(), &["tool", "maturin"])
        .and_then(|t| t.get("bindings"))
        .and_then(Item::as_str)
        == Some("bin")
}

fn has_py_typed(root: &Path) -> bool {
    let src = root.join("src");
    let Ok(entries) = std::fs::read_dir(&src) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.path().join("py.typed").is_file())
}

fn has_pep723_scripts(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.extension().and_then(|e| e.to_str()) == Some("py")
            && std::fs::read_to_string(&path).is_ok_and(|text| text.contains("# /// script"))
    })
}

fn has_dependency(doc: &DocumentMut, candidates: &[&str]) -> bool {
    let Some(deps) = nested_table(doc.as_table(), &["project"])
        .and_then(|proj| proj.get("dependencies"))
        .and_then(Item::as_array)
    else {
        return false;
    };
    deps.iter().filter_map(|v| v.as_str()).any(|spec| {
        let lower = spec.to_ascii_lowercase();
        let pkg = lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .next()
            .unwrap_or_default();
        candidates.contains(&pkg)
    })
}

fn has_dep_group(doc: &DocumentMut, group: &str) -> bool {
    nested_table(doc.as_table(), &["dependency-groups"])
        .and_then(|groups| groups.get(group))
        .is_some()
}
