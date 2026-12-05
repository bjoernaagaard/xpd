//! Composable overlay algebra and evidence-based repository overlay detection.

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

/// Profiling playbook emitted as `advice_notes` by the `perf` overlay.
const PERF_ADVICE_NOTES: &[&str] = &[
    "Profile baseline first: capture the unchanged code before editing, and confirm the worker loads the code you edited (`uv run python -c \"import <pkg>; print(<pkg>.__file__)\"` must point into this checkout, not a stale site-packages copy).",
    "Python 3.15+ (Tachyon): capture `python3.15 -m profiling.sampling run --binary -o base.bin script.py` before the change and `python3.15 -m profiling.sampling run --binary -o after.bin script.py` after it, then replay `python3.15 -m profiling.sampling replay --diff-flamegraph base.bin -o diff.html after.bin` (baseline first, current profile last).",
    "Python <=3.14 or native extension frames: `uvx py-spy record --native -o profile.svg -- python script.py` samples Python and C/Rust stacks; it does not compute the Tachyon diff.",
    "Memory: `uv run --group perf memray run --native -o mem.bin script.py` then `uv run --group perf memray flamegraph mem.bin`; Memray counts heap allocations, not RSS, so compare peak RSS separately (`/usr/bin/time -v`).",
];

/// Benchmark recipes emitted as `bench_hints` by the `bench` overlay and consumed by `xpd optimize`.
const BENCH_HINTS: &[&str] = &[
    "BENCH_MODE=base uv run --group bench python bench.py --inherit-environ BENCH_MODE -o base.json",
    "BENCH_MODE=candidate uv run --group bench python bench.py --inherit-environ BENCH_MODE -o candidate.json && uv run --group bench python -m pyperf compare_to base.json candidate.json",
    "uv run --group bench pytest --codspeed",
    "hyperfine --warmup 3 --export-json hyperfine.json '<baseline command>' '<candidate command>'",
    "uv run --group bench pytest --memray -m \"limit_memory or limit_leaks\"  # mark tests with @pytest.mark.limit_memory(\"24 MB\") or @pytest.mark.limit_leaks(\"1 MB\")",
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

    overlays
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
        }
        Overlay::Pep723Script => {
            spec.packaging.backend = None;
            spec.packaging.tool_only_pyproject = true;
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
            spec.advice_notes
                .extend(PERF_ADVICE_NOTES.iter().map(|note| (*note).to_owned()));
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
            spec.bench_hints
                .extend(BENCH_HINTS.iter().map(|hint| (*hint).to_owned()));
        }
    }
}

fn push_unique(list: &mut Vec<String>, item: &str) {
    if !list.iter().any(|existing| existing == item) {
        list.push(item.to_owned());
    }
}

fn detect_backend(root: &Path, doc: &DocumentMut) -> Option<Overlay> {
    let module = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("build-backend"))
        .and_then(Item::as_str)
        .map(str::trim);
    if module == Some("hatchling.build") {
        return Some(if hatchling_needs_hatch_vcs(doc) {
            Overlay::HatchVcs
        } else {
            Overlay::UvBuild
        });
    }
    if let Some(backend) = module.and_then(Overlay::from_build_backend) {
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

/// Whether a Hatchling project uses VCS versioning, `hatch-vcs`, or declared build hooks.
///
/// Plain static Hatchling has none of these and converges to `uv_build`.
pub(super) fn hatchling_needs_hatch_vcs(doc: &DocumentMut) -> bool {
    let vcs_source = nested_table(doc.as_table(), &["tool", "hatch", "version"])
        .and_then(|version| version.get("source"))
        .and_then(Item::as_str)
        == Some("vcs");
    let requires_hatch_vcs = nested_table(doc.as_table(), &["build-system"])
        .and_then(|bs| bs.get("requires"))
        .and_then(Item::as_array)
        .is_some_and(|reqs| {
            reqs.iter().filter_map(toml_edit::Value::as_str).any(|req| {
                req.trim()
                    .to_ascii_lowercase()
                    .replace('_', "-")
                    .starts_with("hatch-vcs")
            })
        });
    vcs_source || requires_hatch_vcs || hatch_declares_build_hooks(doc)
}

/// Whether `[tool.hatch.build.hooks]` or any `[tool.hatch.build.targets.<target>.hooks]` table exists.
pub(super) fn hatch_declares_build_hooks(doc: &DocumentMut) -> bool {
    if nested_table(doc.as_table(), &["tool", "hatch", "build", "hooks"]).is_some() {
        return true;
    }
    nested_table(doc.as_table(), &["tool", "hatch", "build", "targets"]).is_some_and(|targets| {
        targets.iter().any(|(_, target)| {
            target
                .as_table_like()
                .is_some_and(|t| t.contains_key("hooks"))
        })
    })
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
